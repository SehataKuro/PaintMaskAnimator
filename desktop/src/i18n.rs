//! 画面の言葉の翻訳（Qt 版の i18n.py）。
//!
//! 画面は日本語で書き、日本語の文がそのまま鍵になる（翻訳が無ければ日本語のまま）。
//! 英語の訳は Qt 版の `paintmaskanimator/translations/paintmaskanimator_en.ts` から作った
//! `i18n/en.json`（日本語 → 英語の表）を使う。メニュー（Rust）も画面（i18n.js）も同じ表を引く。
//!
//! 表を作り直すには：`PMA_UPDATE_I18N=1 cargo test i18n`（.ts から en.json を書き出す）。
//! 普段の `cargo test` は、en.json が .ts と同じかを確かめる。
//!
//! Tauri の版で足した言葉（.ts に無い）は `i18n/en_extra.json` に手で書く。en.json と
//! 同じ鍵は置かない（テストで確かめる）。Rust も画面も、二つを合わせた表を引く。
//!
//! Rust で作る文（状態の行・知らせ・履歴の名前など）は [`t`]・[`tf`] で訳す。言語は起動の
//! とき画面が [`i18n_init`] を呼んで決める（それまでは日本語）。

use std::collections::BTreeMap;
use std::sync::{OnceLock, RwLock};

/// 英語の表（日本語 → 英語）。
const EN_JSON: &str = include_str!("../i18n/en.json");
/// Tauri の版で足した言葉の英語の表（日本語 → 英語）。
const EN_EXTRA_JSON: &str = include_str!("../i18n/en_extra.json");

/// 元の言語。
pub const DEFAULT_LANGUAGE: &str = "ja";

fn english() -> &'static BTreeMap<String, String> {
    static TABLE: OnceLock<BTreeMap<String, String>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table: BTreeMap<String, String> =
            serde_json::from_str(EN_EXTRA_JSON).unwrap_or_default();
        let qt: BTreeMap<String, String> = serde_json::from_str(EN_JSON).unwrap_or_default();
        table.extend(qt);
        table
    })
}

/// 言語の表の JSON（画面の i18n.js が読む）。日本語なら空の表。
pub fn catalogue_json(language: &str) -> &'static str {
    static JSON: OnceLock<String> = OnceLock::new();
    if language == "en" {
        JSON.get_or_init(|| serde_json::to_string(english()).unwrap_or_else(|_| "{}".into()))
    } else {
        "{}"
    }
}

/// 今の言語（起動のとき [`set_language`] で決める。それまでは日本語）。
static LANGUAGE: RwLock<String> = RwLock::new(String::new());

/// Rust で作る文の言語を決める。
pub fn set_language(language: &str) {
    if let Ok(mut current) = LANGUAGE.write() {
        *current = language.to_string();
    }
}

/// 今の言語。
pub fn language() -> String {
    LANGUAGE
        .read()
        .ok()
        .map(|l| l.clone())
        .filter(|l| !l.is_empty())
        .unwrap_or_else(|| DEFAULT_LANGUAGE.to_string())
}

/// 今の言語へ訳す（[`tr`] と同じ。言語は [`set_language`] のもの）。
pub fn t(text: &str) -> String {
    tr(&language(), text)
}

/// 今の言語へ訳し、`{name}` の形の差し込みを埋める（Qt の tr(...).format(...)、画面の
/// i18n.js の tr(text, values) と同じ）。
pub fn tf(text: &str, values: &[(&str, &dyn std::fmt::Display)]) -> String {
    fill(t(text), values)
}

/// よそで作られた文（`native/` のコアが返すエラー・知らせなど）を今の言語へ訳す。
///
/// コアは Qt 版と共有で、日本語の文を作って返す（Qt 版も表にある文だけ訳していた）。
/// ここでは表の鍵とそのまま同じならその訳を、`{name}` を含む鍵（「不正な PNG: {message}」
/// など）なら形で照らし合わせ、差し込まれた部分もさらに訳して埋める。複数行は行ごとに訳す。
/// 合う鍵が無ければそのまま返す（OS のエラーの文・パスなど）。
pub fn msg(text: &str) -> String {
    if language() != "en" {
        return text.to_string();
    }
    translate_message(english(), patterns(), text, 0)
}

/// [`msg`] の、エラーを受け取る形（`.map_err(i18n::err)`）。
pub fn err(error: impl std::fmt::Display) -> String {
    msg(&error.to_string())
}

/// `{name}` を含む鍵を、照らし合わせる形にしたもの。
struct Pattern {
    /// 差し込みの前後の文字（`literals.len() == names.len() + 1`）。
    literals: Vec<String>,
    names: Vec<String>,
    /// 訳（`{name}` を含む）。
    english: String,
}

impl Pattern {
    fn parse(key: &str, english: &str) -> Option<Pattern> {
        let mut literals = vec![String::new()];
        let mut names = Vec::new();
        let mut rest = key;
        while let Some(open) = rest.find('{') {
            let after = &rest[open + 1..];
            let close = after.find('}');
            let name = close.map(|c| &after[..c]).filter(|n| {
                !n.is_empty()
                    && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                    && !n.starts_with(|c: char| c.is_ascii_digit())
            });
            if let (Some(name), Some(close)) = (name, close) {
                literals.last_mut()?.push_str(&rest[..open]);
                names.push(name.to_string());
                literals.push(String::new());
                rest = &after[close + 1..];
            } else {
                literals.last_mut()?.push_str(&rest[..=open]);
                rest = after;
            }
        }
        literals.last_mut()?.push_str(rest);
        // 差し込みが無い鍵は、そのままの照らし合わせで足りる。差し込みが隣り合う鍵と、
        // 文字が少なすぎる鍵（「{a}{b}」「{x}」など）は、どこで切るか決まらないので使わない。
        if names.is_empty() {
            return None;
        }
        let fixed: usize = literals.iter().map(|l| l.chars().count()).sum();
        let adjacent = literals[1..literals.len() - 1].iter().any(String::is_empty);
        if adjacent || fixed < 2 {
            return None;
        }
        Some(Pattern {
            literals,
            names,
            english: english.to_string(),
        })
    }

    /// 改行を含む鍵か。
    fn multiline(&self) -> bool {
        self.literals.iter().any(|l| l.contains('\n'))
    }

    /// `text` がこの形なら、差し込まれた部分（名前と値）を返す。
    fn capture<'a>(&self, text: &'a str) -> Option<Vec<(&str, &'a str)>> {
        let first = &self.literals[0];
        let last = &self.literals[self.literals.len() - 1];
        let mut rest = text.strip_prefix(first.as_str())?;
        rest = rest.strip_suffix(last.as_str())?;
        let mut values = Vec::with_capacity(self.names.len());
        for (index, name) in self.names.iter().enumerate() {
            let value = if index + 1 < self.names.len() {
                let next = &self.literals[index + 1];
                let at = rest.find(next.as_str())?;
                let value = &rest[..at];
                rest = &rest[at + next.len()..];
                value
            } else {
                rest
            };
            if value.is_empty() {
                return None;
            }
            values.push((name.as_str(), value));
        }
        Some(values)
    }
}

/// 表の `{name}` を含む鍵。決まった文字の多い（はっきりした）形から先に試す。
fn patterns() -> &'static [Pattern] {
    static PATTERNS: OnceLock<Vec<Pattern>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        let mut list: Vec<Pattern> = english()
            .iter()
            .filter_map(|(key, english)| Pattern::parse(key, english))
            .collect();
        list.sort_by_key(|p| {
            std::cmp::Reverse(p.literals.iter().map(|l| l.chars().count()).sum::<usize>())
        });
        list
    })
}

fn translate_message(
    table: &BTreeMap<String, String>,
    patterns: &[Pattern],
    text: &str,
    depth: usize,
) -> String {
    if let Some(found) = table.get(text) {
        return found.clone();
    }
    if depth >= 4 {
        return text.to_string();
    }
    // 複数行の文は、まず改行を含む鍵（「{name} を読み込めません。\n{error}」など）の形で全体を
    // 照らし合わせ、合わなければ行ごとに訳す。1 行の鍵は 1 行の文にだけ当てる。
    let multiline = text.contains('\n');
    for pattern in patterns {
        if pattern.multiline() != multiline {
            continue;
        }
        if let Some(values) = pattern.capture(text) {
            let mut out = pattern.english.clone();
            for (name, value) in values {
                let value = translate_message(table, patterns, value, depth + 1);
                out = out.replace(&format!("{{{name}}}"), &value);
            }
            return out;
        }
    }
    if multiline {
        return text
            .split('\n')
            .map(|line| translate_message(table, patterns, line, depth + 1))
            .collect::<Vec<_>>()
            .join("\n");
    }
    text.to_string()
}

/// 訳した文の `{name}` を埋める。
fn fill(mut out: String, values: &[(&str, &dyn std::fmt::Display)]) -> String {
    for (name, value) in values {
        out = out.replace(&format!("{{{name}}}"), &value.to_string());
    }
    out
}

/// 起動のとき画面（i18n.js）が最初に呼ぶ：OS の言語（navigator.languages）と設定で
/// 言語を決め、Rust の文の言語にもして、表を返す。
#[tauri::command]
pub fn i18n_init(
    shell: tauri::State<crate::shell::ShellShared>,
    languages: Vec<String>,
) -> serde_json::Value {
    let setting = shell.lock().unwrap().prefs.language();
    let language = resolve(&setting, &languages);
    set_language(&language);
    serde_json::json!({ "language": language, "catalogue": catalogue_json(&language) })
}

/// `text` を `language` へ訳す。訳が無ければそのまま返す。
pub fn tr(language: &str, text: &str) -> String {
    if language == "en" {
        if let Some(found) = english().get(text) {
            return found.clone();
        }
    }
    text.to_string()
}

/// 設定の言語（"system"・"ja"・"en"）と OS の言語の並びから、使う言語を決める
/// （i18n.system_language：最初に合う言語。無ければ日本語）。
pub fn resolve(setting: &str, system: &[String]) -> String {
    if setting == "ja" || setting == "en" {
        return setting.to_string();
    }
    for name in system {
        let code = name
            .replace('-', "_")
            .split('_')
            .next()
            .unwrap_or("")
            .to_lowercase();
        if code == "ja" || code == "en" {
            return code;
        }
    }
    DEFAULT_LANGUAGE.to_string()
}

/// Qt Linguist の .ts（文脈は一つ）から、訳のある項目を日本語 → 訳の表にする。
#[cfg(test)]
fn parse_ts(text: &str) -> BTreeMap<String, String> {
    fn unescape(s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        let mut rest = s;
        while let Some(i) = rest.find('&') {
            out.push_str(&rest[..i]);
            rest = &rest[i..];
            let Some(end) = rest.find(';') else { break };
            let entity = &rest[1..end];
            let decoded = match entity {
                "lt" => Some('<'),
                "gt" => Some('>'),
                "amp" => Some('&'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ if entity.starts_with("#x") => u32::from_str_radix(&entity[2..], 16)
                    .ok()
                    .and_then(char::from_u32),
                _ if entity.starts_with('#') => entity[1..].parse().ok().and_then(char::from_u32),
                _ => None,
            };
            match decoded {
                Some(c) => {
                    out.push(c);
                    rest = &rest[end + 1..];
                }
                None => {
                    out.push('&');
                    rest = &rest[1..];
                }
            }
        }
        out.push_str(rest);
        out
    }
    fn between<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
        let start = text.find(open)? + open.len();
        let end = text[start..].find(close)? + start;
        Some(&text[start..end])
    }
    let mut table = BTreeMap::new();
    for message in text.split("<message>").skip(1) {
        let Some(message) = message.split("</message>").next() else {
            continue;
        };
        let Some(source) = between(message, "<source>", "</source>") else {
            continue;
        };
        // <translation> か <translation type="unfinished"> など。
        let Some(start) = message.find("<translation") else {
            continue;
        };
        let rest = &message[start..];
        if rest.starts_with("<translation type=\"vanished\"")
            || rest.starts_with("<translation type=\"obsolete\"")
            || rest.starts_with("<translation type=\"unfinished\"")
        {
            continue;
        }
        let Some(open_end) = rest.find('>') else {
            continue;
        };
        if rest[..open_end].ends_with('/') {
            continue;
        }
        let Some(close) = rest.find("</translation>") else {
            continue;
        };
        let translation = &rest[open_end + 1..close];
        if translation.is_empty() {
            continue;
        }
        table.insert(unescape(source), unescape(translation));
    }
    table
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn i18n_catalogue_matches_qt_ts() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let ts = root.join("../legacy/qt/paintmaskanimator/translations/paintmaskanimator_en.ts");
        let Ok(text) = std::fs::read_to_string(&ts) else {
            // Qt 版を外したあとは、en.json がそのまま正本になる。
            return;
        };
        let table = parse_ts(&text);
        let json = serde_json::to_string_pretty(&table).unwrap() + "\n";
        if std::env::var_os("PMA_UPDATE_I18N").is_some() {
            std::fs::write(root.join("i18n/en.json"), &json).unwrap();
            return;
        }
        assert!(table.len() > 1000, "訳の数が少なすぎる：{}", table.len());
        assert_eq!(
            EN_JSON, json,
            "i18n/en.json が .ts と違う。PMA_UPDATE_I18N=1 cargo test i18n で作り直す"
        );
    }

    #[test]
    fn i18n_translates_menu_words() {
        assert_eq!(tr("en", "元に戻す"), "Undo");
        assert_eq!(tr("ja", "元に戻す"), "元に戻す");
        assert_eq!(tr("en", "訳の無い言葉"), "訳の無い言葉");
    }

    #[test]
    fn i18n_extra_does_not_repeat_qt_words() {
        let qt: BTreeMap<String, String> = serde_json::from_str(EN_JSON).unwrap();
        let extra: BTreeMap<String, String> = serde_json::from_str(EN_EXTRA_JSON).unwrap();
        assert!(!extra.is_empty());
        // 差し込み（{name}）の名前の並び。
        let names = |s: &str| {
            let mut v: Vec<String> = s
                .split('{')
                .skip(1)
                .filter_map(|p| p.split_once('}').map(|(n, _)| n.to_string()))
                .collect();
            v.sort();
            v
        };
        for (key, value) in &extra {
            assert!(!qt.contains_key(key), "en.json にもある：{key}");
            assert!(!value.is_empty(), "訳が空：{key}");
            assert_eq!(names(key), names(value), "差し込みが合わない：{key}");
        }
    }

    #[test]
    fn i18n_fills_values_after_translating() {
        // 言語の切り替え（set_language）は全体に効くので、テストでは tr で言語を決める。
        let text = "この機能はまだ移していません：{name}";
        assert_eq!(fill(tr("en", text), &[("name", &"x")]), "Not ported yet: x");
        assert_eq!(
            fill(tr("ja", text), &[("name", &3)]),
            "この機能はまだ移していません：3"
        );
        assert_eq!(tr("en", "はい"), "Yes");
    }

    #[test]
    fn i18n_resolves_system_language() {
        let langs = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(resolve("system", &langs(&["fr-FR", "en-US"])), "en");
        assert_eq!(resolve("system", &langs(&["ja-JP"])), "ja");
        assert_eq!(resolve("system", &langs(&["de"])), "ja");
        assert_eq!(resolve("en", &langs(&["ja"])), "en");
    }

    #[test]
    fn i18n_parses_entities() {
        let ts = "<message><source>a&amp;b&#x3000;</source><translation>x&lt;y</translation></message>\
                  <message><source>z</source><translation type=\"unfinished\"></translation></message>";
        let table = parse_ts(ts);
        assert_eq!(table.get("a&b\u{3000}").map(String::as_str), Some("x<y"));
        assert!(!table.contains_key("z"));
    }

    #[test]
    fn i18n_translates_built_messages_by_shape() {
        let table: BTreeMap<String, String> = [
            ("不正な PNG: {message}", "Invalid PNG: {message}"),
            ("IHDR がありません", "IHDR is missing"),
            ("{name} を読めません", "Cannot read {name}"),
            (
                "{width}×{height} は大きすぎます",
                "{width}×{height} is too large",
            ),
            ("{a}{b}", "never"),
            (
                "{name} を読めません。\n{error}",
                "Cannot read {name}.\n{error}",
            ),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let mut patterns: Vec<Pattern> = table
            .iter()
            .filter_map(|(k, v)| Pattern::parse(k, v))
            .collect();
        patterns.sort_by_key(|p| {
            std::cmp::Reverse(p.literals.iter().map(|l| l.chars().count()).sum::<usize>())
        });
        let t = |text: &str| translate_message(&table, &patterns, text, 0);
        // 差し込まれた部分も訳す。
        assert_eq!(
            t("不正な PNG: IHDR がありません"),
            "Invalid PNG: IHDR is missing"
        );
        // 表に無い部分（パス・数）はそのまま。
        assert_eq!(t("a.png を読めません"), "Cannot read a.png");
        assert_eq!(t("9000×9000 は大きすぎます"), "9000×9000 is too large");
        // 行ごとに訳す。
        assert_eq!(t("a.png\nIHDR がありません"), "a.png\nIHDR is missing");
        // 改行を含む鍵は全体で当て、差し込みの中の行も訳す。
        assert_eq!(
            t("a.png を読めません。\nIHDR がありません"),
            "Cannot read a.png.\nIHDR is missing"
        );
        // 合わなければそのまま。隣り合う差し込みの鍵は使わない。
        assert_eq!(t("No such file"), "No such file");
        assert!(Pattern::parse("{a}{b}", "x").is_none());
        assert!(Pattern::parse("{x}", "x").is_none());
        // `{` が差し込みでなければ文字として扱う。
        let p = Pattern::parse("{ 開き {n} 件", "{ open {n}").unwrap();
        assert_eq!(p.capture("{ 開き 3 件"), Some(vec![("n", "3")]));
    }

    /// コアが返す本物のエラーが、英語の表で日本語を残さず訳せる。
    #[test]
    fn i18n_translates_real_core_errors() {
        let japanese = |s: &str| {
            s.chars()
                .any(|c| matches!(c, '\u{3040}'..='\u{30ff}' | '\u{4e00}'..='\u{9fff}'))
        };
        let english = |text: &str| translate_message(super::english(), patterns(), text, 0);
        let broken: &[&[u8]] = &[b"PK\x03\x04garbage-not-a-zip", b"", b"not a zip at all"];
        for bytes in broken {
            let Err(error) = pma_core::project::archive::open_project(bytes) else {
                panic!("壊れた .pman が開けてしまった");
            };
            let ja = error.message();
            let en = english(&ja);
            assert!(japanese(&ja), "{ja}");
            assert!(!japanese(&en), "{ja} → {en}");
        }
        let png = b"\x89PNG\r\n\x1a\nXXXXXXXXXXXXXXXXXXXX";
        let tga = [0u8; 10];
        let errors = [
            pma_core::project::png::decode_png(png, 1 << 30)
                .err()
                .map(|e| e.to_string()),
            pma_core::import::image::decode_image(png)
                .err()
                .map(|e| e.to_string()),
            pma_core::import::tga::decode_tga(&tga)
                .err()
                .map(|e| e.to_string()),
        ];
        for ja in errors.into_iter().flatten() {
            let en = english(&ja);
            assert!(!japanese(&en), "{ja} → {en}");
        }
    }
}
