//! 読み込んだカットフォルダーの名前の付け方（#120）。
//!
//! カットフォルダーを読み込んだとき、その名前の付け方を [`CutFolderLayout`] として推定する。
//! 書き出しでは、それにリテイク記号のブロック（[`Field::Retake`]）を足した形で、元と同じ
//! 名前・並びのフォルダーを作る。推定できない所は、元の名前をそのまま文字として持つ。
//!
//! リテイク記号は名前の末尾の `_r1`・`_R2`・`-r`・`r3` のような形（区切りは `_` か `-`、
//! 区切りなしでも可）。読み込んだ名前に付いていれば、次の番号を書き出しの初期値にする。

use super::cut_folder::{
    guess_cut_number, path_stem, path_suffix, CutFolderContents, CutFolderLayout, ExportPlan,
    Field, ImageFormat, ListedEntry, SheetFormat, Template, Token,
};
use super::py;

/// 名前の末尾のリテイク記号。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RetakeMark {
    /// 記号の前の区切り（`_`・`-`・空）。
    pub separator: String,
    /// 記号そのもの（`r1`・`R2`・`r`）。
    pub mark: String,
}

impl RetakeMark {
    /// 次の記号（`r1` → `r2`、`R` → `R2`）。
    pub fn next(&self) -> String {
        let letter: String = self.mark.chars().take(1).collect();
        let number: i64 = self.mark[letter.len()..].parse().unwrap_or(1);
        format!("{letter}{}", number + 1)
    }
}

/// 既定のリテイク記号（記号の無い名前を初めてリテイクするとき）。
pub const DEFAULT_RETAKE: &str = "r1";
/// 既定の区切り。
pub const DEFAULT_SEPARATOR: &str = "_";

/// `stem` の末尾のリテイク記号を分ける。`needs_digit_before` なら、残りが数字で終わる
/// ときだけ記号とみなす（セルのファイル名：`A_0001_r1` → `A_0001`）。
pub fn split_retake(stem: &str, needs_digit_before: bool) -> (&str, Option<RetakeMark>) {
    let bytes = stem.as_bytes();
    let mut end = bytes.len();
    while end > 0 && bytes[end - 1].is_ascii_digit() {
        end -= 1;
    }
    if end == 0 || !matches!(bytes[end - 1], b'r' | b'R') {
        return (stem, None);
    }
    let letter = end - 1;
    let (head, separator) = match letter.checked_sub(1).map(|i| bytes[i]) {
        Some(b'_') | Some(b'-') => (&stem[..letter - 1], &stem[letter - 1..letter]),
        _ => (&stem[..letter], ""),
    };
    if head.is_empty() {
        return (stem, None);
    }
    let last = head.chars().last().unwrap();
    if needs_digit_before && !last.is_ascii_digit() {
        return (stem, None);
    }
    // 区切りなしの `r` は、直前が数字のときだけ（`c012r`）。`Color` のような語は記号にしない。
    if separator.is_empty() && !last.is_ascii_digit() {
        return (stem, None);
    }
    (
        head,
        Some(RetakeMark {
            separator: separator.to_string(),
            mark: stem[letter..].to_string(),
        }),
    )
}

/// セルのフォルダー名から列名を取る：末尾の区切りつきのリテイク記号（`A_r1`・`A-r`）を除く。
/// 区切りの無い形（`B2r`）は列名の一部とみなして残す。
pub fn column_of_folder(name: &str) -> &str {
    match split_retake(name, false) {
        (head, Some(mark)) if !mark.separator.is_empty() => head,
        _ => name,
    }
}

/// リテイク記号のブロックが入っているか。
pub fn has_retake(template: &[Token]) -> bool {
    template.iter().any(|t| t.field == Some(Field::Retake))
}

/// 前の版で読み込んだ作品の規則を今の形にする：セルのファイル名のリテイク記号を番号の前へ
/// 移し（`A_0001_r1` → `A_r1_0001`）、列ごとのセルのフォルダー（`[セル名]`）にも付ける
/// （`A` → `A_r1`）。記号は変わったセルのある列にだけ付く。
pub fn upgrade_retake_places(layout: &mut CutFolderLayout) {
    if has_retake(&layout.cell_file) {
        place_cell_file_retake(&mut layout.cell_file);
    }
    if layout.cell_folder.is_empty() || has_retake(&layout.cell_folder) {
        return;
    }
    if !layout
        .cell_folder
        .iter()
        .any(|t| t.field == Some(Field::Cell))
    {
        return;
    }
    layout.cell_folder.push(retake_block(DEFAULT_SEPARATOR));
}

/// 推定した名前の付け方。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InferredRules {
    /// 書き出しの構成（リテイク記号のブロック入り）。
    pub layout: CutFolderLayout,
    /// カット名（フォルダー名の数字。無ければ空）。
    pub cut: String,
    /// 書き出しのリテイク記号の初期値（読み込んだ名前の次の番号か `r1`）。
    pub retake: String,
}

fn retake_block(separator: &str) -> Token {
    Token::block(Field::Retake).prefix(if separator.is_empty() {
        DEFAULT_SEPARATOR
    } else {
        separator
    })
}

fn text(value: &str) -> Option<Token> {
    (!value.is_empty()).then(|| Token::text(value))
}

/// フォルダー名：カット番号の数字をカット名のブロックに、残りは文字のまま。
fn folder_template(base: &str, separator: &str) -> (Template, String) {
    let cut = guess_cut_number(base);
    let mut template: Template = Vec::new();
    match (!cut.is_empty()).then(|| base.rfind(&cut)).flatten() {
        Some(at) => {
            template.extend(text(&base[..at]));
            template.push(Token::block(Field::Cut).digits(cut.len() as i64));
            template.extend(text(&base[at + cut.len()..]));
        }
        None => template.extend(text(base)),
    }
    template.push(retake_block(separator));
    // 値は 0 を落とした数（digits で戻す）。全部 0 なら "0"。
    let value = cut.trim_start_matches('0');
    let value = if cut.is_empty() {
        String::new()
    } else if value.is_empty() {
        "0".into()
    } else {
        value.to_string()
    };
    (template, value)
}

/// セルのファイル名：列名＋区切り＋番号（桁数つき）。列名で始まらなければ文字のまま。
/// リテイク記号は番号の前に置く（[`place_cell_file_retake`]）。
fn cell_file_template(stem: &str, column: &str) -> Template {
    let (stem, _) = split_retake(stem, true);
    let digits_end = stem
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_ascii_digit())
        .map(|(i, c)| i + c.len_utf8());
    let Some(end) = digits_end else {
        let mut template = vec![
            Token::block(Field::Cell),
            Token::block(Field::Number).digits(4),
        ];
        place_cell_file_retake(&mut template);
        return template;
    };
    let start = stem[..end]
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_ascii_digit())
        .last()
        .map_or(end, |(i, _)| i);
    // 番号の前の部分。前のリテイクの記号（`A_r1_`）は除く。
    let raw_head = &stem[..start];
    let separator = raw_head
        .chars()
        .last()
        .filter(|c| *c == '_' || *c == '-')
        .map_or(String::new(), String::from);
    let body = column_of_folder(&raw_head[..raw_head.len() - separator.len()]);
    let head = format!("{body}{separator}");
    let mut template: Template = Vec::new();
    if !column.is_empty() && py::casefold(&head).starts_with(&py::casefold(column)) {
        template.push(Token::block(Field::Cell));
        template.extend(text(&head[column.len().min(head.len())..]));
    } else {
        template.extend(text(&head));
    }
    template.push(Token::block(Field::Number).digits((end - start) as i64));
    template.extend(text(&stem[end..]));
    place_cell_file_retake(&mut template);
    template
}

/// セルのファイル名のリテイク記号を番号の前へ置く：`A_0001` → `A_r1_0001`、`A0001` →
/// `A_r1_0001`。番号のうしろ（`A_0001_r1`）だと After Effects などが連番として読めない。
/// 記号が空なら元の名前のまま。前の版の規則（番号のうしろ）も直す。
pub fn place_cell_file_retake(template: &mut Template) {
    template.retain(|t| t.field != Some(Field::Retake));
    let Some(number) = template.iter().position(|t| t.field == Some(Field::Number)) else {
        return;
    };
    // 番号の直前の文字が区切りで終わるなら、その区切りの前に記号を入れる。
    let separator = number
        .checked_sub(1)
        .and_then(|i| template[i].text.as_deref())
        .and_then(|text| text.chars().last())
        .filter(|c| *c == '_' || *c == '-');
    match separator {
        Some(sep) => {
            let i = number - 1;
            let joined = template[i].text.clone().unwrap_or_default();
            let before = &joined[..joined.len() - sep.len_utf8()];
            let mut block = Token::block(Field::Retake);
            block.prefix = sep.to_string();
            let mut insert: Vec<Token> = text(before).into_iter().collect();
            insert.push(block);
            insert.push(Token::text(&sep.to_string()));
            template.splice(i..=i, insert);
        }
        None => {
            let mut block = Token::block(Field::Retake);
            block.prefix = DEFAULT_SEPARATOR.to_string();
            block.suffix = DEFAULT_SEPARATOR.to_string();
            template.insert(number, block);
        }
    }
}

/// 読み込んだカットフォルダー（名前 `folder_name`、一覧 `entries`、見つけたもの `contents`）の
/// 名前の付け方を推定する。
pub fn infer_rules(
    folder_name: &str,
    entries: &[ListedEntry],
    contents: &CutFolderContents,
) -> InferredRules {
    let (base, mark) = split_retake(folder_name, false);
    let separator = mark.as_ref().map_or("", |m| m.separator.as_str());
    let (folder, cut) = folder_template(base, separator);
    let retake = mark
        .as_ref()
        .map_or_else(|| DEFAULT_RETAKE.to_string(), RetakeMark::next);

    // セル：最初の列の最初の絵の置き場所と名前から。
    let first = contents
        .cels
        .iter()
        .find_map(|(key, cels)| cels.values().next().map(|path| (key, path)));
    let mut cell_folders: Vec<String> = Vec::new();
    for (_, cels) in &contents.cels {
        for path in cels.values() {
            if let Some((dir, _)) = path.split_once('/') {
                if !cell_folders.contains(&dir.to_string()) {
                    cell_folders.push(dir.to_string());
                }
            }
        }
    }
    let (cell_folder, cell_file, image_format) = match first {
        Some((key, path)) => {
            let column = contents.name_of(key).unwrap_or(key);
            let (dir, name) = match path.split_once('/') {
                Some((dir, name)) => (Some(dir), name),
                None => (None, path.as_str()),
            };
            let cell_folder = match dir {
                // 列ごとのフォルダー（フォルダー名が列名）。変わったセルのある列は、
                // フォルダー名にもリテイク記号を付ける（`A_r1`）。
                Some(dir) => {
                    let separator = match split_retake(dir, false).1 {
                        Some(mark) if !mark.separator.is_empty() => mark.separator,
                        _ => DEFAULT_SEPARATOR.to_string(),
                    };
                    vec![Token::block(Field::Cell), retake_block(&separator)]
                }
                None => Vec::new(),
            };
            let format = if path_suffix(name).eq_ignore_ascii_case(".tga") {
                ImageFormat::Tga
            } else {
                ImageFormat::Png
            };
            (
                cell_folder,
                cell_file_template(path_stem(name), column),
                format,
            )
        }
        None => (
            vec![Token::block(Field::Cell), retake_block(DEFAULT_SEPARATOR)],
            cell_file_template("A0001", "A"),
            ImageFormat::Png,
        ),
    };

    // タイムシート：名前（記号を除いて文字のまま）・置き場所・形式。
    let sheet = contents.timesheets.first();
    let (timesheet, timesheet_folder, timesheet_format, sheet_dir) = match sheet {
        Some(path) => {
            let (dir, name) = match path.rsplit_once('/') {
                Some((dir, name)) => (dir, name),
                None => ("", path.as_str()),
            };
            let (stem, mark) = split_retake(path_stem(name), false);
            let separator = mark.as_ref().map_or("", |m| m.separator.as_str());
            // フォルダーと同じカット番号を含めば、カット名のブロックにする（カット名を
            // 変えればタイムシートの名前も変わる）。
            let (template, sheet_cut) = folder_template(stem, separator);
            let template = if !cut.is_empty() && sheet_cut == cut {
                template
            } else {
                let mut template: Template = text(stem).into_iter().collect();
                template.push(retake_block(separator));
                template
            };
            let format = if path_suffix(name).eq_ignore_ascii_case(".tdts") {
                SheetFormat::Tdts
            } else {
                SheetFormat::Xdts
            };
            (
                template,
                text(dir).into_iter().collect(),
                format,
                dir.to_string(),
            )
        }
        None => (Vec::new(), Vec::new(), SheetFormat::Xdts, String::new()),
    };

    // そのほかのフォルダー（_pool など）は、名前のまま空のフォルダーとして作る。
    let mut extra_folders: Vec<Template> = Vec::new();
    let mut dirs: Vec<&ListedEntry> = entries.iter().filter(|e| e.is_dir).collect();
    dirs.sort_by_key(|e| py::casefold(&e.name));
    for entry in dirs {
        let name = entry.name.as_str();
        if name.starts_with('.') || cell_folders.iter().any(|d| d == name) || name == sheet_dir {
            continue;
        }
        extra_folders.push(vec![Token::text(name)]);
    }

    InferredRules {
        layout: CutFolderLayout {
            folder,
            cell_folder,
            cell_file,
            timesheet,
            timesheet_folder,
            extra_folders,
            image_format,
            timesheet_format,
            write_timesheet: sheet.is_some(),
        },
        cut,
        retake,
    }
}

/// 元のカットフォルダーからそのまま写すもの（[`reuse_originals`] の結果）。パスはカット
/// フォルダーからの相対（`/` 区切り）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reused {
    /// （書き出しのパス, 元のパス）：変わっていないセルの画像。
    pub files: Vec<(String, String)>,
    /// （元のフォルダー, 書き出しのフォルダー）：名前が変わる列のフォルダー（`A` → `A_r1`）。
    pub renamed: Vec<(String, String)>,
}

/// 書き出しの計画のうち、読み込んだときから変わっていないセル（`retake` が偽）を、元の
/// カットフォルダーのファイルのまま写すようにする。
///
/// - 元の画像が同じ形式（拡張子）のときだけ写す（形式を変えたら書き直す）。
/// - 変わった絵の無い列は、フォルダーもファイルも元の名前のまま（計画のパスを元のパスに
///   戻す。前のリテイクで付いた `A_r1` も残る）。
/// - 変わった絵のある列は計画の名前（`A_r1/A_r1_0001.png`）にそろえ、連番を崩さない。
///   変わっていない絵は中身と更新日時が元のまま。
pub fn reuse_originals(
    plan: &mut ExportPlan,
    contents: &CutFolderContents,
    format: ImageFormat,
) -> Reused {
    keep_untouched_names(plan, contents, format);
    let mut reused = Reused::default();
    let extension = format!(".{}", format.extension());
    for (relative, cel) in &plan.files {
        let Some(column) = contents.column(&cel.cell) else {
            continue;
        };
        let plan_dir = parent_dir(relative);
        // 列のフォルダーの名前が変わるか（どの絵のフォルダーも同じ）。
        if let Some(src_dir) = column
            .values()
            .find_map(|p| p.split_once('/').map(|(d, _)| d))
        {
            if !plan_dir.is_empty()
                && src_dir != plan_dir
                && !reused.renamed.iter().any(|(from, _)| from == src_dir)
            {
                reused
                    .renamed
                    .push((src_dir.to_string(), plan_dir.to_string()));
            }
        }
        if cel.retake {
            continue;
        }
        let Some(source) = column.get(&cel.number) else {
            continue;
        };
        if !path_suffix(source).eq_ignore_ascii_case(&extension) {
            continue;
        }
        reused.files.push((relative.clone(), source.clone()));
    }
    reused
}

fn parent_dir(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// 変わった絵が無く、全部の絵が元のフォルダーに同じ形式であり、全部が一つのフォルダー
/// にある列は、計画のパスを元のパスに戻す。
fn keep_untouched_names(plan: &mut ExportPlan, contents: &CutFolderContents, format: ImageFormat) {
    let extension = format!(".{}", format.extension());
    let mut cells: Vec<String> = Vec::new();
    for (_, cel) in &plan.files {
        if !cells.contains(&cel.cell) {
            cells.push(cel.cell.clone());
        }
    }
    for cell in cells {
        let Some(column) = contents.column(&cell) else {
            continue;
        };
        let indices: Vec<usize> = (0..plan.files.len())
            .filter(|&i| plan.files[i].1.cell == cell)
            .collect();
        let mut originals = Vec::with_capacity(indices.len());
        for &i in &indices {
            let cel = &plan.files[i].1;
            match column.get(&cel.number) {
                Some(source)
                    if !cel.retake && path_suffix(source).eq_ignore_ascii_case(&extension) =>
                {
                    originals.push(source.clone())
                }
                _ => break,
            }
        }
        if originals.len() != indices.len() {
            continue;
        }
        let src_dir = parent_dir(&originals[0]).to_string();
        if originals.iter().any(|p| parent_dir(p) != src_dir) {
            continue;
        }
        // 他の列のパスと重なるなら戻さない。
        let collides = originals.iter().any(|original| {
            plan.files
                .iter()
                .any(|(path, cel)| cel.cell != cell && path.eq_ignore_ascii_case(original))
        });
        if collides {
            continue;
        }
        let old_dirs: Vec<String> = indices
            .iter()
            .map(|&i| parent_dir(&plan.files[i].0).to_string())
            .collect();
        for (&i, original) in indices.iter().zip(originals) {
            plan.files[i].0 = original;
        }
        // 使わなくなった列のフォルダーを元のフォルダーに置き換える（並びは保つ）。
        if !src_dir.is_empty() {
            let unused = |dir: &String| {
                old_dirs.contains(dir)
                    && *dir != src_dir
                    && !plan.files.iter().any(|(path, _)| parent_dir(path) == dir)
            };
            let mut folders: Vec<String> = Vec::with_capacity(plan.folders.len() + 1);
            for folder in &plan.folders {
                let folder = if unused(folder) {
                    src_dir.clone()
                } else {
                    folder.clone()
                };
                if !folders.contains(&folder) {
                    folders.push(folder);
                }
            }
            if !folders.contains(&src_dir) {
                folders.push(src_dir);
            }
            plan.folders = folders;
        }
    }
}

/// 64 bit の FNV-1a（変わったかどうかを見るための指紋。版をまたいでも同じ値）。
pub fn fingerprint(chunks: &[&[u8]]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for chunk in chunks {
        for &b in *chunk {
            hash ^= b as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        // 区切り（["ab","c"] と ["a","bc"] を分ける）。
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// 書き出す絵ごとの指紋（セル名, セル番号, 指紋）。読み込んだときと比べて、変わったセルを
/// 見分ける（ファイル名にリテイク記号を付ける）。
pub fn cel_fingerprints(
    document: &crate::document::model::Document,
) -> Result<Vec<(String, i64, u64)>, crate::error::Error> {
    let (cels, _) = super::sheet::cut_folder_cels(document);
    cels.into_iter()
        .map(|cel| {
            let image = super::drawing_at(document, cel.frame, cel.layer_index)?;
            let size = [image.width() as u64, image.height() as u64];
            let size: Vec<u8> = size.iter().flat_map(|v| v.to_le_bytes()).collect();
            Ok((cel.cell, cel.number, fingerprint(&[&size, image.rgba()])))
        })
        .collect()
}

/// タイミング（列の名前・並びとセル番号の出し方）の指紋。タイムシートの名前に
/// リテイク記号を付けるかを決める。
pub fn timing_fingerprint(
    document: &crate::document::model::Document,
) -> Result<u64, crate::error::Error> {
    let text = super::sheet::sheet_text(
        document,
        SheetFormat::Xdts,
        "",
        &super::cut_folder::SheetHeader::default(),
        None,
    )?;
    Ok(fingerprint(&[text.as_bytes()]))
}

#[cfg(test)]
mod tests {
    use super::super::cut_folder::{plan_export, render, scan_cut_folder, CelSource, Values};
    use super::*;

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

    fn cel(cell: &str, number: i64, retake: bool) -> CelSource {
        CelSource {
            layer_index: 0,
            cell: cell.into(),
            number,
            frame: 0,
            retake,
        }
    }

    #[test]
    fn retake_marks_are_split_only_where_they_look_like_marks() {
        let mark = |s: &str, d| split_retake(s, d).1.map(|m| (m.separator, m.mark));
        assert_eq!(mark("c012_r1", false), Some(("_".into(), "r1".into())));
        assert_eq!(mark("c012_R2", false), Some(("_".into(), "R2".into())));
        assert_eq!(mark("c012r", false), Some(("".into(), "r".into())));
        assert_eq!(mark("c012-r3", false), Some(("-".into(), "r3".into())));
        assert_eq!(split_retake("c012_r1", false).0, "c012");
        // 語の終わりの r は記号ではない。
        assert_eq!(mark("Color", false), None);
        assert_eq!(mark("r1", false), None);
        // セルは記号の前が数字のときだけ。
        assert_eq!(split_retake("A_0001_r1", true).0, "A_0001");
        assert_eq!(mark("Ar0001", true), None);
        assert_eq!(mark("R0001", true), None);
        // 次の番号。
        let next = |s: &str| split_retake(s, false).1.unwrap().next();
        assert_eq!(next("c012_r1"), "r2");
        assert_eq!(next("c012_R9"), "R10");
        assert_eq!(next("c012r"), "r2");
    }

    fn round_trip(folder: &str, entries: Vec<ListedEntry>, cels: &[CelSource]) -> Vec<String> {
        let contents = scan_cut_folder(&entries);
        let rules = infer_rules(folder, &entries, &contents);
        let values = Values {
            cut: Some(rules.cut.clone()),
            ..Values::default()
        };
        let plan = plan_export(&rules.layout, &values, cels);
        assert!(plan.ok(), "{:?}", plan.problems);
        let mut out = vec![plan.folder_name.clone()];
        out.extend(plan.folders.iter().cloned());
        out.extend(plan.files.iter().map(|(p, _)| p.clone()));
        out.extend(plan.timesheet_path.clone());
        out
    }

    #[test]
    fn pma_standard_folder_comes_back_with_the_same_names() {
        let entries = vec![
            dir("A", vec![file("A0001.png"), file("A0002.png")]),
            file("title_01_c012.xdts"),
        ];
        let out = round_trip(
            "title_01_c012",
            entries,
            &[cel("A", 1, false), cel("A", 2, false)],
        );
        assert_eq!(
            out,
            vec![
                "title_01_c012",
                "A",
                "A/A0001.png",
                "A/A0002.png",
                "title_01_c012.xdts"
            ]
        );
    }

    #[test]
    fn ts_pool_folder_comes_back_and_retake_goes_where_it_should() {
        let entries = vec![
            dir("A", vec![file("A_0001.png")]),
            dir("B", vec![file("B_0001.png")]),
            dir("_pool", vec![]),
            dir("_ts", vec![file("c012.tdts")]),
        ];
        let contents = scan_cut_folder(&entries);
        let rules = infer_rules("TITLE_C012", &entries, &contents);
        assert_eq!(rules.cut, "12");
        assert_eq!(rules.retake, "r1");
        assert_eq!(rules.layout.timesheet_format, SheetFormat::Tdts);
        let cels = [cel("A", 1, true), cel("B", 1, false)];
        // そのまま（記号なし）。
        let plain = Values {
            cut: Some(rules.cut.clone()),
            ..Values::default()
        };
        let plan = plan_export(&rules.layout, &plain, &cels);
        assert_eq!(plan.folder_name, "TITLE_C012");
        assert_eq!(plan.folders, vec!["A", "B", "_pool", "_ts"]);
        assert_eq!(plan.files[0].0, "A/A_0001.png");
        assert_eq!(plan.timesheet_path.as_deref(), Some("_ts/c012.tdts"));
        // リテイク：フォルダーは必ず、セルは変わったものだけ（その列のフォルダーにも）、
        // シートはタイミングが変わったら。
        let retake = Values {
            retake: Some("r1".into()),
            ..plain.clone()
        };
        let plan = plan_export(&rules.layout, &retake, &cels);
        assert_eq!(plan.folder_name, "TITLE_C012_r1");
        // 記号は番号の前（連番として読める）。
        assert_eq!(plan.files[0].0, "A_r1/A_r1_0001.png");
        assert_eq!(plan.files[1].0, "B/B_0001.png");
        assert_eq!(plan.folders, vec!["A_r1", "B", "_pool", "_ts"]);
        assert_eq!(plan.timesheet_path.as_deref(), Some("_ts/c012.tdts"));
        let sheet = Values {
            retake_sheet: true,
            ..retake
        };
        let plan = plan_export(&rules.layout, &sheet, &cels);
        assert_eq!(plan.timesheet_path.as_deref(), Some("_ts/c012_r1.tdts"));
        // タイムシートもカット番号を含むので、カット名を変えれば一緒に変わる。
        let other = Values {
            cut: Some("13".into()),
            ..plain
        };
        let plan = plan_export(&rules.layout, &other, &cels);
        assert_eq!(plan.folder_name, "TITLE_C013");
        assert_eq!(plan.timesheet_path.as_deref(), Some("_ts/c013.tdts"));
    }

    #[test]
    fn a_timesheet_with_another_number_keeps_its_name() {
        let entries = vec![dir("A", vec![file("A0001.png")]), file("sheet_7.xdts")];
        let contents = scan_cut_folder(&entries);
        let rules = infer_rules("c012", &entries, &contents);
        let values = Values {
            cut: Some("13".into()),
            ..Values::default()
        };
        let plan = plan_export(&rules.layout, &values, &[cel("A", 1, false)]);
        assert_eq!(plan.timesheet_path.as_deref(), Some("sheet_7.xdts"));
    }

    #[test]
    fn an_existing_mark_suggests_the_next_one_and_is_not_repeated() {
        let entries = vec![file("A_0001_r1.png"), file("cut5_r1.xdts")];
        let contents = scan_cut_folder(&entries);
        // 記号つきのセルも番号 1 として読む。
        assert_eq!(
            contents.cels[0].1.keys().copied().collect::<Vec<_>>(),
            vec![1]
        );
        assert_eq!(contents.names[0].1, "A");
        let rules = infer_rules("cut5_r1", &entries, &contents);
        assert_eq!(rules.retake, "r2");
        assert!(rules.layout.cell_folder.is_empty());
        let values = Values {
            cut: Some(rules.cut.clone()),
            retake: Some(rules.retake.clone()),
            retake_sheet: true,
            ..Values::default()
        };
        assert_eq!(render(&rules.layout.folder, &values), "cut5_r2");
        let plan = plan_export(&rules.layout, &values, &[cel("A", 1, true)]);
        // 番号の前に付ける（後ろには付けない）。
        assert_eq!(plan.files[0].0, "A_r2_0001.png");
        assert_eq!(plan.timesheet_path.as_deref(), Some("cut5_r2.xdts"));
    }

    #[test]
    fn names_without_numbers_stay_as_text() {
        let entries = vec![dir("A", vec![file("A0001.png")]), file("sheet.xdts")];
        let out = round_trip("最終", entries, &[cel("A", 1, false)]);
        assert_eq!(out, vec!["最終", "A", "A/A0001.png", "sheet.xdts"]);
    }

    #[test]
    fn retaken_column_folders_are_read_as_the_same_column() {
        assert_eq!(column_of_folder("A_r1"), "A");
        assert_eq!(column_of_folder("A-R2"), "A");
        assert_eq!(column_of_folder("B2r"), "B2r");
        assert_eq!(column_of_folder("Color"), "Color");
        let entries = vec![
            dir("A_r1", vec![file("A0001_r1.png"), file("A0002.png")]),
            dir("B", vec![file("B0001.png")]),
            file("c012_r1.xdts"),
        ];
        let contents = scan_cut_folder(&entries);
        let column = contents.column("A").unwrap();
        assert_eq!(
            column.get(&1).map(String::as_str),
            Some("A_r1/A0001_r1.png")
        );
        assert_eq!(contents.name_of("a"), Some("A"));
        // 記号つきの列のフォルダーは、空のフォルダーとして写さない。
        let rules = infer_rules("c012_r1", &entries, &contents);
        assert!(rules.layout.extra_folders.is_empty());
        assert!(has_retake(&rules.layout.cell_folder));
    }

    #[test]
    fn unchanged_cels_keep_their_original_files() {
        let entries = vec![
            dir(
                "A",
                vec![file("A0001_r1.png"), file("A0002.png"), file("A0003.tga")],
            ),
            dir("B", vec![file("B0001.png")]),
            file("c012.xdts"),
        ];
        let contents = scan_cut_folder(&entries);
        let rules = infer_rules("c012", &entries, &contents);
        let values = Values {
            cut: Some(rules.cut.clone()),
            retake: Some(rules.retake.clone()),
            ..Values::default()
        };
        let cels = [
            cel("A", 1, false),
            cel("A", 2, true),
            cel("A", 3, false),
            cel("B", 1, false),
        ];
        let mut plan = plan_export(&rules.layout, &values, &cels);
        assert!(plan.ok(), "{:?}", plan.problems);
        let reused = reuse_originals(&mut plan, &contents, rules.layout.image_format);
        let names: Vec<&str> = plan.files.iter().map(|(p, _)| p.as_str()).collect();
        // 変わったセルのある列は、フォルダーも列の全部のファイル名も A_r1（連番が分かれない）。
        assert_eq!(
            names,
            vec![
                "A_r1/A_r1_0001.png",
                "A_r1/A_r1_0002.png",
                "A_r1/A_r1_0003.png",
                "B/B0001.png"
            ]
        );
        assert_eq!(
            reused.files,
            vec![
                (
                    "A_r1/A_r1_0001.png".to_string(),
                    "A/A0001_r1.png".to_string()
                ),
                ("B/B0001.png".to_string(), "B/B0001.png".to_string()),
            ]
        );
        // TGA だった絵は PNG に書き直すので写さない。
        assert_eq!(reused.renamed, vec![("A".to_string(), "A_r1".to_string())]);
        // 変わった絵の無い列 B は元の名前のまま。
        assert_eq!(plan.folders, ["A_r1", "B"]);
    }

    #[test]
    fn retake_note_lists_changed_cels_next_to_the_memo() {
        use crate::export::{cut_folder_retake_note, RetakeNote};
        let layout = super::super::cut_folder::pma_standard_layout();
        let values = Values {
            cut: Some("12".into()),
            retake: Some("r1".into()),
            ..Values::default()
        };
        let cels = [
            cel("A", 5, true),
            cel("A", 1, false),
            cel("A", 2, true),
            cel("B", 1, true),
        ];
        let plan = plan_export(&layout, &values, &cels);
        let note = RetakeNote {
            retake: "r1",
            date: "2026-12-12",
            timing_changed: true,
            text: "目パチ",
        };
        let (path, text) = cut_folder_retake_note(&plan, &note).unwrap();
        let memo = plan.memo_path();
        let dir = memo.rsplit_once('/').map_or("", |(d, _)| d);
        let expected = if dir.is_empty() {
            "_retake_r1_20261212.txt".to_string()
        } else {
            format!("{dir}/_retake_r1_20261212.txt")
        };
        assert_eq!(path, expected);
        assert_eq!(
            text,
            "リテイク r1　2026-12-12\n\n直したセル\nA　2, 5\nB　1\n\nタイムシートのタイミングを直した\n\n目パチ\n"
        );
        // 記号が空なら書かない。
        let none = RetakeNote {
            retake: " ",
            ..note
        };
        assert!(cut_folder_retake_note(&plan, &none).is_none());
    }

    #[test]
    fn untouched_columns_keep_their_names_from_an_earlier_retake() {
        // 1回目のリテイクで A_r1 になったカットを読み、今度は B だけ直す。
        let entries = vec![
            dir("A_r1", vec![file("A_r1_0001.png"), file("A_r1_0002.png")]),
            dir("B", vec![file("B_0001.png"), file("B_0002.png")]),
            file("c012_r1.xdts"),
        ];
        let contents = scan_cut_folder(&entries);
        let rules = infer_rules("c012_r1", &entries, &contents);
        let values = Values {
            cut: Some(rules.cut.clone()),
            retake: Some("r2".to_string()),
            ..Values::default()
        };
        let cels = [
            cel("A", 1, false),
            cel("A", 2, false),
            cel("B", 1, true),
            cel("B", 2, false),
        ];
        let mut plan = plan_export(&rules.layout, &values, &cels);
        assert!(plan.ok(), "{:?}", plan.problems);
        let reused = reuse_originals(&mut plan, &contents, rules.layout.image_format);
        let names: Vec<&str> = plan.files.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "A_r1/A_r1_0001.png",
                "A_r1/A_r1_0002.png",
                "B_r2/B_r2_0001.png",
                "B_r2/B_r2_0002.png"
            ]
        );
        assert_eq!(plan.folders, ["A_r1", "B_r2"]);
        assert_eq!(reused.renamed, vec![("B".to_string(), "B_r2".to_string())]);
        assert_eq!(reused.files.len(), 3);
    }

    #[test]
    fn retake_marks_before_the_number_are_read_and_old_rules_are_moved() {
        // 書き出した A_r1/A_r1_0001.png も列 A・番号 1。
        let entries = vec![
            dir("A_r1", vec![file("A_r1_0001.png"), file("A_r1_0002.png")]),
            file("A_r1_0003.png"),
        ];
        let contents = scan_cut_folder(&entries);
        assert_eq!(contents.names.len(), 1);
        assert_eq!(
            contents
                .column("A")
                .unwrap()
                .keys()
                .copied()
                .collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        // 読み直した規則も A_r2_0001 になる（A_r1_r2_0001 にならない）。
        let rules = infer_rules("c012_r1", &entries, &contents);
        let values = Values {
            cut: Some(rules.cut.clone()),
            retake: Some(rules.retake.clone()),
            ..Values::default()
        };
        let plan = plan_export(&rules.layout, &values, &[cel("A", 1, true)]);
        assert_eq!(plan.files[0].0, "A_r2/A_r2_0001.png");
        // 前の版の規則（番号のうしろに記号）を移す。
        let mut old = CutFolderLayout {
            cell_folder: vec![Token::block(Field::Cell)],
            cell_file: vec![
                Token::block(Field::Cell),
                Token::text("_"),
                Token::block(Field::Number).digits(4),
                retake_block("_"),
            ],
            ..CutFolderLayout::default()
        };
        upgrade_retake_places(&mut old);
        let values = Values {
            cell: Some("A".into()),
            number: Some(1),
            retake: Some("r1".into()),
            ..Values::default()
        };
        assert_eq!(render(&old.cell_file, &values), "A_r1_0001");
        assert_eq!(render(&old.cell_folder, &values), "A_r1");
        let plain = Values {
            retake: None,
            ..values
        };
        assert_eq!(render(&old.cell_file, &plain), "A_0001");
    }

    #[test]
    fn fingerprints_differ_by_content_and_split() {
        assert_eq!(fingerprint(&[b"abc"]), fingerprint(&[b"abc"]));
        assert_ne!(fingerprint(&[b"abc"]), fingerprint(&[b"abd"]));
        assert_ne!(fingerprint(&[b"ab", b"c"]), fingerprint(&[b"a", b"bc"]));
    }
}
