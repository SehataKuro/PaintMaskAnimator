//! 書き出し・読み込みのファイル操作（`main_window_export.py`・`main_window_import.py` の
//! ファイルに触れる部分）。何を書くかは `pma_core::export`・`pma_core::import` が決める。
//!
//! 文字のファイル（タイムシート・メモ）は Python の `Path.write_text` と同じく、Windows
//! では改行を CRLF にする。TS.csv は Python も改行を変えない（`newline=""`）。
//! 上書きの確認など画面の判断は呼び出し側が行う（[`target_state`] で状態を調べる）。

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use pma_core::compose::PremulImage;
use pma_core::document::model::Document;
use pma_core::export::cut_folder::{
    scan_cut_folder as scan_entries, CutFolderContents, ExportPlan, ImageFormat, ListedEntry,
};
use pma_core::export::{self, sheet, ColorTag};
use pma_core::import::image::{read_image, ReadError};

/// 書き出しの失敗。
#[derive(Debug)]
pub enum WriteError {
    /// ファイル操作の失敗（対象のパス）。
    Io(PathBuf, io::Error),
    /// 内容を作れなかった。
    Core(pma_core::Error),
    /// 同じ名前のファイルがあってフォルダーを作れない。
    FileInTheWay(PathBuf),
    /// 進み具合の受け手が止めた（書いたファイルは残る）。
    Cancelled,
}

impl std::fmt::Display for WriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WriteError::Io(path, error) => write!(f, "{}: {error}", path.display()),
            WriteError::Core(error) => write!(f, "{error}"),
            WriteError::Cancelled => write!(f, "中止しました"),
            WriteError::FileInTheWay(_) => {
                write!(
                    f,
                    "同じ名前のファイルがあるため、フォルダーを作成できません。"
                )
            }
        }
    }
}

impl std::error::Error for WriteError {}

impl From<pma_core::Error> for WriteError {
    fn from(error: pma_core::Error) -> Self {
        WriteError::Core(error)
    }
}

fn io_error(path: &Path) -> impl FnOnce(io::Error) -> WriteError + '_ {
    move |error| WriteError::Io(path.to_path_buf(), error)
}

/// 書き出し先のフォルダーの状態。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetState {
    /// まだない。
    Missing,
    /// 空のフォルダー。
    Empty,
    /// 中身のあるフォルダー（上書きの確認が要る）。
    NotEmpty,
    /// 同じ名前のファイル（フォルダーを作れない）。
    File,
}

/// 書き出し先の状態（Python の `target.exists()`・`is_dir()`・`any(iterdir())`）。
pub fn target_state(path: &Path) -> io::Result<TargetState> {
    match fs::metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(TargetState::Missing),
        Err(error) => Err(error),
        Ok(meta) if !meta.is_dir() => Ok(TargetState::File),
        Ok(_) => Ok(if fs::read_dir(path)?.next().is_some() {
            TargetState::NotEmpty
        } else {
            TargetState::Empty
        }),
    }
}

/// Python の `Path.write_text(text, encoding="utf-8")` と同じバイト列（Windows は CRLF）。
pub fn text_bytes(text: &str) -> Vec<u8> {
    if cfg!(windows) {
        text.replace('\n', "\r\n").into_bytes()
    } else {
        text.as_bytes().to_vec()
    }
}

fn go_on(proceed: bool) -> Result<(), WriteError> {
    if proceed {
        Ok(())
    } else {
        Err(WriteError::Cancelled)
    }
}

fn write(path: &Path, data: &[u8]) -> Result<(), WriteError> {
    fs::write(path, data).map_err(io_error(path))
}

fn create_dirs(path: &Path) -> Result<(), WriteError> {
    fs::create_dir_all(path).map_err(io_error(path))
}

fn ensure_folder(path: &Path) -> Result<(), WriteError> {
    if target_state(path).map_err(io_error(path))? == TargetState::File {
        return Err(WriteError::FileInTheWay(path.to_path_buf()));
    }
    create_dirs(path)
}

/// 読み込んだカットフォルダーから、そのまま写すもの（触っていないセル・ファイル）。
///
/// 写したファイルは中身も更新日時も元のまま（どのファイルを直したかを更新日時で見分けられる）。
/// パスはカットフォルダーからの相対（`/` 区切り）。
#[derive(Clone, Debug, Default)]
pub struct Reuse {
    /// 読み込んだカットフォルダー。
    pub root: PathBuf,
    /// （書き出しのパス, 元のパス）：変わっていないセルの画像。
    pub files: Vec<(String, String)>,
    /// タイミングが変わっていなければ、元のタイムシート（書き出しのタイムシートの場所へ写す）。
    pub timesheet: Option<String>,
    /// 書き出しが置き換える元のファイル（セルの画像・タイムシート）。ほかのファイルは
    /// 同じ場所へそのまま写す。
    pub replaced: HashSet<String>,
    /// （元のフォルダー, 書き出しのフォルダー）：名前が変わる列のフォルダー（`A` → `A_r1`）。
    /// archive があれば元のフォルダーは中身ごとそこへ移す（`_old/A`）。無ければ中のほかの
    /// ファイルを新しいフォルダーへ写す。
    pub renamed: Vec<(String, String)>,
    /// 名前が変わる列の元のフォルダーを置くフォルダー（`_old`）。
    pub archive: Option<String>,
}

/// カットフォルダーの書き出しの入力。
pub struct CutFolderWrite<'a> {
    /// 文書。
    pub document: &'a Document,
    /// 計画（`plan_export`）。
    pub plan: &'a ExportPlan,
    /// セル画像の形式。
    pub image_format: ImageFormat,
    /// プロジェクトのメモ（空なら書かない）。
    pub memo: &'a str,
    /// 再生範囲の終わり（タイムシートの長さ）。
    pub playback_range_end: Option<i64>,
    /// PNG のセル画像に付ける色の印（TGA には付かない）。
    pub color_tag: ColorTag,
    /// 読み込んだカットフォルダーから写すもの。None ならすべて書く。
    pub reuse: Option<&'a Reuse>,
    /// リテイクの内容のメモ。None か記号が空なら書かない。
    pub retake_note: Option<export::RetakeNote<'a>>,
}

/// カットフォルダーを parent の下に書き出し、カットフォルダーのパスを返す
/// （`ExportController.write_cut_folder`）。progress は (書いた枚数, 全体) を受け、false を返すと
/// そこで止めて [`WriteError::Cancelled`]。
pub fn write_cut_folder(
    parent: &Path,
    job: &CutFolderWrite<'_>,
    progress: &mut dyn FnMut(usize, usize) -> bool,
) -> Result<PathBuf, WriteError> {
    let plan = job.plan;
    let target = parent.join(&plan.folder_name);
    ensure_folder(&target)?;
    for folder in &plan.folders {
        create_dirs(&target.join(folder))?;
    }
    let reuse = job.reuse.filter(|r| r.root.is_dir());
    let kept: std::collections::HashMap<&str, &str> = reuse
        .map(|r| {
            r.files
                .iter()
                .map(|(to, from)| (to.as_str(), from.as_str()))
                .collect()
        })
        .unwrap_or_default();
    write_batched(&plan.files, progress, |(relative, cel)| {
        if let (Some(reuse), Some(from)) = (reuse, kept.get(relative.as_str())) {
            let source = reuse.root.join(from);
            if source.is_file() {
                return copy_keeping_time(&source, &target.join(relative));
            }
        }
        let data = export::encode_cel(job.document, cel, job.image_format, job.color_tag)?;
        write(&target.join(relative), &data)
    })?;
    let mut written: HashSet<String> = plan.files.iter().map(|(p, _)| p.clone()).collect();
    if let Some((path, text)) =
        export::cut_folder_sheet(job.document, plan, job.playback_range_end)?
    {
        let original = reuse.and_then(|r| {
            let from = r.timesheet.as_deref()?;
            Some(r.root.join(from)).filter(|p| p.is_file())
        });
        match original {
            Some(from) => copy_keeping_time(&from, &target.join(&path))?,
            None => write_keeping(reuse, &path, &target, &text_bytes(&text))?,
        }
        written.insert(path);
    }
    if let Some((path, text)) = export::cut_folder_memo(plan, job.memo) {
        write_keeping(reuse, &path, &target, &text_bytes(&text))?;
        written.insert(path);
    }
    if let Some((path, text)) = job
        .retake_note
        .as_ref()
        .and_then(|note| export::cut_folder_retake_note(plan, note))
    {
        write(&target.join(&path), &text_bytes(&text))?;
        written.insert(path);
    }
    if let Some(reuse) = reuse {
        copy_untouched(reuse, &target, &written)?;
    }
    Ok(target)
}

/// 同じファイルか（書き出し先が読み込んだフォルダーそのもののとき）。
fn same_file(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// from を to へ写し、更新日時を元のままにする。同じファイルなら何もしない。
fn copy_keeping_time(from: &Path, to: &Path) -> Result<(), WriteError> {
    if same_file(from, to) {
        return Ok(());
    }
    fs::copy(from, to).map_err(io_error(to))?;
    let meta = fs::metadata(from).map_err(io_error(from))?;
    let mut times = fs::FileTimes::new();
    if let Ok(modified) = meta.modified() {
        times = times.set_modified(modified);
    }
    if let Ok(accessed) = meta.accessed() {
        times = times.set_accessed(accessed);
    }
    fs::OpenOptions::new()
        .write(true)
        .open(to)
        .and_then(|file| file.set_times(times))
        .map_err(io_error(to))
}

/// data を target の relative に書く。読み込んだフォルダーの同じ場所に同じ中身のファイルが
/// あれば、それを写す（更新日時を変えない）。
fn write_keeping(
    reuse: Option<&Reuse>,
    relative: &str,
    target: &Path,
    data: &[u8],
) -> Result<(), WriteError> {
    let to = target.join(relative);
    if let Some(reuse) = reuse {
        let from = reuse.root.join(relative);
        if fs::read(&from).is_ok_and(|old| old == data) {
            return copy_keeping_time(&from, &to);
        }
    }
    write(&to, data)
}

/// 読み込んだフォルダーの中のファイルを、相対パスで（`/` 区切り）全部。`.` で始まるものと、
/// skip（書き出し先）の中は除く。
fn walk(root: &Path, skip: &Path) -> io::Result<Vec<String>> {
    let skip = fs::canonicalize(skip).ok();
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = stack.pop() {
        if skip.is_some() && fs::canonicalize(&dir).ok() == skip {
            continue;
        }
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let relative = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            let path = entry.path();
            if path.is_dir() {
                stack.push((path, relative));
            } else if path.is_file() {
                out.push(relative);
            }
        }
    }
    out.sort();
    Ok(out)
}

/// 書き出しが置き換えなかった元のファイル（_pool の中身・メモ・参考の画像など）を、同じ場所へ
/// 中身も更新日時もそのまま写す。名前が変わる列の元のフォルダーは、archive があれば中身ごと
/// そこへ（`_old/A`）、無ければ中のほかのファイルを新しいフォルダーへ。
fn copy_untouched(
    reuse: &Reuse,
    target: &Path,
    written: &HashSet<String>,
) -> Result<(), WriteError> {
    if same_file(&reuse.root, target) {
        return Ok(());
    }
    let written: HashSet<String> = written.iter().map(|p| p.to_lowercase()).collect();
    let replaced: HashSet<String> = reuse.replaced.iter().map(|p| p.to_lowercase()).collect();
    for relative in walk(&reuse.root, target).map_err(io_error(&reuse.root))? {
        let renamed = relative.split_once('/').and_then(|(head, rest)| {
            reuse
                .renamed
                .iter()
                .find(|(from, _)| from == head)
                .map(|(_, to)| (to, rest))
        });
        let destination = match (renamed, &reuse.archive) {
            // 前の版の列のフォルダーは、置き換えた絵も含めて中身ごと _old へ。
            (Some(_), Some(archive)) => format!("{archive}/{relative}"),
            _ if replaced.contains(&relative.to_lowercase()) => continue,
            (Some((to, rest)), None) => format!("{to}/{rest}"),
            (None, _) => relative.clone(),
        };
        if written.contains(&destination.to_lowercase()) {
            continue;
        }
        let to = target.join(&destination);
        if to.exists() {
            continue;
        }
        if let Some(parent) = to.parent() {
            create_dirs(parent)?;
        }
        copy_keeping_time(&reuse.root.join(&relative), &to)?;
    }
    Ok(())
}

/// 今のシートをタイムシートのファイルに書く（`ExportController.xdts_dialog`）。
pub fn write_timesheet(path: &Path, text: &str) -> Result<(), WriteError> {
    write(path, &text_bytes(text))
}

/// 文書を PSD にして path に書く（`ExportController.psd_dialog`）。書けるキーがなければ
/// 何も書かずに None、書けたらキーの数。progress は (書いた枚数, 全体)。
/// tag が Srgb なら sRGB の ICC プロファイルを入れる。
pub fn write_psd(
    path: &Path,
    document: &Document,
    tag: ColorTag,
    progress: &mut dyn FnMut(usize, usize) -> bool,
) -> Result<Option<usize>, WriteError> {
    let mut stopped = false;
    let mut report = |done: usize, total: usize| {
        stopped |= !progress(done, total);
        !stopped
    };
    let result = export::psd::document_psd(document, tag, &mut report);
    if stopped {
        return Err(WriteError::Cancelled);
    }
    let Some((data, keys)) = result? else {
        return Ok(None);
    };
    write(path, &data)?;
    Ok(Some(keys))
}

/// 連番＋TS.csv を destination に書き出す（`ExportController.key_sequence`）。
///
/// フォルダー（レイヤーごと）は先に作る。書けるキーがなければ None（フォルダーは残る）。
pub fn write_key_sequence(
    destination: &Path,
    document: &Document,
    format: ImageFormat,
    tag: ColorTag,
    progress: &mut dyn FnMut(usize, usize) -> bool,
) -> Result<Option<usize>, WriteError> {
    ensure_folder(destination)?;
    for name in sheet::key_sequence_layer_names(document) {
        create_dirs(&destination.join(name))?;
    }
    let keys = sheet::key_sequence_keys(document);
    if keys.is_empty() {
        return Ok(None);
    }
    write_batched(&keys, progress, |key| {
        let image = export::drawing_at(document, key.frame, key.layer_index)?;
        let data = export::encode_drawing(&image, format, tag)?;
        let path =
            destination
                .join(&key.folder)
                .join(format!("{}.{}", key.file_stem, format.extension()));
        write(&path, &data)
    })?;
    write(&destination.join("TS.csv"), &sheet::key_sequence_csv(&keys))?;
    Ok(Some(keys.len()))
}

/// 影素材の連番を destination に書き出し、書いた枚数を返す（`write_shadow_sequence`）。
/// 書ける絵がなければ None。
pub fn write_shadow_sequence(
    destination: &Path,
    document: &Document,
    shadow_rgbs: &[[u8; 3]],
    tag: ColorTag,
    progress: &mut dyn FnMut(usize, usize) -> bool,
) -> Result<Option<usize>, WriteError> {
    if shadow_rgbs.is_empty() {
        return Ok(None);
    }
    let cels = sheet::shadow_cels(document);
    if cels.is_empty() {
        return Ok(None);
    }
    let written = write_batched(&cels, progress, |cel| {
        let image = export::drawing_at(document, cel.frame, cel.layer_index)?;
        let pngs = export::shadow_pngs(&image, shadow_rgbs, tag)?;
        let mut written = 0;
        for (kind, data) in export::shadow::KINDS.iter().zip(pngs) {
            let folder = destination.join(kind).join(&cel.layer_name);
            create_dirs(&folder)?;
            let path = destination.join(export::shadow_path(kind, &cel.layer_name, cel.number));
            write(&path, &data)?;
            written += 1;
        }
        Ok(written)
    })?;
    Ok(Some(written.into_iter().sum()))
}

/// items の1つずつを `each` で作って書く。CPU の数ずつ同時に計算し（pma-core の `par`）、
/// 区切りの前に progress（済んだ数, 全体）を呼ぶ。false なら止めて
/// [`WriteError::Cancelled`]（それまでに書いたファイルは残る）。最後に (全体, 全体)。
///
/// 同時に持つ絵は区切りの数まで（全部の絵を一度に展開しない）。失敗は並びで先のものを
/// 返す（同じ区切りの後ろのファイルは書かれていることがある）。
fn write_batched<T: Sync, R: Send>(
    items: &[T],
    progress: &mut dyn FnMut(usize, usize) -> bool,
    each: impl Fn(&T) -> Result<R, WriteError> + Sync + Send,
) -> Result<Vec<R>, WriteError> {
    let total = items.len();
    let mut results = Vec::with_capacity(total);
    for batch in pma_core::par::batches(total) {
        go_on(progress(batch.start, total))?;
        results.extend(pma_core::par::try_map(&items[batch], &each)?);
    }
    progress(total, total);
    Ok(results)
}

fn listed(path: &Path, name: String, depth: usize) -> io::Result<ListedEntry> {
    let meta = fs::metadata(path);
    let (is_file, is_dir) = match &meta {
        Ok(meta) => (meta.is_file(), meta.is_dir()),
        Err(_) => (false, false),
    };
    let children = if is_dir && depth > 0 && !name.starts_with('.') {
        list(path, depth - 1)?
    } else {
        Vec::new()
    };
    Ok(ListedEntry {
        name,
        is_file,
        is_dir,
        children,
    })
}

fn list(path: &Path, depth: usize) -> io::Result<Vec<ListedEntry>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        entries.push(listed(&entry.path(), name, depth)?);
    }
    Ok(entries)
}

/// カットフォルダーの直下と1段下の一覧（`scan_cut_folder` に渡す形）。
pub fn list_cut_folder(root: &Path) -> io::Result<Vec<ListedEntry>> {
    list(root, 1)
}

/// カットフォルダーのタイムシートとセル画像を探す（`cut_folder.scan_cut_folder`）。
/// パスは root からの相対（`/` 区切り）。
pub fn scan_cut_folder(root: &Path) -> io::Result<CutFolderContents> {
    Ok(scan_entries(&list_cut_folder(root)?))
}

/// 読み込みの失敗。
#[derive(Debug)]
pub enum ReadFileError {
    /// ファイルを読めない。
    Io(io::Error),
    /// 画像として読めない。
    Image(ReadError),
}

impl std::fmt::Display for ReadFileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReadFileError::Io(error) => write!(f, "{error}"),
            ReadFileError::Image(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for ReadFileError {}

/// 画像ファイルを読み、Qt と同じ乗算済みの画素にする（`_read_image_file`）。
pub fn read_image_file(path: &Path) -> Result<PremulImage, ReadFileError> {
    let data = fs::read(path).map_err(ReadFileError::Io)?;
    read_image(&data).map_err(ReadFileError::Image)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pma_core::export::cut_folder::{plan_export, pma_standard_layout, Values};

    fn scratch(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("pma-io-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn target_states() {
        let root = scratch("state");
        assert_eq!(target_state(&root.join("x")).unwrap(), TargetState::Missing);
        assert_eq!(target_state(&root).unwrap(), TargetState::Empty);
        fs::write(root.join("f"), b"1").unwrap();
        assert_eq!(target_state(&root).unwrap(), TargetState::NotEmpty);
        assert_eq!(target_state(&root.join("f")).unwrap(), TargetState::File);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn empty_cut_folder_writes_the_sheet_and_folders() {
        let root = scratch("cut");
        let position = serde_json::json!({
            "has_content": false, "is_blank_key": false, "sequence_number": null,
            "sequence_only": false, "blank_start": false, "tween": null, "tween_member": null,
            "local": null, "content_origin": null, "v1_position": null, "dense_import": null,
            "length_imported": null, "resolve_source": null, "legacy_missing": false,
        });
        let graph = serde_json::json!({
            "width": 4, "height": 3, "current_frame": 0, "active_layer": 0,
            "tracks": [{"settings": {
                "name": "A", "visible": true, "opacity": 1.0, "alpha_locked": false,
                "is_paper": false, "is_draft": false, "color_filter_enabled": false,
                "color_filter_rgb": null,
            }, "hints": [], "cells": []}],
            "frames": [{"duration": 1, "positions": [position]}],
        });
        let document = Document::from_graph(&graph, &[]).unwrap();
        let values = Values {
            title: Some("T".into()),
            episode: Some("1".into()),
            cut: Some("2".into()),
            ..Values::default()
        };
        let mut layout = pma_standard_layout();
        layout.extra_folders = vec![vec![pma_core::export::cut_folder::Token::text("BG")]];
        let plan = plan_export(&layout, &values, &[]);
        let job = CutFolderWrite {
            document: &document,
            plan: &plan,
            image_format: ImageFormat::Png,
            memo: "  memo  ",
            playback_range_end: None,
            color_tag: ColorTag::Untagged,
            reuse: None,
            retake_note: None,
        };
        let target = write_cut_folder(&root, &job, &mut |_, _| true).unwrap();
        assert_eq!(target, root.join("T_01_c002"));
        assert!(target.join("BG").is_dir());
        let sheet = fs::read_to_string(target.join("T_01_c002.xdts")).unwrap();
        assert!(sheet.starts_with("exchangeDigitalTimeSheet Save Data\n"));
        assert_eq!(
            fs::read(target.join("_memo.txt")).unwrap(),
            text_bytes("memo\n")
        );
        let contents = scan_cut_folder(&target).unwrap();
        assert_eq!(contents.timesheets, ["T_01_c002.xdts"]);
        fs::remove_dir_all(&root).unwrap();
    }

    fn files(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut out = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    let data = fs::read(&path).unwrap();
                    out.push((path.strip_prefix(root).unwrap().to_path_buf(), data));
                }
            }
        }
        out.sort();
        out
    }

    #[test]
    fn parallel_and_sequential_write_the_same_files() {
        let (w, h) = (6usize, 4usize);
        let count = 10;
        let images: Vec<pma_core::image::RgbaImage> = (0..count)
            .map(|seed| {
                let pixels: Vec<u8> = (0..w * h)
                    .flat_map(|i| match (i + seed) % 4 {
                        0 => [255, 0, 0, 255],
                        1 => [0, 0, 255, 255],
                        2 => [0, 0, 0, 255],
                        _ => [0, 0, 0, 0],
                    })
                    .collect();
                pma_core::image::RgbaImage::from_rgba(w, h, &pixels).unwrap()
            })
            .collect();
        let position = |n: usize| {
            serde_json::json!({
                "has_content": true, "is_blank_key": false, "sequence_number": n,
                "sequence_only": false, "blank_start": false, "tween": null,
                "tween_member": null, "local": null, "content_origin": null,
                "v1_position": null, "dense_import": null, "length_imported": null,
                "resolve_source": null, "legacy_missing": false,
            })
        };
        let cells: Vec<_> = (0..count)
            .map(|i| serde_json::json!([i + 1, {"image": i, "initial_image": null, "cell_name": null}]))
            .collect();
        let frames: Vec<_> = (0..count)
            .map(|i| serde_json::json!({"duration": 1, "positions": [position(i + 1)]}))
            .collect();
        let graph = serde_json::json!({
            "width": w, "height": h, "current_frame": 0, "active_layer": 0,
            "tracks": [{"settings": {
                "name": "A", "visible": true, "opacity": 1.0, "alpha_locked": false,
                "is_paper": false, "is_draft": false, "color_filter_enabled": false,
                "color_filter_rgb": null,
            }, "hints": [], "cells": cells}],
            "frames": frames,
        });
        let document = Document::from_graph(&graph, &images).unwrap();
        let root = scratch("parallel");
        let run_in = |name: &str| {
            let dir = root.join(name);
            let mut reports = Vec::new();
            let mut progress = |done: usize, total: usize| {
                reports.push((done, total));
                true
            };
            let keys = write_key_sequence(
                &dir.join("keys"),
                &document,
                ImageFormat::Png,
                ColorTag::Untagged,
                &mut progress,
            )
            .unwrap();
            let shadows = write_shadow_sequence(
                &dir.join("shadow"),
                &document,
                &[[255, 0, 0]],
                ColorTag::Untagged,
                &mut |_, _| true,
            )
            .unwrap();
            assert!(reports.windows(2).all(|p| p[0].0 <= p[1].0));
            assert_eq!(reports.last(), Some(&(count, count)));
            (keys, shadows, files(&dir))
        };
        let (sequential, parallel) = pma_core::par::sequential_and_parallel(|| {
            run_in(&format!("{:?}", std::thread::current().id()))
        });
        assert_eq!(sequential.0, Some(count));
        assert_eq!(sequential, parallel);
        // 止めたら、その区切りより後は書かない。
        let stopped = write_key_sequence(
            &root.join("stopped"),
            &document,
            ImageFormat::Tga,
            ColorTag::Untagged,
            &mut |done, _| done == 0,
        );
        assert!(matches!(stopped, Err(WriteError::Cancelled)));
        assert!(files(&root.join("stopped")).len() < count);
        fs::remove_dir_all(&root).unwrap();
    }
}
