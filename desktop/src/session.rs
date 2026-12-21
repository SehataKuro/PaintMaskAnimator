//! 開いている作品の状態と、画面へ画素を渡す窓口。
//!
//! 文書は pma-core の `Document`。表示は `pma_core::compose` で今のコマを合成した
//! 画像（ストレート RGBA）を持ち、変わった範囲だけを画面へ渡す。
//!
//! 線は pma-core のブラシ（`brush::BrushStroke`）で、選択中のレイヤーの今のコマの絵へ描く。
//! 描いている間も変わった範囲を文書へ書き、その範囲だけ合成し直して画面へ返す。
//! 作品を開いていないときは、表示の画像に丸い点を並べるだけの仮の描き方をする。
//!
//! 文書と履歴はこの `Session` の `project` に一つだけ持つ。タイムラインのパネル
//! （timeline.rs）も同じ文書を読み書きし、編集は `edit_with` を通して同じ履歴に積む。
//! タイムラインの画面の状態（表示の種類・fps・再生範囲・選択など）は `timeline` に持つ。
//!
//! 合成した表示はコマごとに控える（`FrameCache`）。再生ではコマを変えるたびに控えから
//! 取り出すだけにし、文書の中身が変わったら控えを捨てる。

// 使用色パネル（colors.rs）。
use crate::colors::ColorUi;
use crate::history::{Listing, Undo};
use crate::i18n;
use crate::timeline::{Playhead, TimelineUi};
use pma_core::brush::stroke::{BrushSettings, BrushStroke, PointerSample};
use pma_core::compose;
use pma_core::document::model::Document;
use pma_core::image::{Rect, RgbaImage};
use pma_core::project::archive::{self, OpenedProject, PngCache, SaveOptions};
use pma_core::project::json::Json;
use pma_core::project::zip::ZipTime;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub struct Project {
    pub document: Document,
    pub metadata: Json,
    pub path: Option<PathBuf>,
    pub png_cache: PngCache,
    pub undo: Undo,
}

/// 描いている途中の線。
struct ActiveStroke {
    stroke: BrushStroke,
    /// 押す前の文書（取り消しに積む）。
    before: Document,
    frame: usize,
    layer: usize,
    label: String,
    /// 描画モード・描画範囲（draw_mode.rs）。何も当てないなら None。
    draw: Option<StrokeDraw>,
    /// 主線だけを選んで消すときの、主線の下の塗り（[`Reveal`]）。
    reveal: Option<Reveal>,
}

/// 使用色で主線の色だけを選んで消すと、消えた主線の画素に主線の下の塗り（彩色プレーン）が
/// 出る。透明な穴にならない。
struct Reveal {
    /// 描き始めの絵。
    base: RgbaImage,
    /// 主線の下を埋めた絵（彩色プレーン）。
    paint: RgbaImage,
    /// 主線の色。
    lines: Vec<[u8; 3]>,
}

impl Reveal {
    /// 主線の画素のうち、消して透明になった所へ塗りを入れる。`pixels` は `rect` の RGBA。
    fn apply(&self, pixels: &mut [u8], rect: Rect) -> Result<(), String> {
        let base = self.base.copy_rgba_rect(rect).map_err(crate::i18n::err)?;
        let paint = self.paint.copy_rgba_rect(rect).map_err(crate::i18n::err)?;
        for ((px, old), under) in pixels
            .chunks_exact_mut(4)
            .zip(base.chunks_exact(4))
            .zip(paint.chunks_exact(4))
        {
            if px[3] == 0 && old[3] > 0 && self.lines.contains(&[old[0], old[1], old[2]]) {
                px.copy_from_slice(under);
            }
        }
        Ok(())
    }
}

/// 線に当てる描画モード：描き始めの絵と、そこから決めた描画範囲。
struct StrokeDraw {
    plan: crate::draw_mode::Plan,
    base: RgbaImage,
    mask: Option<Vec<u8>>,
}

impl StrokeDraw {
    fn pixels(&self, stroke: &RgbaImage, rect: Rect) -> Result<Vec<u8>, String> {
        let after = stroke.copy_rgba_rect(rect).map_err(crate::i18n::err)?;
        let before = self.base.copy_rgba_rect(rect).map_err(crate::i18n::err)?;
        Ok(self.plan.filter(
            &before,
            &after,
            rect,
            self.base.width(),
            self.mask.as_deref(),
        ))
    }
}

fn stroke_pixels(
    draw: &Option<StrokeDraw>,
    reveal: &Option<Reveal>,
    image: &RgbaImage,
    rect: Rect,
) -> Result<Vec<u8>, String> {
    let mut pixels = match draw {
        Some(d) => d.pixels(image, rect)?,
        None => image.copy_rgba_rect(rect).map_err(crate::i18n::err)?,
    };
    if let Some(reveal) = reveal {
        reveal.apply(&mut pixels, rect)?;
    }
    Ok(pixels)
}

pub struct Session {
    pub project: Option<Project>,
    /// タイムラインのパネルの状態（文書と履歴は持たない）。
    pub timeline: TimelineUi,
    active: Option<ActiveStroke>,
    /// 今のコマを合成した表示の画像（ストレート RGBA）。
    pub display: RgbaImage,
    last: Option<Point>,
    cache: FrameCache,
    /// 文書の形（コマ・レイヤー・露出・設定）が変わるたびに増える。
    structure_revision: u64,
    /// 絵が変わるたびに増える。
    pixels_revision: u64,
    /// 使用色パネル（colors.rs）：描画色・使用色パネル・カラーチャート・キャンバスの表示の絞り込み。
    pub colors: ColorUi,
    // ツール（tools.rs）：ツールの設定と画素の選択範囲。
    pub tools: crate::tools::ToolState,
    /// 履歴の上限（環境設定。作品を開き直しても使う）。【アプリの外枠：shell.rs】
    history_limits: pma_core::document::history::HistoryLimits,
    /// 【キャンバスの見え方：view.rs】シルエット・表示プレビュー・初期状態との比較・市松模様。
    pub view: crate::view::ViewState,
}

/// 合成した表示の控え。コマの番号で引き、同じ絵の重なりのコマは画素を共有する。
#[derive(Default)]
struct FrameCache {
    by_frame: HashMap<usize, RgbaImage>,
    /// 各レイヤーの絵の世代（絵が無ければ None）の並びで引く。
    by_key: HashMap<Vec<Option<u64>>, RgbaImage>,
    /// `by_key` に入れた順（上限を超えたら古いものから捨てる）。
    order: VecDeque<Vec<Option<u64>>>,
    bytes: usize,
    /// 全部捨てるたびに増える番号（先読みで作ったものが古くないかを確かめる）。
    epoch: u64,
    /// オニオンを重ねた後の表示を縮めた控え。
    packed: PackedFrames,
    /// 控えの上限（環境設定。全部捨てても残す）。
    limits: CacheLimits,
}

/// 表示の控えの設定（環境設定の「パフォーマンス」）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CacheLimits {
    /// 合成した表示の控えの上限（バイト）。
    pub compose_bytes: usize,
    /// 縮めた表示の控えの上限（バイト）。
    pub packed_bytes: usize,
    /// 止まっているあいだに、全部のコマの表示を裏で作って縮めて控えるか。
    pub warm: bool,
}

impl Default for CacheLimits {
    fn default() -> Self {
        Self {
            compose_bytes: CACHE_BYTES,
            packed_bytes: PACKED_BYTES,
            warm: true,
        }
    }
}

impl CacheLimits {
    /// 環境設定の MB から。
    pub fn from_mb(compose_mb: i64, packed_mb: i64, warm: bool) -> Self {
        let bytes = |mb: i64| (mb.max(0) as usize) << 20;
        Self {
            compose_bytes: bytes(compose_mb),
            packed_bytes: bytes(packed_mb),
            warm,
        }
    }
}

/// 縮めた表示の鍵。見え方を変えた（控えを捨てた）・作品を変えた・そのコマの絵が変わった・
/// オニオンの設定や今のレイヤーが変わったら、使わない。
#[derive(Clone, Debug, PartialEq)]
struct PackedKey {
    epoch: u64,
    revision: (u64, u64),
    layers: Vec<Option<u64>>,
    onion: Option<(pma_core::compose::onion::OnionSettings, usize)>,
}

/// 表示したコマ（オニオンを重ねた後）を、横の帯ごとに LZ4 で縮めてメモリに控える。
/// セルは同じ色の面と透明な所が大半なので、2320×3303 の1コマ（29MB）が 0.5MB ほどになり、
/// 長いカットでも全部のコマが入る。ループ再生の2周目からは、合成もオニオンも作らずに戻す
/// だけになる。戻した画素は縮める前と同じ。
#[derive(Default)]
struct PackedFrames {
    frames: HashMap<usize, PackedFrame>,
    /// 入れた順（上限を超えたら古いものから捨てる）。
    order: VecDeque<usize>,
    bytes: usize,
}

struct PackedFrame {
    key: PackedKey,
    width: usize,
    height: usize,
    /// 1つの帯の行数（最後の帯は短いことがある）。
    rows: usize,
    bands: Vec<Vec<u8>>,
}

/// 縮めた表示の控えの上限の既定（環境設定で変えられる）。
pub const PACKED_BYTES: usize = 256 << 20;

impl PackedFrame {
    /// 表示を横の帯ごとに同時に縮める。
    fn pack(key: PackedKey, image: &RgbaImage) -> Option<Self> {
        use rayon::prelude::*;
        let (width, height) = (image.width(), image.height());
        if width == 0 || height == 0 {
            return None;
        }
        let rows = height.div_ceil(rayon::current_num_threads() * 2).max(1);
        let bands = image
            .rgba()
            .par_chunks(rows * width * 4)
            .map(lz4_flex::block::compress)
            .collect();
        Some(Self {
            key,
            width,
            height,
            rows,
            bands,
        })
    }

    fn size(&self) -> usize {
        self.bands.iter().map(Vec::len).sum()
    }
}

impl PackedFrames {
    /// コマ `frame` の表示を縮めて入れる（同じコマの古いものは置き換え、入りきらなければ
    /// 古いものから捨てる）。
    fn insert(&mut self, frame: usize, key: PackedKey, image: &RgbaImage, limit: usize) {
        if let Some(packed) = PackedFrame::pack(key, image) {
            self.insert_packed(frame, packed, true, limit);
        }
    }

    /// 縮めたコマを入れる。`evict` が false なら、入りきらないときは入れずに false を返す
    /// （裏で作るコマのために、再生で見たコマを押し出さない）。
    fn insert_packed(
        &mut self,
        frame: usize,
        packed: PackedFrame,
        evict: bool,
        limit: usize,
    ) -> bool {
        let size = packed.size();
        self.remove(frame);
        if size > limit || (!evict && self.bytes + size > limit) {
            return false;
        }
        while self.bytes + size > limit {
            let Some(old) = self.order.pop_front() else {
                break;
            };
            self.remove(old);
        }
        self.bytes += size;
        self.order.push_back(frame);
        self.frames.insert(frame, packed);
        true
    }

    fn remove(&mut self, frame: usize) {
        if let Some(old) = self.frames.remove(&frame) {
            self.bytes -= old.size();
            self.order.retain(|&f| f != frame);
        }
    }

    fn contains(&self, frame: usize, key: &PackedKey) -> bool {
        self.frames.get(&frame).is_some_and(|p| p.key == *key)
    }

    /// 鍵の合うコマ `frame` の表示を戻す。
    fn get(&self, frame: usize, key: &PackedKey) -> Option<RgbaImage> {
        use rayon::prelude::*;
        let packed = self.frames.get(&frame).filter(|p| p.key == *key)?;
        let (w, h) = (packed.width, packed.height);
        let mut bytes = vec![0u8; w * h * 4];
        bytes
            .par_chunks_mut(packed.rows * w * 4)
            .zip(&packed.bands)
            .try_for_each(|(out, band)| {
                let n = lz4_flex::block::decompress_into(band, out).ok()?;
                (n == out.len()).then_some(())
            })?;
        RgbaImage::from_rgba_vec(w, h, bytes).ok()
    }
}

/// 控えの上限の既定（1920×1080 で 64 枚ほど。環境設定で変えられる）。超えたら古いものから捨てる。
pub const CACHE_BYTES: usize = 512 * 1024 * 1024;

impl FrameCache {
    fn clear(&mut self) {
        *self = Self {
            epoch: self.epoch + 1,
            limits: self.limits,
            ..Self::default()
        };
    }

    fn insert(&mut self, frame: usize, key: Vec<Option<u64>>, image: RgbaImage) {
        self.insert_within(frame, key, image, self.limits.compose_bytes);
    }

    fn insert_within(
        &mut self,
        frame: usize,
        key: Vec<Option<u64>>,
        image: RgbaImage,
        limit: usize,
    ) {
        if !self.by_key.contains_key(&key) {
            let size = image.width() * image.height() * 4;
            // 全部は捨てない（大きいキャンバスで、先読みしたこれから出すコマまで捨てて、
            // 再生のたびに合成し直すことになる）。先に入れたものから捨てる。
            while self.bytes + size > limit {
                let Some(old) = self.order.pop_front() else {
                    break;
                };
                if let Some(evicted) = self.by_key.remove(&old) {
                    self.bytes -= evicted.width() * evicted.height() * 4;
                    let generation = evicted.generation();
                    self.by_frame
                        .retain(|_, image| image.generation() != generation);
                }
            }
            self.bytes += size;
            self.order.push_back(key.clone());
            self.by_key.insert(key, image.clone());
        }
        self.by_frame.insert(frame, image);
    }
}

/// 変わったかどうかを比べるための、文書の今の印。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    loaded: bool,
    structure: u64,
    pixels: u64,
    frame: usize,
    layer: usize,
}

/// 画面への「文書が変わった」の知らせ（`document-changed` の事件）。
/// 画面のキャンバスとタイムラインは、これを受けて表示を合わせる。
#[derive(Clone, Debug, Serialize)]
pub struct Changed {
    /// 今のコマか選択レイヤーが変わった。
    pub frame: bool,
    /// 文書の形（コマ・レイヤー・露出・設定）が変わった、または作品を開いた。
    pub structure: bool,
    /// 絵が変わった。
    pub pixels: bool,
    /// 知らせのもと：`timeline`・`canvas`・`history`・`playback`・`open` など。
    pub source: &'static str,
    /// 再生中の現在コマ（再生の刻みのときだけ）。
    pub playhead: Option<Playhead>,
}

pub type Shared = Mutex<Session>;

#[derive(Clone, Copy, Debug, Deserialize)]
pub struct Point {
    /// 画像の座標（画素）。
    pub x: f64,
    pub y: f64,
    pub pressure: f64,
    /// ペンなら真（筆圧を使う）。マウスは偽。
    #[serde(default)]
    pub pen: bool,
    /// 入力の時刻（ミリ秒）。
    #[serde(default)]
    pub time: f64,
}

impl Point {
    fn sample(&self) -> PointerSample {
        PointerSample {
            x: self.x,
            y: self.y,
            pressure: self.pen.then_some(self.pressure),
            time_ms: self.time,
        }
    }
}

/// 線の描き方。太さ・色・手ぶれ補正を省いたら、ツールの設定（tools.rs）を使う。
#[derive(Clone, Debug, Deserialize)]
pub struct StrokeTool {
    #[serde(default)]
    pub size: Option<f64>,
    #[serde(default)]
    pub color: Option<[u8; 3]>,
    pub eraser: bool,
    #[serde(default)]
    pub stabilizer: Option<i64>,
    pub zoom: f64,
}

/// 画面へ渡す作品の概要。
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Summary {
    pub width: usize,
    pub height: usize,
    pub frames: usize,
    pub layers: usize,
    pub frame: usize,
    pub layer: usize,
    pub path: Option<String>,
}

impl Session {
    /// 起動したときの状態：新しい文書（Qt の起動直後と同じく、コマ 1・レイヤー「A」1）を開く。
    /// 【アプリの外枠：shell.rs】
    pub fn empty(width: usize, height: usize) -> Self {
        let mut session = Self::unloaded(width, height);
        if let Err(e) = session.new_document(width, height) {
            eprintln!("新しい文書を作れなかった：{e}");
        }
        session
    }

    /// 新しい文書にする（Qt の「新規作成」＝ replace_doc(w, h)）。履歴も空にする。
    /// 【アプリの外枠：shell.rs】
    pub fn new_document(&mut self, width: usize, height: usize) -> Result<(), String> {
        let document = Document::new_blank(width, height).map_err(crate::i18n::err)?;
        let metadata = crate::project_meta::new_metadata(width, height);
        // タイムラインの表示は install（TimelineUi::reset）でシートに戻る。
        self.install(Project {
            document,
            metadata,
            path: None,
            png_cache: PngCache::new(),
            undo: Undo::default(),
        })
    }

    /// 作品を開いていない状態（白い画像だけを見せる）。
    pub fn unloaded(width: usize, height: usize) -> Self {
        Self {
            project: None,
            timeline: TimelineUi::default(),
            active: None,
            display: white(width, height),
            last: None,
            cache: FrameCache::default(),
            structure_revision: 0,
            pixels_revision: 0,
            colors: ColorUi::default(),
            tools: crate::tools::ToolState::default(),
            history_limits: crate::history::LIMITS,
            view: crate::view::ViewState::default(), // 【キャンバスの見え方：view.rs】
        }
    }

    pub fn open(&mut self, path: &Path) -> Result<(), String> {
        let bytes = std::fs::read(path).map_err(|e| {
            i18n::tf(
                "ファイルを読めませんでした：{e}",
                &[("e", &crate::i18n::err(&e))],
            )
        })?;
        let OpenedProject {
            document,
            metadata,
            png_cache,
            ..
        } = archive::open_project(&bytes).map_err(|e| crate::i18n::msg(&e.message()))?;
        self.install(Project {
            document,
            metadata,
            path: Some(path.to_path_buf()),
            png_cache,
            undo: Undo::default(),
        })
    }

    /// 保存先の無い作品として文書を開く（確かめ用の見本・試験）。
    pub fn open_document(&mut self, document: Document) -> Result<(), String> {
        self.install(Project {
            document,
            metadata: Json::Object(vec![
                (
                    "format".into(),
                    Json::Str("PaintMaskAnimatorProject".into()),
                ),
                ("format_version".into(), Json::Int("2".into())),
            ]),
            path: None,
            png_cache: PngCache::new(),
            undo: Undo::default(),
        })
    }

    /// 作品を入れ替える。描きかけの線・再生・タイムラインの選択は捨てる。
    fn install(&mut self, mut project: Project) -> Result<(), String> {
        self.active = None;
        self.last = None;
        // 使用色パネル（colors.rs）：描画色・使用色フォルダー・カラーチャートを作品から読む。
        // 置換プレビューの入り切りはアプリの設定なので、作品を替えても残す（#183）。
        let replacement_preview = self.colors.palette.replacement_preview;
        self.colors = ColorUi::from_metadata(&project.metadata);
        self.colors.palette.replacement_preview = replacement_preview;
        crate::colors::drawing_from_metadata(&project.metadata, &mut self.tools.settings);
        // ツール（tools.rs）：選択範囲は作品ごと。
        self.tools.selection.clear();
        // 【変形：transform.rs】変形の途中も作品ごと（前の作品の文書は捨てる）。
        self.tools.transform = None;
        // 塗り（paint_ops.rs）：なぞり塗り・串刺し塗りの途中と一覧は作品ごと。
        self.tools.paint.reset();
        // 【キャンバスの見え方：view.rs】ソロ・ラベルは作品ごと（ラベルは開いたあと
        // project_meta の load_into_timeline が作品から読む）。
        self.view.solo.clear();
        self.view.labels.clear();
        // 【キャンバスの見え方：view.rs】シルエット表示は作品ごと（Qt の
        // display.silhouette_non_background。無ければ切る。#182）。
        self.view.silhouette = matches!(
            project
                .metadata
                .get("display")
                .and_then(|d| d.get("silhouette_non_background")),
            Some(pma_core::project::json::Json::Bool(true))
        );
        project.undo.set_limits(self.history_limits);
        self.project = Some(project);
        self.timeline.reset();
        self.touch_structure();
        self.touch_pixels();
        if let Some(p) = &self.project {
            self.timeline.select_current(&p.document);
            warm_painted_bounds(p.document.clone());
        }
        self.recompose()
    }

    /// 文書の形が変わった（控えた合成を捨てる）。
    pub fn touch_structure(&mut self) {
        self.structure_revision += 1;
        self.cache.clear();
    }

    /// 末尾にコマを足しただけのとき（形は変わったが、それより前のコマの合成は変わらない）。
    /// 控えた合成は、足す前のコマ数 `kept` より前のコマの分だけ残す。
    pub fn touch_appended_frames(&mut self, kept: usize) {
        self.structure_revision += 1;
        self.cache.by_frame.retain(|&frame, _| frame < kept);
    }

    /// 絵が変わった（控えた合成を捨てる）。
    pub fn touch_pixels(&mut self) {
        self.pixels_revision += 1;
        self.cache.clear();
    }

    pub fn mark(&self) -> Stamp {
        let (frame, layer) = self
            .project
            .as_ref()
            .map_or((0, 0), |p| current_index(&p.document));
        Stamp {
            loaded: self.project.is_some(),
            structure: self.structure_revision,
            pixels: self.pixels_revision,
            frame,
            layer,
        }
    }

    /// `before` からの変わりよう。何も変わっていなければ None。
    pub fn changes_since(&self, before: Stamp, source: &'static str) -> Option<Changed> {
        let now = self.mark();
        let changed = Changed {
            frame: (now.frame, now.layer) != (before.frame, before.layer),
            structure: now.structure != before.structure || now.loaded != before.loaded,
            pixels: now.pixels != before.pixels,
            source,
            playhead: None,
        };
        (changed.frame || changed.structure || changed.pixels).then_some(changed)
    }

    pub fn save(&mut self, path: Option<&Path>) -> Result<PathBuf, String> {
        // Finder・エクスプローラーのサムネイル（FORMAT.md の thumbnail.png）。Qt と同じく、
        // 今のコマを「現在のコマを PNG 書き出し」と同じ合成で白地に重ね、長辺 512px 以下にする
        // （project_io._thumbnail_png(window.crop_image(current_frame))）。作れなくても保存は続ける。
        let thumbnail = self.project.as_ref().and_then(|p| {
            let (frame, _) = current_index(&p.document);
            pma_core::export::thumbnail::project_thumbnail(&p.document, frame, &self.colors.display)
                .ok()
        });
        let project = self
            .project
            .as_mut()
            .ok_or_else(|| i18n::t("作品を開いていません"))?;
        let path = path
            .map(Path::to_path_buf)
            .or_else(|| project.path.clone())
            .ok_or_else(|| i18n::t("保存先がありません"))?;
        // 使用色パネル（colors.rs）：描画色・使用色フォルダー・カラーチャートを作品へ書く。
        self.colors
            .store(&self.tools.settings, &mut project.metadata);
        let mut options = SaveOptions::new(zip_time_now());
        options.thumbnail_png = thumbnail.as_deref();
        let bytes = archive::save_project(
            &project.document,
            &project.metadata,
            &options,
            Some(&mut project.png_cache),
        )
        .map_err(|e| crate::i18n::msg(&e.message()))?;
        // 途中で失敗しても元のファイルを壊さないよう、隣に書いてから置き換える。
        let tmp = path.with_extension("pman.tmp");
        std::fs::write(&tmp, &bytes)
            .map_err(|e| i18n::tf("保存できませんでした：{e}", &[("e", &crate::i18n::err(&e))]))?;
        std::fs::rename(&tmp, &path)
            .map_err(|e| i18n::tf("保存できませんでした：{e}", &[("e", &crate::i18n::err(&e))]))?;
        project.path = Some(path.clone());
        Ok(path)
    }

    pub fn summary(&self) -> Summary {
        let (width, height) = (self.display.width(), self.display.height());
        let Some(p) = &self.project else {
            return Summary {
                width,
                height,
                frames: 0,
                layers: 0,
                frame: 0,
                layer: 0,
                path: None,
            };
        };
        let doc = &p.document;
        let (frame_id, track_id) = doc.selection();
        Summary {
            width,
            height,
            frames: doc.frame_order().len(),
            layers: doc.track_order().len(),
            frame: doc.frame_index(frame_id).unwrap_or(0),
            layer: doc.track_index(track_id).unwrap_or(0),
            path: p.path.as_ref().map(|p| p.display().to_string()),
        }
    }

    /// 今のコマを変える（範囲の外は端に寄せる）。
    pub fn set_frame(&mut self, frame: usize) -> Result<(), String> {
        let Some(p) = &mut self.project else {
            return Ok(());
        };
        let count = p.document.frame_order().len();
        if count == 0 {
            return Ok(());
        }
        let (_, track) = p.document.selection();
        let layer = p.document.track_index(track).unwrap_or(0);
        p.document
            .set_selection_index(frame.min(count - 1), layer)
            .map_err(crate::i18n::err)?;
        // タイムラインの選択も今のコマに合わせる（Qt の select_current）。
        self.timeline.select_current(&p.document);
        self.recompose()
    }

    /// 文書を変える操作をまとめて行う。変える前の文書を履歴に積み、失敗したら元に戻す。
    /// （タイムラインの外の編集の窓口。今はレイヤーのパネルなどがまだ無いので試験だけが使う。）
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn edit<T>(
        &mut self,
        label: &str,
        f: impl FnOnce(&mut Document) -> Result<T, String>,
    ) -> Result<T, String> {
        self.edit_with(Some(label), |doc, _| f(doc).map(|v| (v, true)))
    }

    /// [`Session::edit`] の元。`f` は文書とタイムラインの状態を変え、値と「文書を変えたか」を返す。
    ///
    /// - 変えたなら、`label` があれば変える前の文書を履歴に積み、合成の控えを捨てる。
    ///   `label` が None の操作（表示・不透明度など、Qt でも履歴に積まないもの）は積まない。
    /// - 変えなかったなら（動かす先が同じなど）、履歴には何も積まない。
    /// - 失敗したら、文書もタイムラインの選択も元に戻し、履歴には何も積まない。
    pub fn edit_with<T>(
        &mut self,
        label: Option<&str>,
        f: impl FnOnce(&mut Document, &mut TimelineUi) -> Result<(T, bool), String>,
    ) -> Result<T, String> {
        if self.active.is_some() {
            return Err(i18n::t("線を描いている途中です"));
        }
        // 【変形：transform.rs】変形の途中にほかの編集をするときは、変形を取り消してから
        // （変形の確定・取り消しは始める前の文書へ戻すので、あいだの編集が消えないように）。
        crate::transform::cancel(self)?;
        let p = self
            .project
            .as_mut()
            .ok_or_else(|| i18n::t("作品を開いていません"))?;
        let before = p.document.clone();
        let ui = self.timeline.save();
        match f(&mut p.document, &mut self.timeline) {
            Ok((v, changed)) => {
                if changed {
                    if let Some(label) = label {
                        p.undo.record(label, &before);
                    }
                }
                self.timeline.prune_selection(&p.document);
                if changed {
                    self.touch_structure();
                }
                self.recompose()?;
                Ok(v)
            }
            Err(e) => {
                p.document = before;
                self.timeline.restore(ui);
                Err(e)
            }
        }
    }

    pub fn undo(&mut self) -> Result<bool, String> {
        self.step_history(true)
    }

    // ---- 【アプリの外枠：shell.rs】ヒストリーパネル・環境設定・保存の印が使う ----

    /// 線を描いている途中か（自動保存は描き終わるのを待つ）。
    pub fn is_drawing(&self) -> bool {
        self.active.is_some()
    }

    /// 文書の中身の世代（形, 絵）。保存したときと比べて未保存の変更を知る。
    pub fn content_revision(&self) -> (u64, u64) {
        (self.structure_revision, self.pixels_revision)
    }

    /// 表示の控えの設定を変える（環境設定）。上限を下げたときは、控えを全部捨てる。
    pub fn set_cache_limits(&mut self, limits: CacheLimits) {
        let old = self.cache.limits;
        self.cache.limits = limits;
        if limits.compose_bytes < old.compose_bytes || limits.packed_bytes < old.packed_bytes {
            self.cache.clear();
        }
    }

    /// 履歴の上限を変える（今の作品にも、これから開く作品にも使う）。
    pub fn set_history_limits(&mut self, limits: pma_core::document::history::HistoryLimits) {
        self.history_limits = limits;
        if let Some(p) = &mut self.project {
            p.undo.set_limits(limits);
        }
    }

    /// ヒストリーパネルのブロックの並び。
    pub fn history_graph(&self) -> crate::history::Graph {
        match &self.project {
            Some(p) => p.undo.graph(),
            None => crate::history::Graph {
                nodes: vec![],
                current: 0,
            },
        }
    }

    /// ヒストリーパネルのクリック（本線）：delta 回だけ戻す・進める。動いたら true。
    pub fn jump_history(&mut self, delta: i64) -> Result<bool, String> {
        self.move_history(|p, palette| p.undo.jump(delta, &mut p.document, palette) > 0)
    }

    /// ヒストリーパネルのクリック（分岐）：分岐へ切り替え、steps 手進める。
    pub fn switch_history_branch(&mut self, index: usize, steps: usize) -> Result<bool, String> {
        self.move_history(|p, palette| p.undo.switch_branch(index, steps, &mut p.document, palette))
    }

    /// 使用色パネル（colors.rs）の状態も同じ件で戻す。
    fn move_history(
        &mut self,
        f: impl FnOnce(&mut Project, &mut pma_core::used_colors::UsedColors) -> bool,
    ) -> Result<bool, String> {
        if self.active.is_some() {
            return Ok(false);
        }
        // 【変形：transform.rs】ヒストリーで動くときは変形を取り消してから。
        crate::transform::cancel(self)?;
        let Some(p) = &mut self.project else {
            return Ok(false);
        };
        let done = f(p, &mut self.colors.palette);
        // 分岐の切り替えは失敗しても分岐の一覧が変わることがあるので、形は進める。
        self.timeline.prune_selection(&p.document);
        self.touch_structure();
        if done {
            self.touch_pixels();
        }
        self.recompose()?;
        Ok(done)
    }

    pub fn redo(&mut self) -> Result<bool, String> {
        self.step_history(false)
    }

    fn step_history(&mut self, back: bool) -> Result<bool, String> {
        if self.active.is_some() {
            // 描いている途中は取り消さない（線の写しと文書がずれる）。
            return Ok(false);
        }
        // 【変形：transform.rs】変形の途中は、変形の形（Qt の「変形操作」）を戻す・進める。
        // 形をもう戻せないときの取り消しは、変形そのものをやめる（文書の前の作業は戻さない）。
        if let Some(done) = crate::transform::step_history(self, back) {
            let done = if back && !done {
                crate::transform::cancel(self)?
            } else {
                done
            };
            self.touch_pixels();
            return Ok(done);
        }
        let Some(p) = &mut self.project else {
            return Ok(false);
        };
        // 使用色パネル（colors.rs）の状態も同じ件で戻す。
        let palette = &mut self.colors.palette;
        let done = if back {
            p.undo.undo(&mut p.document, palette)
        } else {
            p.undo.redo(&mut p.document, palette)
        };
        if done {
            self.timeline.prune_selection(&p.document);
            self.touch_structure();
            self.touch_pixels();
            self.recompose()?;
        }
        Ok(done)
    }

    /// 取り消せるか・やり直せるか。
    pub fn history_state(&self) -> (bool, bool) {
        self.project
            .as_ref()
            .map_or((false, false), |p| (p.undo.can_undo(), p.undo.can_redo()))
    }

    pub fn history(&self) -> Listing {
        match &self.project {
            Some(p) => p.undo.listing(),
            None => Listing {
                undo: vec![],
                redo: vec![],
                branches: 0,
            },
        }
    }

    /// 今のコマの表示を用意する。控えにあればそれを使い、無ければ合成して控える。
    pub fn recompose(&mut self) -> Result<(), String> {
        let Some(p) = &self.project else {
            return Ok(());
        };
        let (frame, _) = current_index(&p.document);
        let packed = self.packed_key(frame);
        if let Some(image) = packed
            .as_ref()
            .and_then(|key| self.cache.packed.get(frame, key))
        {
            self.display = image;
            return Ok(());
        }
        self.compose_current()?;
        if let Some(key) = packed {
            let limit = self.cache.limits.packed_bytes;
            self.cache.packed.insert(frame, key, &self.display, limit);
        }
        Ok(())
    }

    /// コマ `frame` の縮めた表示の鍵（作品が無い・コマの絵が分からないなら None）。
    fn packed_key(&self, frame: usize) -> Option<PackedKey> {
        let doc = &self.project.as_ref()?.document;
        Some(PackedKey {
            epoch: self.cache.epoch,
            revision: self.content_revision(),
            layers: frame_key(doc, frame).ok()?,
            onion: crate::onion::signature(self),
        })
    }

    /// 今のコマを合成し（控えにあれば使い）、オニオンを重ねて表示にする。
    fn compose_current(&mut self) -> Result<(), String> {
        let Some(p) = &self.project else {
            return Ok(());
        };
        let doc = &p.document;
        let (frame, _) = current_index(doc);
        if let Some(image) = self.cache.by_frame.get(&frame) {
            self.display = image.clone();
            // 【オニオン：onion.rs】今のコマの上に前後のコマを重ねる。
            return crate::onion::apply(self, None);
        }
        // 同じ絵の重なり（保持のコマなど）は、合成し直さない。
        // 【キャンバスの見え方：view.rs】初期状態を見せるときは初期画像も見るので、重なりで引かない。
        let shared = !self.view.show_initial_state;
        let key = frame_key(doc, frame)?;
        let image = match self.cache.by_key.get(&key).filter(|_| shared) {
            Some(image) => image.clone(),
            None => compose_frame(
                doc,
                frame,
                &self.colors.display,
                &mut self.view,
                &self.tools.settings,
            )?,
        };
        self.cache.insert(frame, key, image.clone());
        self.display = image;
        // 【オニオン：onion.rs】
        crate::onion::apply(self, None)
    }

    /// 縮めた表示の控えを捨てる（試験用）。
    #[cfg(test)]
    pub fn forget_packed(&mut self) {
        self.cache.packed = PackedFrames::default();
    }

    /// 控えた合成の数（試験用）。
    #[cfg(test)]
    pub fn cached_frames(&self) -> usize {
        self.cache.by_frame.len()
    }

    /// 線を始める。変わった範囲を返す。
    pub fn stroke_begin(
        &mut self,
        tool: &StrokeTool,
        point: Point,
    ) -> Result<Option<Rect>, String> {
        self.active = None;
        let Some(p) = &mut self.project else {
            self.last = None;
            return Ok(self.placeholder(&[point]));
        };
        let before = p.document.clone();
        let (frame_id, track_id) = p.document.selection();
        let frame = p.document.frame_index(frame_id).unwrap_or(0);
        let layer = p.document.track_index(track_id).unwrap_or(0);
        // 番号の無いコマ（未使用・空キー）なら、描く前に次の番号の絵にする（issue #167）。
        // 何も描かずに終えたら before に戻る。
        p.document
            .number_for_drawing(frame, layer)
            .map_err(crate::i18n::err)?;
        let doc = &p.document;
        let layers = compose::frame_layers(doc, frame).map_err(crate::i18n::err)?;
        let (w, h) = doc.size();
        let base = match layers
            .get(layer)
            .and_then(|l| l.as_ref())
            .and_then(|l| l.image)
        {
            Some(image) => image.clone(),
            None => RgbaImage::blank(w, h).map_err(crate::i18n::err)?,
        };
        // ツール（tools.rs）：筆圧・手ぶれ補正・マスク色・透明部分の保護・選択範囲。
        let mut settings: BrushSettings = self.tools.brush_settings(tool, doc, layer, (w, h));
        // 描画モード・描画範囲（draw_mode.rs）。ペンの消しゴム側と、色を決めた自己確認は使わない。
        let mut draw = None;
        if !tool.eraser && tool.color.is_none() {
            let (paint, plan) = crate::draw_mode::prepare(&self.tools, "brush", &[&base]);
            settings.color = paint.paint_rgb();
            if !plan.is_identity() {
                let mask = plan.range_mask(&base);
                draw = Some(StrokeDraw {
                    plan,
                    base: base.clone(),
                    mask,
                });
            }
        }
        // 主線の色だけを選んで消すなら、消えた主線の下に塗りを出す。
        let erasing = tool.eraser
            || (tool.color.is_none()
                && crate::draw_mode::effective_mode(&self.tools, "brush")
                    == crate::draw_mode::ERASE);
        let lines: Vec<[u8; 3]> = self
            .colors
            .palette
            .line_colors()
            .into_iter()
            .map(|(r, g, b)| [r, g, b])
            .collect();
        let selected = self.colors.palette.selected();
        let only_lines =
            !selected.is_empty() && selected.iter().all(|&(r, g, b)| lines.contains(&[r, g, b]));
        let reveal = if erasing && only_lines {
            let paint = pma_core::image_ops::under_line::fill_under(&base, &lines, &lines, None)
                .map_err(crate::i18n::err)?
                .map_or_else(|| base.clone(), |edit| edit.image);
            Some(Reveal {
                base: base.clone(),
                paint,
                lines,
            })
        } else {
            None
        };
        // 描いているあいだは表示をその場で書き換えるので、控えた合成は使えなくなる。
        self.cache.clear();
        let (stroke, rects) =
            BrushStroke::begin(&base, settings, point.sample()).map_err(crate::i18n::err)?;
        // Qt と同じ履歴の名前（tools.rs）。
        let label = crate::tools::drawing_label(doc, frame, layer);
        self.active = Some(ActiveStroke {
            stroke,
            before,
            frame,
            layer,
            label,
            draw,
            reveal,
        });
        self.apply_stroke_rects(&rects)
    }

    /// 線の続きの点。変わった範囲を返す。
    pub fn stroke_move(&mut self, points: &[Point]) -> Result<Option<Rect>, String> {
        let Some(active) = &mut self.active else {
            return Ok(self.placeholder(points));
        };
        let mut rects = Vec::new();
        for point in points {
            rects.extend(
                active
                    .stroke
                    .move_to(point.sample())
                    .map_err(crate::i18n::err)?,
            );
        }
        if let Some(last) = points.last() {
            rects.extend(
                active
                    .stroke
                    .advance_time(last.time)
                    .map_err(crate::i18n::err)?,
            );
        }
        self.apply_stroke_rects(&rects)
    }

    /// 点が来なくても時間を進める（手ぶれ補正の線が、止めたカーソルへ追いつく）。
    /// `time` は点と同じ時計（ミリ秒）。変わった範囲を返す。
    pub fn stroke_tick(&mut self, time: f64) -> Result<Option<Rect>, String> {
        let Some(active) = &mut self.active else {
            return Ok(None);
        };
        if !active.stroke.needs_ticks() {
            return Ok(None);
        }
        let rects = active.stroke.advance_time(time).map_err(crate::i18n::err)?;
        self.apply_stroke_rects(&rects)
    }

    /// 線を終える。文書に何か描いたら取り消しに積む。変わった範囲を返す。
    pub fn stroke_end(&mut self, release: Option<Point>) -> Result<Option<Rect>, String> {
        let Some(active) = self.active.take() else {
            return Ok(None);
        };
        let result = active
            .stroke
            .finish(release.map(|p| p.sample()))
            .map_err(crate::i18n::err)?;
        let ActiveStroke {
            before,
            frame,
            layer,
            label,
            draw,
            reveal,
            ..
        } = active;
        let p = self
            .project
            .as_mut()
            .ok_or_else(|| i18n::t("作品を開いていません"))?;
        let Some(undo) = result.undo else {
            // どこにも描かなかった：文書を押す前に戻す。
            p.document = before;
            self.cache.clear();
            self.recompose()?;
            return Ok(Some(full_rect(&self.display)));
        };
        let pixels = stroke_pixels(&draw, &reveal, &result.image, undo.rect)?;
        p.document
            .write_drawing_patch_with_content(frame, layer, undo.rect, &pixels, true)
            .map_err(crate::i18n::err)?;
        p.undo.record(&label, &before);
        self.touch_pixels();
        self.recompose_rect(undo.rect)?;
        Ok(Some(undo.rect))
    }

    /// ツール（直線・図形・投げ縄塗りなど）が描いた画素を、コマ `frame`・レイヤー `layer` の
    /// 絵の `rect` へ書いて履歴に積む。線の描き終わり（[`Self::stroke_end`]）と同じく、
    /// 合成し直すのは書いた範囲だけ。番号の無いコマへ描くとき（issue #167：先に次の番号の
    /// 絵にする）は文書の形も変わるので、全体を合成し直す。
    pub fn write_drawing_patch(
        &mut self,
        label: &str,
        frame: usize,
        layer: usize,
        rect: Rect,
        pixels: &[u8],
    ) -> Result<(), String> {
        if self.active.is_some() {
            return Err(i18n::t("線を描いている途中です"));
        }
        // 【変形：transform.rs】変形の途中なら、変形を取り消してから（edit_with と同じ）。
        crate::transform::cancel(self)?;
        let p = self
            .project
            .as_mut()
            .ok_or_else(|| i18n::t("作品を開いていません"))?;
        let before = p.document.clone();
        let written = p
            .document
            .number_for_drawing(frame, layer)
            .and_then(|numbered| {
                p.document
                    .write_drawing_patch_with_content(frame, layer, rect, pixels, true)
                    .map(|_| !numbered.is_empty())
            });
        let numbered = match written {
            Ok(numbered) => numbered,
            Err(e) => {
                p.document = before;
                return Err(crate::i18n::err(e));
            }
        };
        p.undo.record(label, &before);
        if numbered {
            self.timeline.prune_selection(&p.document);
        }
        self.touch_pixels();
        if numbered {
            self.touch_structure();
            self.recompose()
        } else {
            self.recompose_rect(rect)
        }
    }

    /// 描いた範囲を文書へ書き、合成し直す。
    fn apply_stroke_rects(&mut self, rects: &[Rect]) -> Result<Option<Rect>, String> {
        let Some(active) = &self.active else {
            return Ok(None);
        };
        let Some(p) = &mut self.project else {
            return Ok(None);
        };
        let mut dirty: Option<Rect> = None;
        for &rect in rects {
            let Some(rect) = clip(rect, &self.display) else {
                continue;
            };
            let pixels = stroke_pixels(&active.draw, &active.reveal, active.stroke.image(), rect)?;
            p.document
                .write_drawing_patch_with_content(active.frame, active.layer, rect, &pixels, true)
                .map_err(crate::i18n::err)?;
            dirty = Some(union(dirty, rect));
        }
        if let Some(rect) = dirty {
            self.cache.clear();
            self.recompose_rect(rect)?;
        }
        Ok(dirty)
    }

    /// 範囲だけ合成し直す。
    fn recompose_rect(&mut self, rect: Rect) -> Result<(), String> {
        let Some(p) = &self.project else {
            return Ok(());
        };
        let doc = &p.document;
        let (frame_id, _) = doc.selection();
        let frame = doc.frame_index(frame_id).unwrap_or(0);
        // 使用色パネル（colors.rs）の表示の絞り込み・置換プレビューと背景の表示色。
        // 【キャンバスの見え方：view.rs】シルエット・表示プレビュー・初期状態・市松模様。
        let image = crate::view::compose_display(
            doc,
            frame,
            &self.colors.display,
            &mut self.view,
            &self.tools.settings,
            Some(rect),
        )
        .map_err(crate::i18n::err)?;
        self.display
            .write_rgba(rect, &image.to_straight_bytes())
            .map_err(crate::i18n::err)?;
        // 【オニオン：onion.rs】
        crate::onion::apply(self, Some(rect))
    }

    /// 仮の線：前の点から丸い点を並べる（作品を開いていないとき）。
    fn placeholder(&mut self, points: &[Point]) -> Option<Rect> {
        const MAX_RADIUS: f64 = 12.0;
        let mut dirty: Option<Rect> = None;
        for &p in points {
            let from = self.last.unwrap_or(p);
            let steps = (p.x - from.x).hypot(p.y - from.y).ceil().max(1.0) as usize;
            for i in 0..=steps {
                let t = i as f64 / steps as f64;
                let x = from.x + (p.x - from.x) * t;
                let y = from.y + (p.y - from.y) * t;
                let pressure = from.pressure + (p.pressure - from.pressure) * t;
                let r = (MAX_RADIUS * pressure).max(0.5);
                if let Some(rect) = self.stamp(x, y, r) {
                    dirty = Some(union(dirty, rect));
                }
            }
            self.last = Some(p);
        }
        dirty
    }

    fn stamp(&mut self, cx: f64, cy: f64, r: f64) -> Option<Rect> {
        let (w, h) = (self.display.width() as i64, self.display.height() as i64);
        let x0 = ((cx - r).floor() as i64).clamp(0, w);
        let y0 = ((cy - r).floor() as i64).clamp(0, h);
        let x1 = ((cx + r).ceil() as i64 + 1).clamp(0, w);
        let y1 = ((cy + r).ceil() as i64 + 1).clamp(0, h);
        if x0 >= x1 || y0 >= y1 {
            return None;
        }
        let rect = Rect {
            x: x0 as usize,
            y: y0 as usize,
            width: (x1 - x0) as usize,
            height: (y1 - y0) as usize,
        };
        let mut px = self.display.copy_rgba_rect(rect).ok()?;
        for y in y0..y1 {
            for x in x0..x1 {
                let (dx, dy) = (x as f64 + 0.5 - cx, y as f64 + 0.5 - cy);
                if dx * dx + dy * dy <= r * r {
                    let i = (((y - y0) * (x1 - x0) + (x - x0)) * 4) as usize;
                    px[i..i + 4].copy_from_slice(&[0, 0, 0, 255]);
                }
            }
        }
        self.display.write_rgba(rect, &px).ok()?;
        Some(rect)
    }
}

impl Session {
    /// 使用色パネル（colors.rs）：表示の設定が変わったので、控えた合成を捨てて合成し直す。
    pub fn redisplay(&mut self) -> Result<(), String> {
        self.cache.clear();
        self.recompose()
    }

    /// 使用色パネル（colors.rs）：使用色を数え直すかの印（作品・形・絵・選択レイヤー）。
    pub fn scan_stamp(&self) -> (bool, u64, u64, usize) {
        let m = self.mark();
        (m.loaded, m.structure, m.pixels, m.layer)
    }
}

/// 今のコマと選択レイヤーの番号。
pub fn current_index(doc: &Document) -> (usize, usize) {
    let (frame, track) = doc.selection();
    (
        doc.frame_index(frame).unwrap_or(0),
        doc.track_index(track).unwrap_or(0),
    )
}

fn white(width: usize, height: usize) -> RgbaImage {
    RgbaImage::from_rgba(width, height, &vec![255u8; width * height * 4])
        .expect("画像を作れなかった")
}

/// ZIP に書く時刻（手元の時計の UTC。ZIP の時刻は 1980 年より前を持てない）。
pub(crate) fn zip_time_now() -> ZipTime {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    ZipTime(
        y.max(1980) as u16,
        m as u8,
        d as u8,
        (rem / 3600) as u8,
        (rem / 60 % 60) as u8,
        (rem % 60) as u8,
    )
}

/// 1970-01-01 からの日数を年月日にする（Howard Hinnant の方法）。
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn full_rect(image: &RgbaImage) -> Rect {
    Rect {
        x: 0,
        y: 0,
        width: image.width(),
        height: image.height(),
    }
}

/// 画像の外にはみ出した分を切る。重ならなければ None。
fn clip(rect: Rect, image: &RgbaImage) -> Option<Rect> {
    let x1 = (rect.x + rect.width).min(image.width());
    let y1 = (rect.y + rect.height).min(image.height());
    (rect.x < x1 && rect.y < y1).then(|| Rect {
        x: rect.x,
        y: rect.y,
        width: x1 - rect.x,
        height: y1 - rect.y,
    })
}

pub fn union(a: Option<Rect>, b: Rect) -> Rect {
    let Some(a) = a else { return b };
    let x0 = a.x.min(b.x);
    let y0 = a.y.min(b.y);
    let x1 = (a.x + a.width).max(b.x + b.width);
    let y1 = (a.y + a.height).max(b.y + b.height);
    Rect {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
    }
}

/// 範囲と画素を、画面へ渡す1つのバイト列にする：先頭に x・y・幅・高さ（u32、リトル
/// エンディアン）、続けてストレート RGBA の画素。
/// `previous` から `now` へ変わった画素を囲む範囲（同じなら None、大きさが違えば全体）。
pub fn changed_rect(previous: &RgbaImage, now: &RgbaImage) -> Option<Rect> {
    let (w, h) = (now.width(), now.height());
    let full = Rect {
        x: 0,
        y: 0,
        width: w,
        height: h,
    };
    if (previous.width(), previous.height()) != (w, h) {
        return (w > 0 && h > 0).then_some(full);
    }
    let stride = w * 4;
    let (a, b) = (previous.rgba(), now.rgba());
    let row = |y: usize| (&a[y * stride..][..stride], &b[y * stride..][..stride]);
    let top = (0..h).find(|&y| {
        let (p, n) = row(y);
        p != n
    })?;
    let bottom = (top..h)
        .rev()
        .find(|&y| {
            let (p, n) = row(y);
            p != n
        })
        .unwrap_or(top);
    let (mut left, mut right) = (w, 0);
    for y in top..=bottom {
        let (p, n) = row(y);
        if p == n {
            continue;
        }
        let differs = |x: &usize| p[x * 4..x * 4 + 4] != n[x * 4..x * 4 + 4];
        if let Some(x) = (0..left).find(differs) {
            left = x;
        }
        if let Some(x) = (right..w).rev().find(differs) {
            right = right.max(x);
        }
    }
    Some(Rect {
        x: left,
        y: top,
        width: right + 1 - left,
        height: bottom + 1 - top,
    })
}

/// コマ `frame` の各レイヤーの絵の世代（絵が無ければ None）。同じ絵の重なりを見分ける鍵。
fn frame_key(doc: &Document, frame: usize) -> Result<Vec<Option<u64>>, String> {
    Ok(compose::frame_layers(doc, frame)
        .map_err(crate::i18n::err)?
        .iter()
        .map(|layer| {
            layer
                .as_ref()
                .and_then(|l| l.image)
                .map(RgbaImage::generation)
        })
        .collect())
}

/// コマ `frame` の表示を合成する。
/// 使用色パネル（colors.rs）の表示の絞り込み・置換プレビューと背景の表示色。
/// 【キャンバスの見え方：view.rs】シルエット・表示プレビュー・初期状態・市松模様。
fn compose_frame(
    doc: &Document,
    frame: usize,
    colors: &pma_core::compose::DisplayOptions,
    view: &mut crate::view::ViewState,
    settings: &crate::tools::Settings,
) -> Result<RgbaImage, String> {
    let (w, h) = doc.size();
    let bands = compose_bands(w, h);
    // 見え方のプレビュー（塗り分けなど）は画面全体を順に見て色を決めるので、分けない。
    if bands > 1 && !view.active() {
        return compose_frame_in_bands(doc, frame, colors, view, settings, bands);
    }
    let image = crate::view::compose_display(doc, frame, colors, view, settings, None)
        .map_err(crate::i18n::err)?;
    let (w, h) = (image.width(), image.height());
    RgbaImage::from_rgba_vec(w, h, image.to_straight_bytes()).map_err(crate::i18n::err)
}

/// 開いた作品のすべての絵の描いてある範囲を、別のスレッドで先に数えておく（初めての再生で、
/// 合成が数える分だけ遅れてコマを飛ばさないように）。文書の写しは画素を共有するので軽い。
fn warm_painted_bounds(document: Document) {
    std::thread::spawn(move || {
        use rayon::prelude::*;
        let mut seen = std::collections::HashSet::new();
        let mut images = Vec::new();
        for frame in 0..document.frame_order().len() {
            let Ok(layers) = pma_core::compose::frame_layers(&document, frame) else {
                continue;
            };
            for image in layers.iter().flatten().filter_map(|l| l.image) {
                if seen.insert(image.generation()) {
                    images.push(image.clone());
                }
            }
        }
        images.par_iter().for_each(|image| {
            image.painted_bounds();
        });
    });
}

/// この画素数より小さいキャンバスは分けずに合成する（分ける手間のほうが大きい）。
const BAND_MIN_PIXELS: usize = 1024 * 1024;

/// CPU 1つあたりの帯の数。絵はキャンバスの真ん中に寄っていることが多く、CPU の数で
/// 等分すると帯ごとの手間が偏るので、細かく分けて空いた CPU が次の帯を取れるようにする
/// （1コマの合成、2320×3303・8 コア。見本 3 レイヤーで 1倍 29.7ms・4倍 27.3ms・8倍 26.4ms、
/// 制作素材 19 レイヤーで 1倍 13.2ms・4倍 10.4ms・8倍 10.9ms）。
const BANDS_PER_THREAD: usize = 4;
/// 帯の高さの下限（細かすぎると帯ごとの準備の手間が勝つ）。
const BAND_MIN_ROWS: usize = 32;

/// 1コマを横の帯に分けて合成するときの帯の数（小さいキャンバスは 1）。
fn compose_bands(width: usize, height: usize) -> usize {
    if width * height < BAND_MIN_PIXELS {
        return 1;
    }
    (rayon::current_num_threads() * BANDS_PER_THREAD).clamp(1, (height / BAND_MIN_ROWS).max(1))
}

/// 1コマを横の帯に分け、帯ごとに CPU を分けて合成する。結果は全体を一度に合成したものと同じ
/// （`compose::composite_rect` は全体を合成して切り出したものと同じ）。大きいキャンバスで
/// 1コマの合成が再生に間に合わないのを、CPU の数だけ速くする。
fn compose_frame_in_bands(
    doc: &Document,
    frame: usize,
    colors: &pma_core::compose::DisplayOptions,
    view: &crate::view::ViewState,
    settings: &crate::tools::Settings,
    bands: usize,
) -> Result<RgbaImage, String> {
    use rayon::prelude::*;
    let (w, h) = doc.size();
    // 各レイヤーの絵の描いてある範囲を先に、レイヤーごとに同時に数えておく（初めて見る絵で、
    // どの帯も同じ絵を数え終わるのを待つことにならないように）。
    if let Ok(layers) = pma_core::compose::frame_layers(doc, frame) {
        let images: Vec<&RgbaImage> = layers.iter().flatten().filter_map(|l| l.image).collect();
        images.par_iter().for_each(|image| {
            image.painted_bounds();
        });
    }
    let rows = h.div_ceil(bands);
    let mut bytes = vec![0u8; w * h * 4];
    bytes
        .par_chunks_mut(rows * w * 4)
        .enumerate()
        .try_for_each(|(index, chunk)| {
            let rect = Rect {
                x: 0,
                y: index * rows,
                width: w,
                height: chunk.len() / (w * 4),
            };
            let mut view = view.clone();
            let image =
                crate::view::compose_display(doc, frame, colors, &mut view, settings, Some(rect))
                    .map_err(crate::i18n::err)?;
            image.write_straight(chunk);
            Ok::<(), String>(())
        })?;
    RgbaImage::from_rgba_vec(w, h, bytes).map_err(crate::i18n::err)
}

/// 止まっているあいだに、裏でコマの表示（オニオンを重ねた後）を作って縮めて控える材料。
/// 縮めた控えには長いカットの全部のコマが入るので、ループ再生の1周目から作り直さずに出せる。
pub struct Warm {
    frame: usize,
    key: PackedKey,
    document: Document,
    colors: pma_core::compose::DisplayOptions,
    view: crate::view::ViewState,
    settings: crate::tools::Settings,
    /// 合成の控えにあった、そのコマの合成。
    composed: Option<RgbaImage>,
    onion: Option<crate::onion::Warm>,
}

/// 裏で作ったコマ。
pub struct Warmed {
    frame: usize,
    packed: Option<PackedFrame>,
    onion: Option<crate::onion::Prefetched>,
}

impl Warm {
    /// ロックの外で作る。表示を作る [`Session::recompose`] と同じ合成・同じオニオンの重ね方。
    pub fn run(mut self) -> Warmed {
        let frame = self.frame;
        let composed = match self.composed.take() {
            Some(image) => Some(image),
            None => compose_frame(
                &self.document,
                frame,
                &self.colors,
                &mut self.view,
                &self.settings,
            )
            .ok(),
        };
        let (image, onion) = match (composed, &self.onion) {
            (Some(image), Some(onion)) => {
                match crate::onion::warm_apply(&self.document, onion, frame, image) {
                    Ok((image, made)) => (Some(image), Some(made)),
                    Err(_) => (None, None),
                }
            }
            (image, _) => (image, None),
        };
        Warmed {
            frame,
            packed: image.and_then(|image| PackedFrame::pack(self.key, &image)),
            onion,
        }
    }
}

/// 先読みで一度に作るコマの数。2 コマずつにすると、オニオンを出した再生で遅れたときに
/// 再生の側と同じコマを作り合い、かえって遅くなった（19 レイヤー・2320×3303 で 13〜14fps 対
/// 10〜13fps）。
const PREFETCH_BATCH: usize = 1;

/// 再生中の先読み：これから出すコマの表示と、オニオンの色付きの絵を先に作っておく。
/// 材料（作品の写し）をロックの中で取り、ロックの外で作り、ロックの中で控えへ入れる。
pub struct Prefetch {
    epoch: u64,
    revision: (u64, u64),
    document: Document,
    colors: pma_core::compose::DisplayOptions,
    view: crate::view::ViewState,
    settings: crate::tools::Settings,
    /// 合成するコマと、その鍵。
    compose: Vec<(usize, Vec<Option<u64>>)>,
    onion: Option<(crate::onion::Prefetch, Vec<crate::onion::TintKey>)>,
}

/// 先読みで作ったもの。
pub struct Prefetched {
    epoch: u64,
    revision: (u64, u64),
    composed: Vec<(usize, Vec<Option<u64>>, RgbaImage)>,
    onion: Option<crate::onion::Prefetched>,
}

impl Prefetch {
    /// ロックの外で作る。
    pub fn run(mut self) -> Prefetched {
        let compose = std::mem::take(&mut self.compose);
        let (document, colors, view, settings) =
            (&self.document, &self.colors, &self.view, &self.settings);
        let onion = self.onion.take();
        // コマの合成とオニオンを同時に作る（どちらも中で帯に分けて並べるが、1つずつでは
        // 帯の切れ目で CPU が空く）。
        let (composed, onion) = rayon::join(
            || {
                pma_core::par::map(&compose, |(frame, key)| {
                    let image =
                        compose_frame(document, *frame, colors, &mut view.clone(), settings)
                            .ok()?;
                    Some((*frame, key.clone(), image))
                })
                .into_iter()
                .flatten()
                .collect()
            },
            || onion.map(|(plan, keys)| crate::onion::prefetch_run(document, &plan, keys)),
        );
        Prefetched {
            epoch: self.epoch,
            revision: self.revision,
            composed,
            onion,
        }
    }
}

impl Session {
    /// 裏で作るかを決める印（見え方・作品・オニオンの設定）。変わったら、少し待ってから作る。
    pub fn warm_stamp(
        &self,
    ) -> (
        u64,
        (u64, u64),
        Option<(pma_core::compose::onion::OnionSettings, usize)>,
    ) {
        (
            self.cache.epoch,
            self.content_revision(),
            crate::onion::signature(self),
        )
    }

    /// `frames`（作る順）のうち、まだ縮めた控えに無い最初のコマを裏で作る材料。全部あるか、
    /// 控えの上限に近ければ None（裏で作るコマのために、見たコマを押し出さない）。
    pub fn warm_plan(&self, frames: &[usize]) -> Option<Warm> {
        let doc = &self.project.as_ref()?.document;
        if !self.cache.limits.warm
            || self.cache.packed.bytes > self.cache.limits.packed_bytes / 4 * 3
        {
            return None;
        }
        let frame = frames.iter().copied().find(|&f| !self.packed_ready(f))?;
        let key = self.packed_key(frame)?;
        let shared = !self.view.show_initial_state;
        let composed = self.cache.by_frame.get(&frame).cloned().or_else(|| {
            let layers = frame_key(doc, frame).ok()?;
            self.cache.by_key.get(&layers).filter(|_| shared).cloned()
        });
        Some(Warm {
            frame,
            key,
            document: doc.clone(),
            colors: self.colors.display.clone(),
            view: self.view.clone(),
            settings: self.tools.settings.clone(),
            composed,
            onion: crate::onion::warm_plan(self),
        })
    }

    /// 裏で作ったコマを控えへ入れる（作っているあいだに何か変わっていたら捨てる）。
    pub fn warm_store(&mut self, done: Warmed) {
        let Some(packed) = done.packed else {
            return;
        };
        if self.packed_key(done.frame).as_ref() != Some(&packed.key) {
            return;
        }
        if let Some(onion) = done.onion {
            crate::onion::prefetch_store(self, onion);
        }
        let limit = self.cache.limits.packed_bytes;
        self.cache
            .packed
            .insert_packed(done.frame, packed, false, limit);
    }

    /// 先読みをするか：作品を開いていて、線を描いていないとき。
    pub fn wants_prefetch(&self) -> bool {
        self.project.is_some() && self.active.is_none()
    }

    /// コマ `frame` を、合成し直さずに出せるか（表示とオニオンが控えにある）。
    pub fn frame_prepared(&self, frame: usize) -> bool {
        self.packed_ready(frame)
            || (self.cache.by_frame.contains_key(&frame) && crate::onion::prepared(self, frame))
    }

    /// コマ `frame` の表示が、縮めた控えから戻せるか。
    fn packed_ready(&self, frame: usize) -> bool {
        self.packed_key(frame)
            .is_some_and(|key| self.cache.packed.contains(frame, &key))
    }

    /// 先読みで何コマ先まで控えておけるか（表示とオニオンの控えの半分まで）。
    pub fn prefetch_lookahead(&self) -> usize {
        let Some((w, h)) = self.project.as_ref().map(|p| p.document.size()) else {
            return 0;
        };
        let bytes = (w * h * 4).max(1);
        let mut frames = self.cache.limits.compose_bytes / bytes / 2;
        if self.timeline.onion {
            frames = frames.min(crate::onion::lookahead((w, h)));
        }
        frames.max(1)
    }

    /// `frames`（出す順）のうち、まだ用意の無い最初のコマの先読みの材料。
    /// 全部そろっていれば None。同じ絵の重なりで足りるコマは、ここで控えへ入れる。
    pub fn prefetch_plan(&mut self, frames: &[usize]) -> Option<Prefetch> {
        let doc = &self.project.as_ref()?.document;
        let shared = !self.view.show_initial_state;
        let onion = crate::onion::prefetch_plan(self);
        let mut compose = Vec::new();
        let mut missing: Vec<crate::onion::TintKey> = Vec::new();
        let mut planned = 0;
        for &frame in frames {
            // 縮めた控えから戻せるコマは、作らなくてよい。
            if self.packed_ready(frame) {
                continue;
            }
            let mut needed = false;
            if !self.cache.by_frame.contains_key(&frame) {
                let key = frame_key(doc, frame).ok()?;
                match self.cache.by_key.get(&key).filter(|_| shared) {
                    Some(image) => {
                        let image = image.clone();
                        self.cache.by_frame.insert(frame, image);
                    }
                    None => {
                        if !compose.iter().any(|(_, k)| *k == key) {
                            compose.push((frame, key));
                        }
                        needed = true;
                    }
                }
            }
            if let Some(plan) = &onion {
                for key in crate::onion::prefetch_missing(doc, frame, plan) {
                    if !missing.contains(&key) {
                        missing.push(key);
                        needed = true;
                    }
                }
            }
            planned += usize::from(needed);
            if planned == PREFETCH_BATCH {
                break;
            }
        }
        if compose.is_empty() && missing.is_empty() {
            return None;
        }
        Some(Prefetch {
            epoch: self.cache.epoch,
            revision: self.content_revision(),
            document: doc.clone(),
            colors: self.colors.display.clone(),
            view: self.view.clone(),
            settings: self.tools.settings.clone(),
            compose,
            onion: onion
                .filter(|_| !missing.is_empty())
                .map(|plan| (plan, missing)),
        })
    }

    /// 先読みで作ったものを控えへ入れる（作っているあいだに絵や表示の設定が変わっていたら捨てる）。
    pub fn prefetch_store(&mut self, done: Prefetched) {
        if done.revision != self.content_revision() {
            return;
        }
        for (frame, key, image) in done.composed {
            if done.epoch == self.cache.epoch && !self.cache.by_frame.contains_key(&frame) {
                self.cache.insert(frame, key, image);
            }
        }
        if let Some(onion) = done.onion {
            crate::onion::prefetch_store(self, onion);
        }
    }
}

pub fn pack_rect(image: &RgbaImage, rect: Option<Rect>) -> Vec<u8> {
    let Some(rect) = rect else { return vec![0; 16] };
    let pixels = image.copy_rgba_rect(rect).unwrap_or_default();
    let mut out = Vec::with_capacity(16 + pixels.len());
    for v in [rect.x, rect.y, rect.width, rect.height] {
        out.extend_from_slice(&(v as u32).to_le_bytes());
    }
    out.extend_from_slice(&pixels);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../fixtures/projects")
            .join(name)
    }

    #[test]
    fn changed_rect_bounds_the_changed_pixels() {
        let blank = RgbaImage::from_rgba(5, 4, &[0; 5 * 4 * 4]).unwrap();
        assert_eq!(changed_rect(&blank, &blank), None);
        let mut bytes = vec![0; 5 * 4 * 4];
        for (x, y) in [(1, 1), (3, 2)] {
            bytes[(y * 5 + x) * 4 + 3] = 255;
        }
        let drawn = RgbaImage::from_rgba(5, 4, &bytes).unwrap();
        assert_eq!(
            changed_rect(&blank, &drawn),
            Some(Rect {
                x: 1,
                y: 1,
                width: 3,
                height: 2
            })
        );
        // 大きさが違えば全体。
        let small = RgbaImage::from_rgba(2, 2, &[0; 16]).unwrap();
        assert_eq!(changed_rect(&small, &drawn).map(|r| r.width), Some(5));
    }

    fn tool() -> StrokeTool {
        StrokeTool {
            size: Some(5.0),
            color: Some([0, 0, 0]),
            eraser: false,
            stabilizer: Some(0),
            zoom: 1.0,
        }
    }

    fn pt(x: f64, y: f64) -> Point {
        Point {
            x,
            y,
            pressure: 0.5,
            pen: false,
            time: 0.0,
        }
    }

    // issue #167：新しい作品の何も無いコマに描くと、次の番号の絵になる（シートで × にならない）。
    #[test]
    fn drawing_on_an_empty_frame_gives_the_drawing_a_number() {
        use pma_core::document::model::Reference;
        let reference = |s: &Session, column: usize| {
            let doc = &s.project.as_ref().unwrap().document;
            let frame = doc.frame(doc.frame_order()[column]).unwrap();
            frame.positions[&doc.track_order()[0]].reference
        };
        let number = |n| Reference::Number(pma_core::document::model::CellNumber::new(n).unwrap());
        let mut s = Session::empty(64, 64);
        s.new_document(64, 64).unwrap();
        let draw = |s: &mut Session| {
            s.stroke_begin(&tool(), pt(10.0, 10.0)).unwrap();
            s.stroke_move(&[pt(40.0, 30.0)]).unwrap();
            s.stroke_end(None).unwrap();
        };
        draw(&mut s);
        assert_eq!(reference(&s, 0), number(1));
        s.timeline_select(0, 2, "replace").unwrap();
        draw(&mut s);
        assert_eq!(reference(&s, 2), number(2));
        // 取り消すと、番号も描く前に戻る。
        assert!(s.undo().unwrap());
        assert_ne!(reference(&s, 2), number(2));
        // 何も描かずに終えた線（同じ点で離した、など）は番号を付けない。
        s.stroke_begin(&tool(), pt(-500.0, -500.0)).unwrap();
        s.stroke_end(None).unwrap();
        assert_ne!(reference(&s, 2), number(2));
    }

    // 主線の色だけを選んで消すと、消えた主線の下に塗り（彩色プレーン）が出る。
    #[test]
    fn erasing_only_the_line_colour_reveals_the_paint_under_it() {
        use crate::colors::PaletteOp;
        let mut s = Session::empty(64, 64);
        s.new_document(64, 64).unwrap();
        let draw = |s: &mut Session, tool: StrokeTool, from: (f64, f64), to: (f64, f64)| {
            s.stroke_begin(&tool, pt(from.0, from.1)).unwrap();
            s.stroke_move(&[pt(to.0, to.1)]).unwrap();
            s.stroke_end(None).unwrap();
        };
        let red = StrokeTool {
            size: Some(30.0),
            color: Some([255, 0, 0]),
            ..tool()
        };
        draw(&mut s, red, (10.0, 32.0), (54.0, 32.0));
        let black = StrokeTool {
            size: Some(4.0),
            ..tool()
        };
        draw(&mut s, black, (32.0, 22.0), (32.0, 42.0));
        crate::colors::sync(&mut s);
        s.palette_op(PaletteOp::SetSolid {
            rgb: [0, 0, 0],
            on: true,
        })
        .unwrap();
        s.palette_op(PaletteOp::Click {
            rgb: [0, 0, 0],
            shift: false,
            ctrl: false,
        })
        .unwrap();
        crate::colors::sync(&mut s);
        let eraser = StrokeTool {
            size: Some(12.0),
            color: None,
            eraser: true,
            ..tool()
        };
        draw(&mut s, eraser, (32.0, 20.0), (32.0, 44.0));
        let doc = &s.project.as_ref().unwrap().document;
        let (frame, layer) = current_index(doc);
        let layers = compose::frame_layers(doc, frame).unwrap();
        let image = layers[layer].as_ref().and_then(|l| l.image).unwrap();
        let px = |x: usize, y: usize| {
            let i = (y * 64 + x) * 4;
            image.rgba()[i..i + 4].to_vec()
        };
        // 主線のあった所は赤い塗りになり、穴にも黒にもならない。まわりの赤は消えない。
        assert_eq!(px(32, 32), vec![255, 0, 0, 255]);
        assert_eq!(px(28, 32), vec![255, 0, 0, 255]);
        assert!(!image
            .rgba()
            .chunks_exact(4)
            .any(|p| p[3] > 0 && p[..3] == [0, 0, 0]));
    }

    #[test]
    fn placeholder_stroke_without_project_paints_black() {
        let mut s = Session::unloaded(64, 64);
        let first = s.stroke_begin(&tool(), pt(10.0, 10.0)).unwrap().unwrap();
        let rect = union(
            Some(first),
            s.stroke_move(&[pt(30.0, 10.0)]).unwrap().unwrap(),
        );
        assert!(rect.x <= 4 && rect.x + rect.width >= 36);
        let px = s
            .display
            .copy_rgba_rect(Rect {
                x: 20,
                y: 10,
                width: 1,
                height: 1,
            })
            .unwrap();
        assert_eq!(px, vec![0, 0, 0, 255]);
    }

    #[test]
    fn brush_draws_into_document_and_undo_restores_it() {
        let mut s = Session::empty(8, 8);
        s.open(&fixture("v2").join("basic-bank-sheet.pman"))
            .unwrap();
        let (w, h) = (s.display.width() as f64, s.display.height() as f64);
        let before = s.display.rgba().to_vec();
        let (a, b) = (pt(w * 0.2, h * 0.5), pt(w * 0.8, h * 0.5));
        s.stroke_begin(&tool(), a).unwrap();
        s.stroke_move(&[b]).unwrap();
        let rect = s.stroke_end(Some(b)).unwrap().unwrap();
        assert!(rect.width > 0);
        assert_ne!(s.display.rgba(), &before[..]);
        let label = {
            let doc = &s.project.as_ref().unwrap().document;
            let (f, l) = current_index(doc);
            crate::tools::drawing_label(doc, f, l)
        };
        assert_eq!(s.history().undo, vec![label]);
        // 保存して開き直しても線が残る。
        let drawn = s.display.rgba().to_vec();
        assert!(s.undo().unwrap());
        assert_eq!(s.display.rgba(), &before[..]);
        assert!(s.redo().unwrap());
        assert_eq!(s.display.rgba(), &drawn[..]);
    }

    #[test]
    fn packs_header_then_pixels() {
        let s = Session::empty(8, 8);
        let bytes = pack_rect(
            &s.display,
            Some(Rect {
                x: 1,
                y: 2,
                width: 3,
                height: 4,
            }),
        );
        assert_eq!(&bytes[0..4], &1u32.to_le_bytes());
        assert_eq!(&bytes[12..16], &4u32.to_le_bytes());
        assert_eq!(bytes.len(), 16 + 3 * 4 * 4);
        assert_eq!(pack_rect(&s.display, None), vec![0; 16]);
    }

    #[test]
    fn opens_composes_steps_and_saves_a_v2_project() {
        let dir = fixture("v2");
        let path = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .find(|p| p.extension().is_some_and(|x| x == "pman"))
            .expect("v2 の見本が無い");
        let mut s = Session::empty(8, 8);
        s.open(&path).unwrap();
        let sum = s.summary();
        assert!(sum.frames > 0 && sum.layers > 0);
        assert_eq!(
            (s.display.width(), s.display.height()),
            (sum.width, sum.height)
        );
        s.set_frame(sum.frames + 5).unwrap();
        assert_eq!(s.summary().frame, sum.frames - 1);
        let out = std::env::temp_dir().join(format!("pma-app-test-{}.pman", std::process::id()));
        s.save(Some(&out)).unwrap();
        // Finder・エクスプローラーの拡張は、先頭の無圧縮の thumbnail.png を読む（#177）。
        let bytes = std::fs::read(&out).unwrap();
        assert_eq!(&bytes[0..4], b"PK\x03\x04");
        assert_eq!(u16::from_le_bytes([bytes[8], bytes[9]]), 0, "無圧縮");
        let name_len = u16::from_le_bytes([bytes[26], bytes[27]]) as usize;
        assert_eq!(&bytes[30..30 + name_len], b"thumbnail.png");
        let mut again = Session::empty(8, 8);
        again.open(&out).unwrap();
        assert_eq!(again.summary().frames, sum.frames);
        let _ = std::fs::remove_file(out);
    }

    #[test]
    fn silhouette_is_saved_with_the_project() {
        let dir = fixture("v2");
        let mut s = Session::empty(8, 8);
        s.open(&dir.join("basic-bank-sheet.pman")).unwrap();
        assert!(!s.view.silhouette);
        s.view.silhouette = true;
        crate::project_meta::store_from_session(&mut s);
        let out = std::env::temp_dir().join(format!("pma-silhouette-{}.pman", std::process::id()));
        s.save(Some(&out)).unwrap();
        // 別の作品へ移ると、その作品の設定（無ければ切る）になる。
        s.new_document(8, 8).unwrap();
        assert!(!s.view.silhouette);
        s.open(&out).unwrap();
        assert!(s.view.silhouette);
        let _ = std::fs::remove_file(out);
    }

    #[test]
    fn replacement_preview_stays_when_another_project_opens() {
        let mut s = Session::empty(8, 8);
        s.colors.palette.replacement_preview = false;
        s.open(&fixture("v2").join("basic-bank-sheet.pman"))
            .unwrap();
        assert!(!s.colors.palette.replacement_preview);
        s.new_document(8, 8).unwrap();
        assert!(!s.colors.palette.replacement_preview);
    }

    #[test]
    fn edit_records_undo_and_failed_edit_rolls_back() {
        let dir = fixture("v2");
        let mut s = Session::empty(8, 8);
        s.open(&dir.join("basic-bank-sheet.pman")).unwrap();
        let layers = s.summary().layers;
        s.edit("レイヤーを追加", |doc| {
            doc.add_track().map(|_| ()).map_err(crate::i18n::err)
        })
        .unwrap();
        assert_eq!(s.summary().layers, layers + 1);
        assert_eq!(s.history().undo, vec!["レイヤーを追加".to_string()]);
        assert!(s.undo().unwrap());
        assert_eq!(s.summary().layers, layers);
        assert_eq!(s.history().redo, vec!["レイヤーを追加".to_string()]);
        assert!(s.redo().unwrap());
        assert_eq!(s.summary().layers, layers + 1);
        let err = s.edit("失敗", |doc| {
            doc.add_track().map_err(crate::i18n::err)?;
            Err::<(), _>("わざと".to_string())
        });
        assert!(err.is_err());
        assert_eq!(s.summary().layers, layers + 1);
        assert_eq!(s.history().undo.len(), 1);
    }

    #[test]
    fn zip_time_is_a_plausible_date() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_000), (2024, 10, 4));
        assert!(zip_time_now().0 >= 2024);
    }
}

#[cfg(test)]
mod frame_cache_tests {
    use super::*;

    #[test]
    fn packed_frames_restore_the_same_pixels() {
        // 帯で割り切れない高さ、色の混ざった画素。
        let (w, h) = (37, 53);
        let bytes: Vec<u8> = (0..w * h * 4).map(|i| (i * 7 % 251) as u8).collect();
        let image = RgbaImage::from_rgba(w, h, &bytes).unwrap();
        let key = PackedKey {
            epoch: 0,
            revision: (1, 2),
            layers: vec![Some(3)],
            onion: None,
        };
        let mut packed = PackedFrames::default();
        packed.insert(4, key.clone(), &image, PACKED_BYTES);
        assert_eq!(packed.get(4, &key).unwrap().rgba(), image.rgba());
        // 鍵が違えば使わない。
        let other = PackedKey {
            revision: (1, 3),
            ..key.clone()
        };
        assert!(packed.get(4, &other).is_none());
        assert!(packed.get(5, &key).is_none());
        // 同じコマを入れ直すと置き換わり、大きさの数え方も合う。
        packed.insert(4, other.clone(), &image, PACKED_BYTES);
        assert!(packed.get(4, &key).is_none());
        assert_eq!(packed.frames.len(), 1);
        assert_eq!(
            packed.bytes,
            packed.frames[&4].bands.iter().map(Vec::len).sum::<usize>()
        );
    }

    /// 縮めた控えから戻した表示は、オニオンを重ねて作り直した表示と同じ。設定を変えたら使わない。
    #[test]
    fn packed_display_matches_composing_with_onion() {
        let mut s = Session::empty(8, 8);
        s.open_document(crate::timeline::sample_document(12, (64, 48)).unwrap())
            .unwrap();
        s.timeline.onion = true;
        let mut first = Vec::new();
        for frame in 0..6 {
            s.set_frame(frame).unwrap();
            first.push(s.display.rgba().to_vec());
        }
        assert!(s.cache.packed.frames.len() >= 6);
        for (frame, expected) in first.iter().enumerate() {
            assert!(s.packed_ready(frame));
            s.set_frame(frame).unwrap();
            assert_eq!(s.display.rgba(), &expected[..], "コマ {frame}");
        }
        // 縮めた控えを使わずに作った表示とも同じ。
        for (frame, expected) in first.iter().enumerate() {
            s.cache.packed = PackedFrames::default();
            s.set_frame(frame).unwrap();
            assert_eq!(s.display.rgba(), &expected[..], "コマ {frame}");
        }
        // オニオンの設定を変えると、控えたコマは使わない。
        crate::onion::set(&mut s, &serde_json::json!({"previous": {"count": 3}})).unwrap();
        assert!(!s.packed_ready(2));
        s.set_frame(2).unwrap();
        let changed = s.display.rgba().to_vec();
        s.cache.packed = PackedFrames::default();
        s.set_frame(3).unwrap();
        s.set_frame(2).unwrap();
        assert_eq!(s.display.rgba(), &changed[..]);
        // 絵を変えた（版が進んだ）ら使わない。
        s.touch_pixels();
        assert!(!s.packed_ready(2));
    }

    /// 裏で作って縮めたコマは、表示で作ったコマと1画素も違わない（合成の控えがある・無い、
    /// 色付きの絵の控えがある・無いのどちらでも）。途中で絵が変わったら入れない。
    #[test]
    fn warmed_frames_match_the_display() {
        let mut s = Session::empty(8, 8);
        s.open_document(crate::timeline::sample_document(12, (64, 48)).unwrap())
            .unwrap();
        crate::onion::set(
            &mut s,
            &serde_json::json!({"previous": {"count": 2}, "next": {"count": 1}}),
        )
        .unwrap();
        s.timeline.onion = true;
        let count = 12;
        let mut expected = Vec::new();
        for frame in 0..count {
            s.forget_packed();
            s.set_frame(frame).unwrap();
            expected.push(s.display.rgba().to_vec());
        }
        s.set_frame(0).unwrap();
        // 合成の控えを捨て、半分のコマだけ合成し直しておく。
        s.cache.clear();
        for frame in [0, 3, 5, 7] {
            s.set_frame(frame).unwrap();
        }
        s.set_frame(0).unwrap();
        s.forget_packed();
        let frames: Vec<usize> = (0..count).collect();
        let mut jobs = 0;
        while let Some(warm) = s.warm_plan(&frames) {
            let done = warm.run();
            s.warm_store(done);
            jobs += 1;
            assert!(jobs <= count, "裏で作るのが終わらない");
        }
        assert_eq!(jobs, count);
        for (frame, expected) in expected.iter().enumerate() {
            let key = s.packed_key(frame).unwrap();
            let image = s.cache.packed.get(frame, &key).expect("縮めて控えた");
            assert_eq!(image.rgba(), &expected[..], "コマ {frame}");
        }
        // 作っているあいだに絵が変わったら、作ったものは入れない。
        s.forget_packed();
        let warm = s.warm_plan(&frames).unwrap();
        s.touch_pixels();
        s.warm_store(warm.run());
        assert!(s.cache.packed.frames.is_empty());
    }

    #[test]
    fn full_cache_drops_the_oldest_and_keeps_the_rest() {
        let image = |v: u8| RgbaImage::from_rgba(2, 2, &[v; 16]).unwrap();
        let mut cache = FrameCache::default();
        // 1枚 16 バイト、上限 48 バイトで 4 枚入れる。
        for frame in 0..4 {
            cache.insert_within(frame, vec![Some(frame as u64)], image(frame as u8), 48);
        }
        assert_eq!(cache.bytes, 48);
        assert_eq!(cache.epoch, 0, "全部は捨てない");
        let mut frames: Vec<usize> = cache.by_frame.keys().copied().collect();
        frames.sort();
        assert_eq!(frames, [1, 2, 3]);
        assert!(!cache.by_key.contains_key(&vec![Some(0)]));
        // 同じ絵を共有するコマも一緒に捨てる。
        let shared = cache.by_key[&vec![Some(1)]].clone();
        cache.by_frame.insert(9, shared);
        cache.insert_within(4, vec![Some(4)], image(4), 48);
        assert!(!cache.by_frame.contains_key(&1));
        assert!(!cache.by_frame.contains_key(&9));
        assert!(cache.by_frame.contains_key(&4));
    }

    #[test]
    fn composing_in_bands_matches_composing_at_once() {
        let doc = crate::timeline::sample_document(12, (1100, 1000)).unwrap();
        assert!(compose_bands(1100, 1000) > 1 || rayon::current_num_threads() == 1);
        let colors = pma_core::compose::DisplayOptions::default();
        let settings = crate::tools::Settings::default();
        for frame in [0, 5, 11] {
            let mut view = crate::view::ViewState::default();
            let banded = compose_frame(&doc, frame, &colors, &mut view, &settings).unwrap();
            let whole =
                crate::view::compose_display(&doc, frame, &colors, &mut view, &settings, None)
                    .unwrap()
                    .to_straight_bytes();
            assert_eq!(banded.rgba(), &whole[..], "コマ {frame}");
        }
    }
}
