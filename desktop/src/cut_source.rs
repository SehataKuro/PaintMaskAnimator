//! 読み込んだカットフォルダーの名前の付け方とリテイク（#120）。
//!
//! カットフォルダーを読み込んだとき、その名前の付け方（pma-core の
//! `export::cut_folder_rules`）と、読み込んだときの絵・タイミングの指紋を、作品の付帯情報
//! （project.json の `cut_folder_source`）に残す。保存して開き直しても使える。
//!
//! 書き出しでは、
//! - 窓のプリセットに「読み込んだフォルダーの規則」を出し、初めから選んでおく。
//!   書き出し先の初期値は読み込んだフォルダーの隣、リテイク記号の初期値は次の番号。
//! - リテイク記号はフォルダー名にはいつも付ける。セルのファイル名には読み込んだときから
//!   変わったセルだけ、タイムシートの名前にはタイミングが変わったときだけ付ける。

use std::collections::HashMap;
use std::path::Path;

use pma_core::document::model::Document;
use pma_core::export::cut_folder::{CelSource, CutFolderLayout};
use pma_core::export::cut_folder_rules::{cel_fingerprints, timing_fingerprint, InferredRules};
use pma_core::project::json::{self, Json};
use serde_json::{json, Value};

/// 付帯情報の鍵。
pub const KEY: &str = "cut_folder_source";

/// 読み込んだカットフォルダー。
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    /// 読み込んだフォルダーのパス。
    pub path: String,
    /// 推定した名前の付け方。
    pub layout: CutFolderLayout,
    /// カット名の初期値。
    pub cut: String,
    /// リテイク記号の初期値。
    pub retake: String,
    /// 読み込んだときの絵の指紋（セル名, セル番号）→ 指紋。
    pub cels: HashMap<(String, i64), u64>,
    /// 読み込んだときのタイミングの指紋。
    pub timing: u64,
}

impl Source {
    /// 読み込んだ直後の文書から作る。
    pub fn new(path: &str, rules: &InferredRules, document: &Document) -> Result<Self, String> {
        let cels = cel_fingerprints(document)
            .map_err(crate::i18n::err)?
            .into_iter()
            .map(|(cell, number, fp)| ((cell, number), fp))
            .collect();
        Ok(Self {
            path: path.to_string(),
            layout: rules.layout.clone(),
            cut: rules.cut.clone(),
            retake: rules.retake.clone(),
            cels,
            timing: timing_fingerprint(document).map_err(crate::i18n::err)?,
        })
    }

    /// 付帯情報の形。
    pub fn to_json(&self) -> Json {
        let mut cels: Vec<_> = self.cels.iter().collect();
        cels.sort();
        let value = json!({
            "path": self.path,
            "layout": self.layout.to_json().to_value(),
            "cut": self.cut,
            "retake": self.retake,
            "cels": cels
                .into_iter()
                .map(|((cell, number), fp)| json!([cell, number, format!("{fp:016x}")]))
                .collect::<Vec<_>>(),
            "timing": format!("{:016x}", self.timing),
        });
        json::parse(&value.to_string())
            .map(|p| p.value)
            .unwrap_or(Json::Null)
    }

    /// 付帯情報から。形が違えば None。
    pub fn from_json(data: &Json) -> Option<Self> {
        let value = data.to_value();
        let hex = |v: &Value| v.as_str().and_then(|s| u64::from_str_radix(s, 16).ok());
        let layout = CutFolderLayout::from_json(data.get("layout")?).ok()?;
        let cels = value
            .get("cels")?
            .as_array()?
            .iter()
            .filter_map(|item| {
                let item = item.as_array()?;
                Some((
                    (item.first()?.as_str()?.to_string(), item.get(1)?.as_i64()?),
                    hex(item.get(2)?)?,
                ))
            })
            .collect();
        Some(Self {
            path: value.get("path")?.as_str()?.to_string(),
            layout,
            cut: value.get("cut")?.as_str().unwrap_or_default().to_string(),
            retake: value
                .get("retake")?
                .as_str()
                .unwrap_or_default()
                .to_string(),
            cels,
            timing: hex(value.get("timing")?)?,
        })
    }

    /// 書き出し先の初期値（読み込んだフォルダーの隣）。
    pub fn destination(&self) -> Option<String> {
        Path::new(&self.path)
            .parent()
            .map(|p| p.display().to_string())
    }

    /// 書き出す絵のうち、読み込んだときから変わったもの（無かったものを含む）に印を付け、
    /// タイミングが変わったかを返す。
    pub fn mark(&self, document: &Document, cels: &mut [CelSource]) -> Result<bool, String> {
        let now: HashMap<(String, i64), u64> = cel_fingerprints(document)
            .map_err(crate::i18n::err)?
            .into_iter()
            .map(|(cell, number, fp)| ((cell, number), fp))
            .collect();
        for cel in cels.iter_mut() {
            let key = (cel.cell.clone(), cel.number);
            cel.retake = self.cels.get(&key) != now.get(&key);
        }
        Ok(timing_fingerprint(document).map_err(crate::i18n::err)? != self.timing)
    }
}

/// 作品の付帯情報から読み込んだカットフォルダーを読む。
pub fn load(metadata: &Json) -> Option<Source> {
    Source::from_json(metadata.get(KEY)?)
}

/// 書き出す絵にリテイクの印を付け、タイムシートにも付けるかを返す。読み込んだカット
/// フォルダーの情報が無い作品では、全部の絵とタイムシートに付ける（比べる元が無いため）。
pub fn mark_retakes(
    metadata: &Json,
    document: &Document,
    cels: &mut [CelSource],
) -> Result<bool, String> {
    match load(metadata) {
        Some(source) => source.mark(document, cels),
        None => {
            for cel in cels.iter_mut() {
                cel.retake = true;
            }
            Ok(true)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pma_core::export::cut_folder::{scan_cut_folder, ListedEntry};
    use pma_core::export::cut_folder_rules::infer_rules;

    #[test]
    fn source_round_trips_through_the_project_metadata() {
        let entries = vec![
            ListedEntry {
                name: "A".into(),
                is_file: false,
                is_dir: true,
                children: vec![ListedEntry {
                    name: "A0001.png".into(),
                    is_file: true,
                    is_dir: false,
                    children: Vec::new(),
                }],
            },
            ListedEntry {
                name: "t_c003_r1.xdts".into(),
                is_file: true,
                is_dir: false,
                children: Vec::new(),
            },
        ];
        let contents = scan_cut_folder(&entries);
        let rules = infer_rules("t_c003_r1", &entries, &contents);
        let source = Source {
            path: "/work/t_c003_r1".into(),
            layout: rules.layout.clone(),
            cut: rules.cut.clone(),
            retake: rules.retake.clone(),
            cels: [(("A".to_string(), 1), u64::MAX)].into_iter().collect(),
            timing: 42,
        };
        let mut metadata = Json::Object(vec![]);
        metadata.set(KEY, source.to_json());
        assert_eq!(load(&metadata), Some(source.clone()));
        assert_eq!(source.retake, "r2");
        assert_eq!(source.destination().as_deref(), Some("/work"));
    }
}
