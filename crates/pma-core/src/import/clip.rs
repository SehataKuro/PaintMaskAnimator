//! CLIP STUDIO（.clip）のアニメーションの読み込み（Qt 版 `clip_animation.py` の
//! `read_clip_animation`・`cell_sequence_numbers`・`_layer_runs` と、`build_pma_frames` の検査）。
//!
//! ファイルの形式（コンテナ・SQLite・曲線・ラスターの展開）は clipfile が読む
//! （`native/clip-import`）。ここはその値（[`ClipMetadata`] と [`RasterSource`]）から、
//! アニメーションフォルダーごとのセルの絵とキーを作る。合成は [`super::clip_render`]。
//! 言葉は Qt と同じ。

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;

use super::clip_render::{apply_layer_color, CelRenderer};
use crate::export::py;
use crate::image::RgbaImage;
use crate::import::image::{to_document_image, MAX_IMAGE_DIMENSION};
use crate::project::archive::{
    MAX_PROJECT_DECODED_PIXELS, MAX_PROJECT_FRAMES, MAX_PROJECT_LAYERS, MAX_PROJECT_LAYER_CELLS,
};

/// 読めなかった理由（利用者に見せる文言）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipError(pub String);

impl fmt::Display for ClipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ClipError {}

impl From<String> for ClipError {
    fn from(value: String) -> Self {
        Self(value)
    }
}

fn fail<T>(text: &str) -> Result<T, ClipError> {
    Err(ClipError(text.to_string()))
}

/// Layer 表の1行。`values` は列名と値（Python の辞書と同じ名前、無い列は入れない）。
#[derive(Clone, Debug, PartialEq)]
pub struct ClipLayerRow {
    pub id: i64,
    pub name: String,
    /// 子のレイヤー（CLIP の兄弟のつながりの順、下から上）。
    pub children: Vec<i64>,
    pub values: Vec<(&'static str, i64)>,
}

impl ClipLayerRow {
    /// 列の値。列が無ければ None。
    pub fn get(&self, name: &str) -> Option<i64> {
        self.values
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| *value)
    }

    /// 列の値（無い列は 0、Python の `_row_number` の既定と同じ）。
    pub fn number(&self, name: &str) -> i64 {
        self.number_or(name, 0)
    }

    /// 列の値（無い列は `default`）。
    pub fn number_or(&self, name: &str, default: i64) -> i64 {
        self.get(name).unwrap_or(default)
    }
}

/// セル名の曲線のキー（60Hz の時刻とセル名）。
pub type CelCurve = Vec<(f64, String)>;

/// セル名の曲線を持つ区間（CLIP のミキサーのクリップ）の置き場所。時刻はキーと同じ 60Hz。
/// 区間の中の時刻 `motion_start..motion_end` を、タイムラインの `time_start..time_end` に置く。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CelClip {
    pub time_start: f64,
    pub time_end: f64,
    pub motion_start: f64,
    pub motion_end: f64,
}

/// 段（トラック）の区間をタイムラインの時刻に並べ、1本の曲線にする。区間の頭には
/// その時刻に出ているセル（前にキーが無ければ最初のキーのセル）を置き、区間の外は空セル。
/// 区間が重なれば後ろの区間が勝つ。
pub fn place_cel_clips(clips: &[(CelClip, CelCurve)]) -> CelCurve {
    let mut clips: Vec<&(CelClip, CelCurve)> = clips
        .iter()
        .filter(|(clip, _)| clip.time_start < clip.time_end)
        .collect();
    clips.sort_by(|a, b| a.0.time_start.total_cmp(&b.0.time_start));
    let mut placed: CelCurve = Vec::new();
    for (index, (clip, keys)) in clips.iter().enumerate() {
        let end = clips.get(index + 1).map_or(clip.time_end, |(next, _)| {
            clip.time_end.min(next.time_start)
        });
        let speed = (clip.motion_end - clip.motion_start) / (clip.time_end - clip.time_start);
        let to_time = |motion: f64| {
            if speed > 0.0 {
                clip.time_start + (motion - clip.motion_start) / speed
            } else {
                clip.time_start
            }
        };
        let first = keys
            .iter()
            .rev()
            .find(|(time, _)| *time <= clip.motion_start + 1e-6)
            .or(keys.first())
            .map_or(String::new(), |(_, tag)| tag.clone());
        placed.retain(|(time, _)| *time < clip.time_start);
        placed.push((clip.time_start, first));
        for (time, tag) in keys {
            let at = to_time(*time);
            if *time > clip.motion_start + 1e-6 && at < end {
                placed.push((at, tag.clone()));
            }
        }
        placed.push((end, String::new()));
    }
    placed
}

/// アニメーションの値（clipfile が読んだもの）。
#[derive(Clone, Debug, PartialEq)]
pub struct ClipMetadata {
    pub width: f64,
    pub height: f64,
    pub fps: f64,
    pub start_frame: f64,
    pub end_frame: f64,
    pub timeline_name: String,
    /// Layer 表の行（MainId の順）。
    pub layers: Vec<ClipLayerRow>,
    /// セルを並べるトラック（レイヤーの MainId とセル名の曲線）。
    pub tracks: Vec<(i64, Vec<CelCurve>)>,
    /// ほかのタイムライン（兼用カット。CLIP のタイムラインの並びで、このタイムラインは除く）。
    pub other_timelines: Vec<ClipTimelineMetadata>,
    /// このタイムラインの、CLIP のタイムラインの並びでの位置。
    pub timeline_position: usize,
}

/// ほかのタイムラインの値（[`ClipMetadata`] のタイムラインの分だけ）。
#[derive(Clone, Debug, PartialEq)]
pub struct ClipTimelineMetadata {
    pub name: String,
    pub fps: f64,
    pub start_frame: f64,
    pub end_frame: f64,
    pub tracks: Vec<(i64, Vec<CelCurve>)>,
}

/// 展開したラスター。`channels` は 4（RGBA）・1（グレー）・2（グレー＋アルファ）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipRaster {
    pub width: u32,
    pub height: u32,
    pub channels: u8,
    pub alpha_only: bool,
    pub default_white: bool,
    pub pixels: Vec<u8>,
}

/// ミップマップの番号からラスターを展開するもの（`reader.raster`）。
pub trait RasterSource {
    fn raster(&mut self, mipmap: i64) -> Result<ClipRaster, ClipError>;

    /// Layer 表の `MainId` が `layer` のセルを丸ごと描いたもの（ストレートの RGBA、
    /// `width`×`height` のキャンバス）。描けなければ `None` で、そのときは保存された
    /// 表示画像から合成する。
    fn cel(&mut self, _layer: i64, _width: usize, _height: usize) -> Option<Vec<u8>> {
        None
    }
}

/// セルのキー（コマとセル名、空のセル名は空セル）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CelKey {
    pub frame: i64,
    pub tag: String,
}

/// アニメーションフォルダー1つ（PMA の1列）。
#[derive(Clone, Debug)]
pub struct AnimationLayer {
    pub name: String,
    pub keys: Vec<CelKey>,
    /// セル名と絵（フォルダーの上から下の順、Python の辞書の順）。
    pub cels: Vec<(String, RgbaImage)>,
}

/// 読み込んだアニメーション（`ClipAnimationDocument`）。
#[derive(Clone, Debug)]
pub struct ClipAnimation {
    pub source_name: String,
    pub timeline_name: String,
    pub width: usize,
    pub height: usize,
    pub fps: f64,
    pub start_frame: i64,
    pub end_frame: i64,
    pub layers: Vec<AnimationLayer>,
    /// ほかのタイムライン（兼用カット）。列は `layers` と同じ並び、絵も共有する。
    pub timelines: Vec<ClipTimeline>,
    /// このタイムラインを、タイムラインの一覧のどこに置くか（`timelines` の並びへ差し込む）。
    pub timeline_position: usize,
    /// 読み込めたが知らせたいこと。
    pub notes: Vec<String>,
}

/// ほかのタイムラインのタイミング。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipTimeline {
    pub name: String,
    pub start_frame: i64,
    pub end_frame: i64,
    /// 列（[`ClipAnimation::layers`] の並び）ごとのキー。
    pub keys: Vec<Vec<CelKey>>,
}

impl ClipAnimation {
    /// `index` 番目のほかのタイムラインの列。絵は `layers` と共有する。
    pub fn timeline_layers(&self, index: usize) -> Vec<AnimationLayer> {
        self.layers
            .iter()
            .zip(&self.timelines[index].keys)
            .map(|(layer, keys)| AnimationLayer {
                name: layer.name.clone(),
                keys: keys.clone(),
                cels: layer.cels.clone(),
            })
            .collect()
    }

    /// どのタイムラインにも置かれていないセルの数。
    pub fn unused_cels(&self) -> usize {
        self.layers
            .iter()
            .enumerate()
            .map(|(li, layer)| {
                let used = |tag: &str| {
                    let placed = |keys: &[CelKey], start: i64, end: i64| {
                        layer_runs(keys, start, end)
                            .iter()
                            .any(|(_, _, t)| t == tag)
                    };
                    placed(&layer.keys, self.start_frame, self.end_frame)
                        || self.timelines.iter().any(|t| {
                            t.keys
                                .get(li)
                                .is_some_and(|keys| placed(keys, t.start_frame, t.end_frame))
                        })
                };
                layer.cels.iter().filter(|(tag, _)| !used(tag)).count()
            })
            .sum()
    }

    /// フォルダーの数。
    pub fn folder_count(&self) -> usize {
        self.layers.len()
    }

    /// フレームの数。
    pub fn frame_count(&self) -> usize {
        (self.end_frame - self.start_frame + 1).max(0) as usize
    }
}

/// 進み具合の知らせ（終わった数, 全体, 文言）。false を返すと中止する。
pub type Progress<'a> = dyn FnMut(usize, usize, String) -> bool + 'a;

/// Python の `round()`（偶数への丸め）を整数にする。
fn py_round(value: f64) -> i64 {
    value.round_ties_even() as i64
}

/// `_numeric_cell_name`：1〜上限の数字だけのセル名ならその番号。
pub fn numeric_cell_name(name: &str) -> Option<i64> {
    let stripped = py::strip(name);
    if !py::all_decimal(stripped) {
        return None;
    }
    let value = py::decimal_to_i64(stripped)?;
    (1..=MAX_PROJECT_FRAMES as i64)
        .contains(&value)
        .then_some(value)
}

/// `cell_sequence_numbers`：フォルダーの全セルの PMA の絵番号（`cels` と同じ順）。
pub fn cell_sequence_numbers<'t>(
    tags: impl IntoIterator<Item = &'t str>,
) -> Result<Vec<i64>, ClipError> {
    let tags: Vec<&str> = tags.into_iter().collect();
    let mut result = vec![0i64; tags.len()];
    let mut used = HashSet::new();
    let mut deferred = Vec::new();
    for (index, tag) in tags.iter().enumerate() {
        match numeric_cell_name(tag) {
            Some(number) if !used.contains(&number) => {
                result[index] = number;
                used.insert(number);
            }
            _ => deferred.push(index),
        }
    }
    let mut next = 1;
    for index in deferred {
        while used.contains(&next) {
            next += 1;
        }
        if next > MAX_PROJECT_FRAMES as i64 {
            return fail("アニメーションセルの絵番号がPMAの上限外です。");
        }
        result[index] = next;
        used.insert(next);
    }
    Ok(result)
}

/// `_layer_runs`：キーを (始まり, 長さ, セル名) の並びにする（範囲の外のキーは前へ寄せる）。
pub fn layer_runs(
    keys: &[CelKey],
    start_frame: i64,
    end_frame: i64,
) -> Vec<(usize, usize, String)> {
    let duration = (end_frame - start_frame + 1) as usize;
    let mut active = String::new();
    let mut events: std::collections::BTreeMap<usize, String> = Default::default();
    for key in keys {
        if key.frame <= start_frame {
            active.clone_from(&key.tag);
        } else if key.frame <= end_frame {
            events.insert((key.frame - start_frame) as usize, key.tag.clone());
        }
    }
    events.insert(0, active);
    let mut runs = Vec::new();
    let mut current_start = 0;
    let mut current_tag = events[&0].clone();
    for (&position, tag) in events.range(1..) {
        if *tag == current_tag {
            continue;
        }
        runs.push((current_start, position - current_start, current_tag));
        current_start = position;
        current_tag = tag.clone();
    }
    runs.push((current_start, duration - current_start, current_tag));
    runs
}

/// `build_pma_frames` の上限の検査（絵を並べる前）。
pub fn check_frames(
    width: usize,
    height: usize,
    start_frame: i64,
    end_frame: i64,
    layers: &[AnimationLayer],
) -> Result<(), ClipError> {
    let duration = end_frame - start_frame + 1;
    if !(1..=MAX_PROJECT_FRAMES as i64).contains(&duration) {
        return fail("タイムラインのフレーム数がPMAの上限外です。");
    }
    if !(1..=MAX_PROJECT_LAYERS).contains(&layers.len()) {
        return fail("アニメーションフォルダー数がPMAの上限外です。");
    }
    if duration as usize * layers.len() > MAX_PROJECT_LAYER_CELLS {
        return fail("タイムラインのレイヤーセル数がPMAの上限を超えています。");
    }
    let images = 1 + layers.iter().map(|l| l.cels.len()).sum::<usize>();
    if (width * height) as u64 * images as u64 > MAX_PROJECT_DECODED_PIXELS {
        return fail("タイムライン展開後の画像サイズがPMAの上限を超えています。");
    }
    for layer in layers {
        for (_, _, tag) in layer_runs(&layer.keys, start_frame, end_frame) {
            if !tag.is_empty() && !layer.cels.iter().any(|(t, _)| *t == tag) {
                return Err(ClipError(format!(
                    "アニメーションフォルダー「{}」のセル「{tag}」を画像化できません。",
                    layer.name
                )));
            }
        }
    }
    cell_numbers_of(layers).map(|_| ())
}

/// 列ごとの `cell_sequence_numbers`。
pub fn cell_numbers_of(layers: &[AnimationLayer]) -> Result<Vec<Vec<i64>>, ClipError> {
    layers
        .iter()
        .map(|layer| cell_sequence_numbers(layer.cels.iter().map(|(t, _)| t.as_str())))
        .collect()
}

fn visible(layer: &ClipLayerRow) -> bool {
    layer.number_or("LayerVisibility", 1) & 1 != 0
}

const CYCLE: &str = "セル内のレイヤー構造が循環しています。";

/// `read_clip_animation` の、ファイルを開いたあとの部分。`source_name` はファイル名。
/// 中止したら Ok(None)。
pub fn read_animation(
    source_name: &str,
    metadata: &ClipMetadata,
    source: &mut dyn RasterSource,
    progress: &mut Progress<'_>,
) -> Result<Option<ClipAnimation>, ClipError> {
    let (width, height) = (py_round(metadata.width), py_round(metadata.height));
    if !(1..=MAX_IMAGE_DIMENSION as i64).contains(&width)
        || !(1..=MAX_IMAGE_DIMENSION as i64).contains(&height)
    {
        return fail(".clipのキャンバスサイズがPMAの上限外です。");
    }
    let (width, height) = (width as usize, height as usize);
    let fps = metadata.fps;
    let start_frame = py_round(metadata.start_frame).max(0);
    let end_frame = py_round(metadata.end_frame).max(0);
    let layers_by_id: HashMap<i64, ClipLayerRow> = metadata
        .layers
        .iter()
        .map(|row| (row.id, row.clone()))
        .collect();
    let lookup = |id: i64| {
        layers_by_id
            .get(&id)
            .ok_or_else(|| ClipError(id.to_string()))
    };
    let mut parents: HashMap<i64, i64> = HashMap::new();
    for row in &metadata.layers {
        for &child in &row.children {
            parents.insert(child, row.id);
        }
    }

    let folder_visible = |mut id: i64| -> Result<bool, ClipError> {
        let mut seen = HashSet::new();
        while let Some(layer) = layers_by_id.get(&id) {
            if !seen.insert(id) {
                return fail(CYCLE);
            }
            if !visible(layer) {
                return Ok(false);
            }
            match parents.get(&id) {
                Some(&parent) => id = parent,
                None => break,
            }
        }
        Ok(true)
    };

    // PMA も下から上へ並べる。木の重なりの順（トラック・レイヤーの ID とは別）を保つ。
    let mut stack_order: HashMap<i64, usize> = HashMap::new();
    let mut pending: Vec<i64> = metadata
        .layers
        .iter()
        .map(|row| row.id)
        .filter(|id| !parents.contains_key(id))
        .collect();
    pending.reverse();
    while let Some(id) = pending.pop() {
        if stack_order.contains_key(&id) {
            return fail(CYCLE);
        }
        let order = stack_order.len();
        stack_order.insert(id, order);
        pending.extend(lookup(id)?.children.iter().rev());
    }

    let mut tracks: Vec<(&ClipLayerRow, &Vec<CelCurve>)> = Vec::new();
    for (id, curves) in &metadata.tracks {
        let row = lookup(*id)?;
        let animation = row.get("AnimationFolder").is_none_or(|v| v != 0);
        if animation && folder_visible(*id)? {
            tracks.push((row, curves));
        }
    }
    let unordered = stack_order.len();
    tracks.sort_by_key(|(row, _)| stack_order.get(&row.id).copied().unwrap_or(unordered));
    if tracks.is_empty() {
        return fail("表示中のアニメーションフォルダーがありません。");
    }
    // 絵を展開する前に確保の上限を確かめる。
    let duration = end_frame - start_frame + 1;
    if !(1..=MAX_PROJECT_FRAMES as i64).contains(&duration) {
        return fail("タイムラインのフレーム数がPMAの上限外です。");
    }
    if !(1..=MAX_PROJECT_LAYERS).contains(&tracks.len()) {
        return fail("アニメーションフォルダー数がPMAの上限外です。");
    }
    if duration as usize * tracks.len() > MAX_PROJECT_LAYER_CELLS {
        return fail("タイムラインのレイヤーセル数がPMAの上限を超えています。");
    }
    let pixels = (width * height) as u64;
    if pixels > MAX_PROJECT_DECODED_PIXELS {
        return fail("タイムライン展開後の画像サイズがPMAの上限を超えています。");
    }
    let mut folder_children = Vec::with_capacity(tracks.len());
    for (folder, _) in &tracks {
        let mut children: Vec<(String, &ClipLayerRow)> = Vec::new();
        for id in folder.children.iter().rev() {
            let child = lookup(*id)?;
            if children.iter().any(|(name, _)| *name == child.name) {
                return Err(ClipError(format!(
                    "アニメーションフォルダー内でセル名「{}」が重複しています。",
                    child.name
                )));
            }
            children.push((child.name.clone(), child));
        }
        folder_children.push(children);
    }
    let total_cels: usize = folder_children.iter().map(Vec::len).sum();
    if total_cels > MAX_PROJECT_LAYER_CELLS
        || pixels * (total_cels as u64 + 1) > MAX_PROJECT_DECODED_PIXELS
    {
        return fail("タイムライン展開後の画像サイズがPMAの上限を超えています。");
    }

    let mut renderer = CelRenderer::new(source, &layers_by_id, width, height);
    let mut parsed: Vec<AnimationLayer> = Vec::new();
    let mut completed = 0;
    for ((folder, candidates), children) in tracks.iter().zip(&folder_children) {
        let has = |tag: &str| children.iter().any(|(name, _)| name == tag);
        let keys = curve_keys(candidates, fps, has);
        if let Some(missing) = missing_tag(&keys, start_frame, end_frame, has) {
            return Err(ClipError(format!(
                "アニメーションフォルダー「{}」にセル「{missing}」がありません。",
                folder.name
            )));
        }
        // 使わないセル・負のキーだけのセルも描き、PMA の連番として残す。
        let mut cels = Vec::with_capacity(children.len());
        for (tag, child) in children {
            let label = format!("セル画像を読み込み中：{} / {tag}", folder.name);
            if !progress(completed, total_cels, label.clone()) {
                return Ok(None);
            }
            let mut image = renderer.render(child)?;
            let mut ancestor = folder.id;
            while let Some(layer) = layers_by_id.get(&ancestor) {
                image = apply_layer_color(image, layer);
                match parents.get(&ancestor) {
                    Some(&parent) => ancestor = parent,
                    None => break,
                }
            }
            completed += 1;
            if !progress(completed, total_cels, label) {
                return Ok(None);
            }
            let image = to_document_image(&image).map_err(|e| ClipError(e.to_string()))?;
            cels.push((tag.clone(), image));
        }
        let name = if folder.name.is_empty() {
            format!("Animation {}", parsed.len() + 1)
        } else {
            folder.name.clone()
        };
        parsed.push(AnimationLayer { name, keys, cels });
    }
    if !progress(
        total_cels,
        total_cels,
        "タイムラインを構築しています…".into(),
    ) {
        return Ok(None);
    }
    check_frames(width, height, start_frame, end_frame, &parsed)?;
    let mut animation = ClipAnimation {
        source_name: source_name.to_string(),
        timeline_name: metadata.timeline_name.clone(),
        width,
        height,
        fps,
        start_frame,
        end_frame,
        layers: parsed,
        timelines: Vec::new(),
        timeline_position: 0,
        notes: Vec::new(),
    };
    // ほかのタイムラインは、同じフォルダーの列に置く（絵は共有する）。読めないものは外して知らせる。
    let folder_ids: Vec<i64> = tracks.iter().map(|(row, _)| row.id).collect();
    for (index, other) in metadata.other_timelines.iter().enumerate() {
        if index < metadata.timeline_position {
            animation.timeline_position += 1;
        }
        match other_timeline(&animation, &folder_ids, other) {
            Ok(timeline) => animation.timelines.push(timeline),
            Err(e) => {
                if index < metadata.timeline_position {
                    animation.timeline_position -= 1;
                }
                animation.notes.push(format!(
                    "タイムライン「{}」は読み込めなかったので外しました：{}",
                    other.name, e.0
                ));
            }
        }
    }
    Ok(Some(animation))
}

/// トラックの曲線から、セルがそろう一番長いものをコマのキーにする（無ければ最初の曲線）。
/// 負のキーは 0 コマへ持ち越さない（絵は下の連番として残る）。
fn curve_keys(candidates: &[CelCurve], fps: f64, has: impl Fn(&str) -> bool) -> Vec<CelKey> {
    let mut raw_keys: &[(f64, String)] = candidates.first().map_or(&[], |c| c.as_slice());
    let mut best: Option<usize> = None;
    for curve in candidates {
        if curve.iter().all(|(_, tag)| tag.is_empty() || has(tag))
            && best.is_none_or(|len| curve.len() > len)
        {
            best = Some(curve.len());
            raw_keys = curve;
        }
    }
    raw_keys
        .iter()
        .map(|(time, tag)| CelKey {
            frame: py_round(time * fps / 60.0),
            tag: tag.clone(),
        })
        .filter(|key| key.frame >= 0)
        .collect()
}

/// 範囲のキーのうち、フォルダーに無いセル名（名前の順で最初のもの）。
fn missing_tag(
    keys: &[CelKey],
    start_frame: i64,
    end_frame: i64,
    has: impl Fn(&str) -> bool,
) -> Option<String> {
    let missing: BTreeSet<&str> = keys
        .iter()
        .filter(|key| {
            !key.tag.is_empty() && (start_frame..=end_frame).contains(&key.frame) && !has(&key.tag)
        })
        .map(|key| key.tag.as_str())
        .collect();
    missing.first().map(|tag| tag.to_string())
}

/// ほかのタイムラインのキーを、読んだ列（`folder_ids` はその Layer の MainId）に合わせる。
/// トラックの無い列は空セル。
fn other_timeline(
    animation: &ClipAnimation,
    folder_ids: &[i64],
    other: &ClipTimelineMetadata,
) -> Result<ClipTimeline, ClipError> {
    let start_frame = py_round(other.start_frame).max(0);
    let end_frame = py_round(other.end_frame).max(0);
    let mut keys = Vec::with_capacity(animation.layers.len());
    for (layer, id) in animation.layers.iter().zip(folder_ids) {
        let has = |tag: &str| layer.cels.iter().any(|(name, _)| name == tag);
        let layer_keys = other
            .tracks
            .iter()
            .find(|(track, _)| track == id)
            .map_or_else(Vec::new, |(_, curves)| curve_keys(curves, other.fps, has));
        if let Some(missing) = missing_tag(&layer_keys, start_frame, end_frame, has) {
            return Err(ClipError(format!(
                "アニメーションフォルダー「{}」にセル「{missing}」がありません。",
                layer.name
            )));
        }
        keys.push(layer_keys);
    }
    let timeline = ClipTimeline {
        name: other.name.clone(),
        start_frame,
        end_frame,
        keys,
    };
    let layers: Vec<AnimationLayer> = animation
        .layers
        .iter()
        .zip(&timeline.keys)
        .map(|(layer, keys)| AnimationLayer {
            name: layer.name.clone(),
            keys: keys.clone(),
            cels: layer.cels.clone(),
        })
        .collect();
    check_frames(
        animation.width,
        animation.height,
        start_frame,
        end_frame,
        &layers,
    )?;
    Ok(timeline)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(frame: i64, tag: &str) -> CelKey {
        CelKey {
            frame,
            tag: tag.into(),
        }
    }

    #[test]
    fn sequence_numbers_keep_numeric_names_and_fill_the_rest() {
        let numbers = cell_sequence_numbers(["3", "A", "1", "3", " 2 ", "０４", "0"]).unwrap();
        assert_eq!(numbers, vec![3, 5, 1, 6, 2, 4, 7]);
    }

    #[test]
    fn runs_merge_same_tags_and_carry_keys_before_the_start() {
        let keys = [
            key(0, "1"),
            key(2, "1"),
            key(3, ""),
            key(5, "2"),
            key(9, "3"),
        ];
        assert_eq!(
            layer_runs(&keys, 1, 6),
            vec![
                (0, 2, "1".into()),
                (2, 2, String::new()),
                (4, 2, "2".into())
            ]
        );
        assert_eq!(layer_runs(&[], 0, 2), vec![(0, 3, String::new())]);
    }

    fn clip(time: (f64, f64), motion: (f64, f64)) -> CelClip {
        CelClip {
            time_start: time.0,
            time_end: time.1,
            motion_start: motion.0,
            motion_end: motion.1,
        }
    }

    fn curve(keys: &[(f64, &str)]) -> CelCurve {
        keys.iter().map(|(t, tag)| (*t, tag.to_string())).collect()
    }

    #[test]
    fn clips_are_placed_at_their_timeline_time() {
        // 2つ目の区間は区間の中の 40 から始まり、タイムラインの 250 に置かれる。
        // 1つ目の区間の頭のセルは、前のキー（-5 の「0」）が出ている。
        let placed = place_cel_clips(&[
            (
                clip((250.0, 400.0), (40.0, 190.0)),
                curve(&[(40.0, "2"), (62.5, "3")]),
            ),
            (
                clip((100.0, 120.0), (0.0, 20.0)),
                curve(&[(-5.0, "0"), (5.0, "1"), (40.0, "9")]),
            ),
        ]);
        assert_eq!(
            placed,
            curve(&[
                (100.0, "0"),
                (105.0, "1"),
                (120.0, ""),
                (250.0, "2"),
                (272.5, "3"),
                (400.0, ""),
            ])
        );
        // 前にキーが無ければ最初のキーのセル。重なれば後ろの区間が勝つ。
        let placed = place_cel_clips(&[
            (clip((0.0, 20.0), (0.0, 20.0)), curve(&[(5.0, "a")])),
            (clip((10.0, 30.0), (0.0, 20.0)), curve(&[(0.0, "b")])),
        ]);
        assert_eq!(
            placed,
            curve(&[(0.0, "a"), (5.0, "a"), (10.0, "b"), (30.0, "")])
        );
    }

    /// セルは `cel` で描く（どのセルも同じ1色）。
    struct Cels;

    impl RasterSource for Cels {
        fn raster(&mut self, _mipmap: i64) -> Result<ClipRaster, ClipError> {
            fail("no rasters")
        }

        fn cel(&mut self, _layer: i64, width: usize, height: usize) -> Option<Vec<u8>> {
            Some([0, 0, 0, 255].repeat(width * height))
        }
    }

    fn row(id: i64, name: &str, children: Vec<i64>) -> ClipLayerRow {
        ClipLayerRow {
            id,
            name: name.into(),
            children,
            values: Vec::new(),
        }
    }

    fn timeline(name: &str, end: f64, keys: &[(f64, &str)]) -> ClipTimelineMetadata {
        ClipTimelineMetadata {
            name: name.into(),
            fps: 24.0,
            start_frame: 0.0,
            end_frame: end,
            tracks: vec![(1, vec![curve(keys)])],
        }
    }

    #[test]
    fn other_timelines_share_the_folders_and_unreadable_ones_are_left_out() {
        // CLIP の並びは「T1」「T2」（開いていた）「bad」（フォルダーに無いセル）。
        let metadata = ClipMetadata {
            width: 2.0,
            height: 2.0,
            fps: 24.0,
            start_frame: 0.0,
            end_frame: 3.0,
            timeline_name: "T2".into(),
            layers: vec![
                row(1, "A", vec![3, 2]),
                row(2, "1", Vec::new()),
                row(3, "2", Vec::new()),
            ],
            tracks: vec![(1, vec![curve(&[(0.0, "1")])])],
            other_timelines: vec![
                timeline("T1", 1.0, &[(0.0, ""), (2.5, "2")]),
                timeline("bad", 1.0, &[(0.0, "9")]),
            ],
            timeline_position: 1,
        };
        let animation = read_animation("cut.clip", &metadata, &mut Cels, &mut |_, _, _| true)
            .unwrap()
            .unwrap();
        assert_eq!(animation.timeline_position, 1);
        assert_eq!(
            animation.timelines,
            vec![ClipTimeline {
                name: "T1".into(),
                start_frame: 0,
                end_frame: 1,
                keys: vec![vec![key(0, ""), key(1, "2")]],
            }]
        );
        assert_eq!(animation.notes.len(), 1);
        assert!(animation.notes[0].contains("「bad」"));
        // 「1」は T2、「2」は T1 に置かれているので、どこにも使われないセルは無い。
        assert_eq!(animation.unused_cels(), 0);
        let layers = animation.timeline_layers(0);
        assert_eq!(layers[0].keys, vec![key(0, ""), key(1, "2")]);
        assert_eq!(layers[0].cels.len(), 2);
    }
}
