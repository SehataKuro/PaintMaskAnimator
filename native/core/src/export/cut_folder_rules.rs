//! 読み込んだカットフォルダーの名前の付け方（#120）。
//!
//! カットフォルダーを読み込んだとき、その名前の付け方を [`CutFolderLayout`] として推定する。
//! 書き出しでは、それにリテイク記号のブロック（[`Field::Retake`]）を足した形で、元と同じ
//! 名前・並びのフォルダーを作る。推定できない所は、元の名前をそのまま文字として持つ。
//!
//! リテイク記号は名前の末尾の `_r1`・`_R2`・`-r`・`r3` のような形（区切りは `_` か `-`、
//! 区切りなしでも可）。読み込んだ名前に付いていれば、次の番号を書き出しの初期値にする。

use super::cut_folder::{
    guess_cut_number, path_stem, path_suffix, CutFolderContents, CutFolderLayout, Field,
    ImageFormat, ListedEntry, SheetFormat, Template, Token,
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
fn cell_file_template(stem: &str, column: &str) -> Template {
    let (stem, _) = split_retake(stem, true);
    let digits_end = stem
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_ascii_digit())
        .map(|(i, c)| i + c.len_utf8());
    let Some(end) = digits_end else {
        return vec![
            Token::block(Field::Cell),
            Token::block(Field::Number).digits(4),
        ];
    };
    let start = stem[..end]
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_ascii_digit())
        .last()
        .map_or(end, |(i, _)| i);
    let head = &stem[..start];
    let mut template: Template = Vec::new();
    if !column.is_empty() && py::casefold(head).starts_with(&py::casefold(column)) {
        template.push(Token::block(Field::Cell));
        template.extend(text(&head[column.len().min(head.len())..]));
    } else {
        template.extend(text(head));
    }
    template.push(Token::block(Field::Number).digits((end - start) as i64));
    template.extend(text(&stem[end..]));
    template.push(retake_block(DEFAULT_SEPARATOR));
    template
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
                // 列ごとのフォルダー（フォルダー名が列名）。
                Some(_) => vec![Token::block(Field::Cell)],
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
            vec![Token::block(Field::Cell)],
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
        // リテイク：フォルダーは必ず、セルは変わったものだけ、シートはタイミングが変わったら。
        let retake = Values {
            retake: Some("r1".into()),
            ..plain.clone()
        };
        let plan = plan_export(&rules.layout, &retake, &cels);
        assert_eq!(plan.folder_name, "TITLE_C012_r1");
        assert_eq!(plan.files[0].0, "A/A_0001_r1.png");
        assert_eq!(plan.files[1].0, "B/B_0001.png");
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
        assert_eq!(plan.files[0].0, "A_0001_r2.png");
        assert_eq!(plan.timesheet_path.as_deref(), Some("cut5_r2.xdts"));
    }

    #[test]
    fn names_without_numbers_stay_as_text() {
        let entries = vec![dir("A", vec![file("A0001.png")]), file("sheet.xdts")];
        let out = round_trip("最終", entries, &[cel("A", 1, false)]);
        assert_eq!(out, vec!["最終", "A", "A/A0001.png", "sheet.xdts"]);
    }

    #[test]
    fn fingerprints_differ_by_content_and_split() {
        assert_eq!(fingerprint(&[b"abc"]), fingerprint(&[b"abc"]));
        assert_ne!(fingerprint(&[b"abc"]), fingerprint(&[b"abd"]));
        assert_ne!(fingerprint(&[b"ab", b"c"]), fingerprint(&[b"a", b"bc"]));
    }
}
