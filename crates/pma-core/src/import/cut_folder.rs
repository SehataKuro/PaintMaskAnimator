//! カットフォルダーを開く（Qt 版 `ImportController.read_cut_folder`）。
//!
//! カットフォルダー（列ごとのセル画像のフォルダーと XDTS／TDTS）を、CLIP の読み込みと
//! 同じ [`ClipAnimation`] にする。文書にするのは `Document::from_animation`。
//! ファイルには触れない：一覧は [`CutFolderContents`]、タイムシートの文字列とセル画像は
//! 呼び出し側が渡す関数で読む。言葉は Qt と同じ。

use crate::compose::PremulImage;
use crate::export::cut_folder::{exposure_keys, CutFolderContents, INVALID_NAME_CHARS};
use crate::export::cut_folder_rules::split_retake;
use crate::export::py;
use crate::export::timesheet::{parse_timesheet, ColumnGroup};
use crate::import::clip::{check_frames, AnimationLayer, CelKey, ClipAnimation};
use crate::import::image::{place_centered, to_document_image, MAX_IMAGE_DIMENSION};

/// 読み込んだカットフォルダー。
#[derive(Clone, Debug)]
pub struct CutFolderRead {
    /// CLIP と同じ形のアニメーション（fps は渡した値、始まりは 0）。最初のタイムシートの
    /// タイミングを持つ。
    pub animation: ClipAnimation,
    /// 2枚目以降のタイムシート（兼用カット）。列は `animation.layers` と同じ並び。
    pub timelines: Vec<SheetTimeline>,
    /// 読み込めたが知らせたいこと（Qt の notes）。
    pub notes: Vec<String>,
}

/// 2枚目以降のタイムシートのタイミング。
#[derive(Clone, Debug)]
pub struct SheetTimeline {
    /// タイムラインの名前（タイムシートのファイル名）。
    pub name: String,
    /// 最後のコマ（始まりは 0）。
    pub end_frame: i64,
    /// 列（`animation.layers` の並び）ごとのキー。
    pub keys: Vec<Vec<CelKey>>,
}

impl CutFolderRead {
    /// `index` 番目のタイムライン（0 は最初のタイムシート）の列。絵は最初の列と共有する。
    pub fn timeline_layers(&self, index: usize) -> (String, i64, Vec<AnimationLayer>) {
        let animation = &self.animation;
        if index == 0 {
            return (
                animation.timeline_name.clone(),
                animation.end_frame,
                animation.layers.clone(),
            );
        }
        let sheet = &self.timelines[index - 1];
        let layers = animation
            .layers
            .iter()
            .zip(&sheet.keys)
            .map(|(layer, keys)| AnimationLayer {
                name: layer.name.clone(),
                keys: keys.clone(),
                cels: layer.cels.clone(),
            })
            .collect();
        (sheet.name.clone(), sheet.end_frame, layers)
    }
}

/// 書き出しで使えない文字を `_` にした、列のフォルダー名の鍵。
fn replaced_key(name: &str) -> String {
    let replaced: String = name
        .chars()
        .map(|c| {
            if INVALID_NAME_CHARS.contains(c) || c == '/' {
                '_'
            } else {
                c
            }
        })
        .collect();
    py::casefold(py::strip_chars(&replaced, " ."))
}

/// タイムシートの列名 `column_name` に合うフォルダーの列の鍵と、レイヤーの名前。
///
/// フォルダーの `A_r` は列 `A` のリテイクとして読む（`scan_cut_folder`）ので、タイムシートの
/// 列名がリテイク記号付き（`A_r`）でその名前の列が無ければ、記号を除いた列（`A`）に合わせる。
fn column_key(contents: &CutFolderContents, column_name: &str) -> (String, String) {
    let name = py::strip(column_name).to_string();
    let found = |key: &str| contents.cels.iter().any(|(k, _)| k == key);
    let key = py::casefold(&name);
    if found(&key) {
        return (key, name);
    }
    let replaced = replaced_key(&name);
    if found(&replaced) {
        return (replaced, name);
    }
    let (base, mark) = split_retake(&name, false);
    if mark.is_some() {
        let base = py::strip(base).to_string();
        for key in [py::casefold(&base), replaced_key(&base)] {
            if found(&key) {
                return (key, base);
            }
        }
    }
    (replaced, name)
}

/// タイムシートのファイル名から拡張子を除いた名前。
fn sheet_name(path: &str) -> String {
    crate::export::cut_folder::path_stem(path.rsplit('/').next().unwrap_or(path)).to_string()
}

/// 読んだタイムシート1枚：名前・長さ・セルの列（列名と状態）。
struct ParsedSheet {
    name: String,
    duration: usize,
    columns: Vec<(String, Vec<Option<i64>>)>,
}

/// カットフォルダーを読む（`read_cut_folder`）。
///
/// * `root_name`：フォルダーの名前（文書の出どころの名前）。
/// * `read_text(相対パス)`：タイムシートの文字列（UTF-8、BOM は付いていてよい）。
/// * `load(相対パス)`：セル画像（乗算済み）。失敗は理由の文字列。
/// * `fps`：今のタイムラインの fps（Qt は読み込んだ文書にそのまま使う）。
///
/// タイムシートが複数あれば（兼用カット）、すべて読んでタイムラインにする。列はどれかの
/// タイムシートに出てくる列を、出てきた順に並べる。最初のタイムシートが読めなければ失敗、
/// 2枚目以降が読めなければ知らせて飛ばす。
///
/// 失敗は Qt の文言（`OperationError` の文字列）。
pub fn read_cut_folder(
    root_name: &str,
    contents: &CutFolderContents,
    read_text: &mut dyn FnMut(&str) -> Result<String, String>,
    load: &mut dyn FnMut(&str) -> Result<PremulImage, String>,
    fps: f64,
) -> Result<CutFolderRead, String> {
    if contents.timesheets.is_empty() {
        return Err("タイムシート（.xdts／.tdts）が見つかりません。".into());
    }
    let mut notes = Vec::new();
    let mut sheets: Vec<ParsedSheet> = Vec::new();
    for (index, sheet_path) in contents.timesheets.iter().enumerate() {
        let parsed = read_text(sheet_path).and_then(|text| {
            let sheet = parse_timesheet(&text).map_err(|e| e.to_string())?;
            let columns: Vec<_> = sheet
                .tracks
                .iter()
                .filter(|track| track.group == ColumnGroup::Cell)
                .map(|track| (track.name.clone(), track.states.clone()))
                .collect();
            if columns.is_empty() {
                return Err("タイムシートにセルの列がありません。".to_string());
            }
            Ok(ParsedSheet {
                name: sheet_name(sheet_path),
                duration: sheet.end_frame + 1,
                columns,
            })
        });
        match parsed {
            Ok(sheet) => sheets.push(sheet),
            Err(error) if index == 0 => return Err(error),
            Err(error) => notes.push(format!(
                "タイムシート「{sheet_path}」を読み込めないため飛ばしました：{error}"
            )),
        }
    }
    if sheets.len() > 1 {
        let names: Vec<_> = sheets.iter().map(|s| format!("「{}」", s.name)).collect();
        notes.push(format!(
            "タイムシートが複数あるため、{}をそれぞれタイムラインにしました。",
            names.join("")
        ));
    }

    let mut size: Option<(usize, usize)> = None;
    let mut resized = 0usize;
    let mut column_images =
        |drawings: Option<&std::collections::BTreeMap<i64, String>>| -> Result<Vec<(String, crate::image::RgbaImage)>, String> {
            let mut out = Vec::new();
            for (number, path) in drawings.into_iter().flatten() {
                let image = load(path)
                    .map_err(|error| format!("{path} を読み込めません。\n{error}"))?;
                let image = match size {
                    None => {
                        size = Some((image.width(), image.height()));
                        image
                    }
                    Some(s) if s != (image.width(), image.height()) => {
                        // セルの大きさが揃っていなければ、最初のセルの大きさの中央に置く。
                        resized += 1;
                        place_centered(s.0, s.1, &image).map_err(|e| e.to_string())?
                    }
                    Some(_) => image,
                };
                out.push((
                    number.to_string(),
                    to_document_image(&image).map_err(|e| e.to_string())?,
                ));
            }
            Ok(out)
        };

    // 列：どれかのタイムシートに出てくる列を、出てきた順に（同じ列は一つ）。
    let mut column_keys: Vec<(String, String)> = Vec::new();
    for sheet in &sheets {
        for (column_name, _) in &sheet.columns {
            let (key, name) = column_key(contents, column_name);
            if !column_keys.iter().any(|(k, _)| *k == key) {
                column_keys.push((key, name));
            }
        }
    }

    let mut layers = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    // タイムシートごと・列ごとのキー。
    let mut sheet_keys: Vec<Vec<Vec<CelKey>>> = vec![Vec::new(); sheets.len()];
    for (key, name) in &column_keys {
        let drawings = contents.cels.iter().find(|(k, _)| k == key).map(|(_, d)| d);
        let cels = column_images(drawings)?;
        for (sheet, out) in sheets.iter().zip(&mut sheet_keys) {
            let mut keys = Vec::new();
            let states = sheet
                .columns
                .iter()
                .find(|(column_name, _)| column_key(contents, column_name).0 == *key);
            for (frame, number) in states.map(|(_, s)| exposure_keys(s)).into_iter().flatten() {
                let mut tag = number.map(|n| n.to_string()).unwrap_or_default();
                if !tag.is_empty() && !cels.iter().any(|(t, _)| *t == tag) {
                    let label = format!("{name}{tag}");
                    if !missing.contains(&label) {
                        missing.push(label);
                    }
                    tag.clear();
                }
                keys.push(CelKey {
                    frame: frame as i64,
                    tag,
                });
            }
            out.push(keys);
        }
        layers.push(AnimationLayer {
            name: name.clone(),
            keys: Vec::new(),
            cels,
        });
    }
    for (key, drawings) in &contents.cels {
        if column_keys.iter().any(|(k, _)| k == key) {
            continue;
        }
        let cels = column_images(Some(drawings))?;
        for out in &mut sheet_keys {
            out.push(Vec::new());
        }
        layers.push(AnimationLayer {
            name: contents.name_of(key).unwrap_or(key).to_string(),
            keys: Vec::new(),
            cels,
        });
    }
    let Some((width, height)) = size else {
        return Err("セルの画像（PNG／TGA）が見つかりません。".into());
    };
    if width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION {
        return Err(format!(
            "画像サイズが上限を超えています。\n{width} × {height}px"
        ));
    }
    let mut sheet_keys = sheet_keys.into_iter();
    let first_keys = sheet_keys.next().unwrap_or_default();
    for (layer, keys) in layers.iter_mut().zip(first_keys) {
        layer.keys = keys;
    }
    let end_frame = sheets[0].duration as i64 - 1;
    check_frames(width, height, 0, end_frame, &layers).map_err(|e| e.0)?;
    let mut timelines = Vec::new();
    for (sheet, keys) in sheets.iter().skip(1).zip(sheet_keys) {
        let end_frame = sheet.duration as i64 - 1;
        let timeline = SheetTimeline {
            name: sheet.name.clone(),
            end_frame,
            keys,
        };
        let shaped: Vec<_> = layers
            .iter()
            .zip(&timeline.keys)
            .map(|(layer, keys)| AnimationLayer {
                name: layer.name.clone(),
                keys: keys.clone(),
                cels: layer.cels.clone(),
            })
            .collect();
        check_frames(width, height, 0, end_frame, &shaped).map_err(|e| e.0)?;
        timelines.push(timeline);
    }
    if !missing.is_empty() {
        let mut shown = missing
            .iter()
            .take(10)
            .cloned()
            .collect::<Vec<_>>()
            .join("、");
        if missing.len() > 10 {
            shown.push('…');
        }
        notes.push(format!("画像が見つからないセルは空セルにしました：{shown}"));
    }
    if resized > 0 {
        notes.push(format!(
            "大きさの違うセル{resized}枚は、中央に置いて大きさを揃えました。"
        ));
    }
    Ok(CutFolderRead {
        animation: ClipAnimation {
            source_name: root_name.to_string(),
            timeline_name: sheets[0].name.clone(),
            width,
            height,
            fps,
            start_frame: 0,
            end_frame,
            layers,
            timelines: Vec::new(),
            timeline_position: 0,
            notes: Vec::new(),
        },
        timelines,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::cut_folder::scan_cut_folder;
    use crate::export::cut_folder::ListedEntry;

    fn file(name: &str) -> ListedEntry {
        ListedEntry {
            name: name.into(),
            is_file: true,
            is_dir: false,
            children: Vec::new(),
        }
    }

    fn dir(name: &str, children: Vec<ListedEntry>) -> ListedEntry {
        ListedEntry {
            name: name.into(),
            is_file: false,
            is_dir: true,
            children,
        }
    }

    fn xdts(columns: &[(&str, &[Option<i64>])]) -> String {
        let tracks: Vec<String> = columns
            .iter()
            .enumerate()
            .map(|(no, (_, states))| {
                let frames: Vec<String> = states
                    .iter()
                    .enumerate()
                    .map(|(frame, state)| {
                        let value = match state {
                            Some(n) => n.to_string(),
                            None => "SYMBOL_NULL_CELL".into(),
                        };
                        format!(r#"{{"frame":{frame},"data":[{{"id":0,"values":["{value}"]}}]}}"#)
                    })
                    .collect();
                format!(r#"{{"trackNo":{no},"frames":[{}]}}"#, frames.join(","))
            })
            .collect();
        let names: Vec<String> = columns.iter().map(|(n, _)| format!("\"{n}\"")).collect();
        let duration = columns.iter().map(|(_, s)| s.len()).max().unwrap_or(1);
        format!(
            "exchangeDigitalTimeSheet Save Data\n{{\"version\":5,\"timeTables\":[{{\"duration\":{duration},\"timeTableHeaders\":[{{\"fieldId\":0,\"names\":[{}]}}],\"fields\":[{{\"fieldId\":0,\"tracks\":[{}]}}]}}]}}",
            names.join(","),
            tracks.join(",")
        )
    }

    fn image(width: usize, height: usize, value: u8) -> PremulImage {
        crate::import::image::to_premultiplied(
            width,
            height,
            &[value, 0, 0, 255].repeat(width * height),
        )
        .unwrap()
    }

    fn read(
        entries: Vec<ListedEntry>,
        sheet: String,
        sizes: &dyn Fn(&str) -> (usize, usize),
    ) -> Result<CutFolderRead, String> {
        let contents = scan_cut_folder(&entries);
        read_cut_folder(
            "cut",
            &contents,
            &mut |_| Ok(sheet.clone()),
            &mut |path| {
                let (w, h) = sizes(path);
                Ok(image(w, h, path.len() as u8))
            },
            24.0,
        )
    }

    #[test]
    fn columns_follow_the_sheet_and_extra_folders_go_last() {
        let entries = vec![
            file("cut.xdts"),
            dir("A", vec![file("A_0001.png"), file("A_0002.png")]),
            dir("B", vec![file("B_0001.png")]),
            dir("C", vec![file("C_0003.png")]),
        ];
        let sheet = xdts(&[
            ("B", &[Some(1), Some(1)]),
            ("A", &[Some(1), Some(2), Some(5)]),
        ]);
        let read = read(entries, sheet, &|_| (4, 3)).unwrap();
        let a = &read.animation;
        assert_eq!((a.width, a.height, a.end_frame), (4, 3, 2));
        let names: Vec<&str> = a.layers.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["B", "A", "C"]);
        assert_eq!(a.layers[1].keys.len(), 3);
        // A5 は画像が無いので空セル。
        assert_eq!(a.layers[1].keys[2].tag, "");
        assert_eq!(a.timeline_name, "cut");
        assert!(read.notes[0].contains("A5"));
        assert!(a.layers[2].keys.is_empty());
    }

    #[test]
    fn a_retake_column_name_in_the_sheet_reads_the_retake_folder() {
        // リテイクで書き出したカット：フォルダーもタイムシートの列名も `A_r`。
        let entries = vec![
            file("cut.xdts"),
            dir("A_r", vec![file("A_r_0001.png"), file("A_r_0002.png")]),
            dir("Ashadw", vec![file("Ashadw_0001.png")]),
        ];
        let sheet = xdts(&[
            ("A_r", &[Some(1), Some(2)]),
            ("Ashadw", &[Some(1), Some(1)]),
        ]);
        let read = read(entries, sheet, &|_| (4, 3)).unwrap();
        let a = &read.animation;
        let names: Vec<&str> = a.layers.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["A", "Ashadw"]);
        let tags: Vec<&str> = a.layers[0].keys.iter().map(|k| k.tag.as_str()).collect();
        assert_eq!(tags, ["1", "2"]);
        assert!(
            read.notes.iter().all(|n| !n.contains("A_r")),
            "{:?}",
            read.notes
        );
    }

    #[test]
    fn every_timesheet_becomes_a_timeline_over_the_same_cels() {
        let entries = vec![
            dir("_ts", vec![file("c028.xdts"), file("c034.xdts")]),
            dir(
                "A",
                vec![file("A_0001.png"), file("A_0002.png"), file("A_0003.png")],
            ),
            dir("B", vec![file("B_0001.png")]),
        ];
        let first = xdts(&[("A", &[Some(1), Some(2)])]);
        let second = xdts(&[("B", &[Some(1)]), ("A", &[Some(3), Some(3), Some(3)])]);
        let contents = scan_cut_folder(&entries);
        let read = read_cut_folder(
            "cut",
            &contents,
            &mut |path| {
                Ok(if path.contains("c034") {
                    second.clone()
                } else {
                    first.clone()
                })
            },
            &mut |path| Ok(image(2, 2, path.len() as u8)),
            24.0,
        )
        .unwrap();
        let a = &read.animation;
        assert_eq!(a.timeline_name, "c028");
        let names: Vec<&str> = a.layers.iter().map(|l| l.name.as_str()).collect();
        // 列はどれかのタイムシートに出てくる順。
        assert_eq!(names, ["A", "B"]);
        assert_eq!(a.end_frame, 1);
        assert!(a.layers[1].keys.is_empty());
        assert_eq!(read.timelines.len(), 1);
        let (name, end, layers) = read.timeline_layers(1);
        assert_eq!((name.as_str(), end), ("c034", 2));
        assert_eq!(layers[0].keys[0].tag, "3");
        assert_eq!(layers[1].keys[0].tag, "1");
        // 絵は同じ（列ごとに3枚と1枚）。
        assert_eq!(layers[0].cels.len(), 3);
        assert!(read.notes.iter().any(|n| n.contains("c034")));
    }

    #[test]
    fn other_sizes_are_centred_and_missing_sheets_fail() {
        let entries = vec![
            file("cut.xdts"),
            dir("A", vec![file("A_0001.png"), file("A_0002.png")]),
        ];
        let sheet = xdts(&[("A", &[Some(1), Some(2)])]);
        let read = read(entries, sheet.clone(), &|p| {
            if p.ends_with("2.png") {
                (2, 2)
            } else {
                (4, 4)
            }
        })
        .unwrap();
        assert!(read.notes.iter().any(|n| n.contains("1枚")));
        let error = super::read_cut_folder(
            "cut",
            &scan_cut_folder(&[dir("A", vec![file("A_0001.png")])]),
            &mut |_| Ok(sheet.clone()),
            &mut |_| Ok(image(1, 1, 0)),
            24.0,
        )
        .unwrap_err();
        assert_eq!(error, "タイムシート（.xdts／.tdts）が見つかりません。");
    }
}
