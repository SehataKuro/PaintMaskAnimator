//! タイムラインのパネル（Qt の `paintmaskanimator/timeline.py` と
//! `main_window_timeline_ops.py` の移植）。
//!
//! 文書（`pma_core::document::Document`）から画面に出す値（行・区間・印・選択・現在コマ）を
//! 組み立て、画面の操作を既存の文書の命令へ渡す。Python だけにあった判断は
//! `pma_core::document::timeline_panel` に移してあり、ここは値の受け渡しだけにする。
//!
//! 文書と履歴は `Session`（session.rs）の作品のものを使う。ここが持つのは画面の状態
//! （`TimelineUi`：表示の種類・fps・再生範囲・選択・控えたセル・再生の時計）だけ。
//! 編集は `Session::edit_with` を通し、Qt のヒストリーパネルと同じ名前で履歴に積む。
//!
//! 再生は Rust の別スレッドがコマを進め、`document-changed` の事件（`playhead` 付き）で
//! 画面へ知らせる（#107：再生中も再生ヘッドとキャンバスが動く）。

use crate::i18n;
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use pma_core::document::commands::TrackProperty;
use pma_core::document::model::{Cell, CellNumber, Document, Position, Reference};
use pma_core::document::timeline_panel::{self, InbetweenError};
use pma_core::image::{Rect, RgbaImage};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::session::{current_index, Changed, Session, Shared};
use crate::with_session;

/// シート（タイムシートの絵番号を保持）か、連番（番号順に並べる）か。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Sheet,
    Sequence,
}

/// 控えたセル（コピー・切り取り）。絵・番号・露出ごと持つ。
#[derive(Clone, Debug)]
struct Clip {
    cell: Cell,
    number: CellNumber,
    length: usize,
}

/// 再生の時計（Python の _playback_started_at と _playback_emitted_steps）。
#[derive(Clone, Copy, Debug)]
struct PlayClock {
    generation: u64,
    started: Instant,
    emitted: u64,
}

/// タイムラインの画面の状態。文書と履歴は Session の作品が持つ。
/// 表示の設定（拡大率・サムネイルの開閉）は画面が持つ。
pub struct TimelineUi {
    pub mode: Mode,
    pub fps: u32,
    /// 再生範囲の先頭と終わり（未満）。終わりが None なら最後のコマまで。
    pub range_start: usize,
    pub range_end: Option<usize>,
    pub playing: bool,
    /// 再生中にタイムラインを追いかけるか（#107 の環境設定。既定 ON）。
    pub follow_playback: bool,
    /// オニオンスキンの ON／OFF（キャンバスがまだオニオンを描かないので、状態だけ持つ）。
    pub onion: bool,
    /// 選んだセル（レイヤー番号, 表示の列）。連番表示の列は番号 - 1。
    pub selection: BTreeSet<(usize, usize)>,
    /// Shift で範囲を選ぶときの起点。
    anchor: Option<(usize, usize)>,
    clock: PlayClock,
    clipboard: Option<Clip>,
}

/// 編集に失敗したときに戻す、選択と控えたセル。
pub struct UiSnapshot {
    selection: BTreeSet<(usize, usize)>,
    anchor: Option<(usize, usize)>,
    clipboard: Option<Clip>,
}

impl Default for TimelineUi {
    fn default() -> Self {
        Self {
            mode: Mode::Sheet,
            fps: 24,
            range_start: 0,
            range_end: None,
            playing: false,
            follow_playback: true,
            onion: false,
            selection: BTreeSet::new(),
            anchor: None,
            clock: PlayClock {
                generation: 0,
                started: Instant::now(),
                emitted: 0,
            },
            clipboard: None,
        }
    }
}

impl TimelineUi {
    /// 作品を開き直したとき：fps と追従の設定だけ残す。再生中なら止める（世代を進める）。
    pub fn reset(&mut self) {
        let generation = self.clock.generation + 1;
        *self = Self {
            fps: self.fps,
            follow_playback: self.follow_playback,
            ..Self::default()
        };
        self.clock.generation = generation;
    }

    pub fn save(&self) -> UiSnapshot {
        UiSnapshot {
            selection: self.selection.clone(),
            anchor: self.anchor,
            clipboard: self.clipboard.clone(),
        }
    }

    pub fn restore(&mut self, snapshot: UiSnapshot) {
        self.selection = snapshot.selection;
        self.anchor = snapshot.anchor;
        self.clipboard = snapshot.clipboard;
    }
}

// ---------------------------------------------------------------------------
// 画面へ渡す値
// ---------------------------------------------------------------------------

/// 一つの区間（Qt の TimelineCellDelegate が描く帯一本）。
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SpanView {
    /// 表示の列の先頭（シートはコマ、連番は番号 - 1）。
    pub start: usize,
    pub length: usize,
    /// `cell`（絵）・`blank`（空キー ○）・`sequence_blank`（連番の空き番号）。
    pub kind: &'static str,
    /// 番号の箱の文字（セル名か番号）。
    pub label: String,
    /// 絵の番号（サムネイルを引くのに使う）。
    pub number: Option<i64>,
    /// キーのコマ（サムネイルを引くのに使う）。連番のバンクだけの絵は None。
    pub column: Option<usize>,
    /// 原画の印（#24）。
    pub genga: bool,
    pub cell_name: Option<String>,
    /// 確定したトゥイーンの帯なら `forward` か `reverse`。
    pub tween: Option<&'static str>,
    /// 確定したトゥイーンの帯（伸縮・移動はさせない）。
    pub group: bool,
}

/// セルとセルの間の空き（データ上は未使用、画面では空セルとして見せる）。
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GapView {
    pub start: usize,
    pub length: usize,
    pub cross: bool,
}

/// 一つのレイヤーの行。
#[derive(Clone, Debug, Serialize)]
pub struct RowView {
    /// レイヤー番号（0 が一番下）。画面の行は上のレイヤーから並べる。
    pub layer: usize,
    pub name: String,
    pub visible: bool,
    pub opacity: f64,
    pub draft: bool,
    /// 主線プレーンを見せる（画面だけの設定。Session::timeline_view が入れる）。
    pub line_plane: bool,
    /// 彩色プレーンを見せる。
    pub paint_plane: bool,
    /// ソロ（画面だけの設定。Session::timeline_view が入れる）。
    pub solo: bool,
    /// ほかのレイヤーのソロのために、画面に出していない。
    pub soloed_out: bool,
    /// ラベルの色（0 は無し。Session::timeline_view が入れる）。
    pub label: u8,
    pub spans: Vec<SpanView>,
    pub gaps: Vec<GapView>,
    /// 「連番の番号を呼び出す」に並べる番号。
    pub numbers: Vec<i64>,
    /// 正規化で番号が変わる絵の数。
    pub normalize: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct TimelineView {
    pub loaded: bool,
    pub mode: Mode,
    /// 表示する列の数（シートはコマ数、連番は最大の番号）。
    pub frame_count: usize,
    /// シートのコマ数。
    pub sheet_frames: usize,
    /// 現在コマ（シートのコマ）。
    pub current: usize,
    /// 現在コマの表示の列（再生ヘッドの位置）。連番では選択レイヤーの番号 - 1（#108）。
    pub current_column: Option<usize>,
    pub active_layer: usize,
    pub fps: u32,
    pub playing: bool,
    pub follow_playback: bool,
    pub onion: bool,
    /// 表示する再生範囲（先頭, 終わり未満）。
    pub range: (usize, usize),
    /// 正規化で番号が変わる絵の数の合計（ボタンのバッジ）。
    pub normalize_pending: usize,
    pub clipboard: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    /// 上のレイヤーから。
    pub rows: Vec<RowView>,
    pub selection: Vec<(usize, usize)>,
    /// タイムラインの名前（兼用カットでは複数）。
    pub timelines: Vec<String>,
    /// 今のタイムラインの位置。
    pub active_timeline: usize,
}

/// 再生中に画面へ送る現在コマ。
#[derive(Clone, Debug, Serialize)]
pub struct Playhead {
    pub current: usize,
    pub column: Option<usize>,
    pub playing: bool,
}

fn position(doc: &Document, column: usize, layer: usize) -> Option<&Position> {
    let frame = doc.frame(*doc.frame_order().get(column)?)?;
    frame.positions.get(doc.track_order().get(layer)?)
}

fn cell_label(cell: Option<&Cell>, number: Option<CellNumber>) -> String {
    cell.and_then(|cell| cell.cell_name.clone())
        .or_else(|| number.map(|n| n.get().to_string()))
        .unwrap_or_default()
}

/// シート表示の一行（Qt の refresh のシートの分岐）。
pub fn sheet_row(doc: &Document, layer: usize) -> (Vec<SpanView>, Vec<GapView>) {
    let frames = doc.frame_order().len();
    let groups = doc.tween_groups(layer);
    let mut next_group = groups.iter().peekable();
    let mut spans = Vec::new();
    let mut column = 0;
    while column < frames {
        if let Some(group) = next_group.next_if(|group| group.start == column) {
            // 確定済みのトゥイーンは、区間全体を一つのセルとして見せる。
            let cell = doc.position_cell(column, layer);
            let number = position(doc, column, layer).and_then(Position::number);
            spans.push(SpanView {
                start: column,
                length: group.length,
                kind: "cell",
                label: cell_label(cell, number),
                number: number.map(CellNumber::get),
                column: Some(column),
                genga: cell.is_some_and(|cell| cell.is_genga),
                cell_name: cell.and_then(|cell| cell.cell_name.clone()),
                tween: Some(if group.reverse { "reverse" } else { "forward" }),
                group: true,
            });
            column += group.length;
            continue;
        }
        let Some((blank, start, length)) = doc.timeline_block_at(column, layer) else {
            column += 1;
            continue;
        };
        let mut end = start + length;
        let start = start.max(column);
        if let Some(group) = next_group.peek() {
            end = end.min(group.start);
        }
        let end = end.max(start + 1);
        let span = if blank {
            SpanView {
                start,
                length: end - start,
                kind: "blank",
                label: String::new(),
                number: None,
                column: Some(start),
                genga: false,
                cell_name: None,
                tween: None,
                group: false,
            }
        } else {
            let cell = doc.position_cell(start, layer);
            let number = position(doc, start, layer).and_then(Position::number);
            SpanView {
                start,
                length: end - start,
                kind: "cell",
                label: cell_label(cell, number),
                number: number.map(CellNumber::get),
                column: Some(start),
                genga: cell.is_some_and(|cell| cell.is_genga),
                cell_name: cell.and_then(|cell| cell.cell_name.clone()),
                tween: None,
                group: false,
            }
        };
        spans.push(span);
        column = end;
    }
    let gaps = doc
        .timeline_gaps(layer)
        .into_iter()
        .map(|gap| GapView {
            start: gap.start,
            length: gap.length,
            cross: gap.cross,
        })
        .collect();
    (spans, gaps)
}

/// 連番の表示で番号 `number` の列を見るコマ（すべてのレイヤーのその番号を重ねた仮のコマ）。
/// 番号の絵がどのレイヤーにも無ければ None。
fn sequence_view(doc: &mut Document, layer: usize, number: i64) -> Option<usize> {
    let number = pma_core::document::model::CellNumber::new(number).ok()?;
    doc.sequence_view_column(layer, number).ok()
}

/// 連番の表示で今の番号から `step` だけ進めた番号のコマ（シートに置いていない番号も含む）。
fn sequence_step(
    doc: &mut Document,
    layer: usize,
    current: usize,
    step: i64,
    wrap: bool,
) -> Option<usize> {
    let number = doc.sequence_step_column(layer, current, step, wrap)?;
    doc.sequence_view_column(layer, number).ok()
}

/// 連番表示の一行（Qt の refresh の連番の分岐）。
pub fn sequence_row(doc: &Document, layer: usize) -> Vec<SpanView> {
    let track = doc.track_order()[layer];
    doc.sequence_entries(layer)
        .into_iter()
        .map(|entry| {
            let cell = match entry.column {
                Some(column) => doc.position_cell(column, layer),
                None => doc.track(track).and_then(|t| t.cells.get(&entry.number)),
            };
            let label = if entry.content {
                cell_label(cell, Some(entry.number))
            } else {
                entry.number.get().to_string()
            };
            SpanView {
                start: entry.number.get() as usize - 1,
                length: 1,
                kind: if entry.content {
                    "cell"
                } else {
                    "sequence_blank"
                },
                label,
                number: Some(entry.number.get()),
                column: entry.column,
                genga: entry.content && cell.is_some_and(|cell| cell.is_genga),
                cell_name: cell.and_then(|cell| cell.cell_name.clone()),
                tween: None,
                group: false,
            }
        })
        .collect()
}

impl TimelineUi {
    /// 現在コマの表示の列（#108：連番では選択レイヤーの位置の番号から直接求める）。
    pub fn current_column(&self, doc: &Document) -> Option<usize> {
        let (current, active) = current_index(doc);
        match self.mode {
            Mode::Sheet => Some(current),
            Mode::Sequence => doc.sequence_display_column(active, current),
        }
    }

    pub fn playhead(&self, doc: Option<&Document>) -> Playhead {
        Playhead {
            current: doc.map_or(0, |doc| current_index(doc).0),
            column: doc.and_then(|doc| self.current_column(doc)),
            playing: self.playing,
        }
    }

    /// 画面に出す値。`history` は（取り消せるか, やり直せるか）。
    pub fn view(&self, doc: Option<&Document>, history: (bool, bool)) -> TimelineView {
        let Some(doc) = doc else {
            return TimelineView {
                loaded: false,
                mode: self.mode,
                frame_count: 1,
                sheet_frames: 1,
                current: 0,
                current_column: None,
                active_layer: 0,
                fps: self.fps,
                playing: false,
                follow_playback: self.follow_playback,
                onion: self.onion,
                range: (0, 1),
                normalize_pending: 0,
                clipboard: false,
                can_undo: false,
                can_redo: false,
                rows: Vec::new(),
                selection: Vec::new(),
                timelines: Vec::new(),
                active_timeline: 0,
            };
        };
        let (current, active) = current_index(doc);
        let sheet_frames = doc.frame_order().len();
        let frame_count = match self.mode {
            Mode::Sheet => sheet_frames,
            Mode::Sequence => doc.sequence_frame_count(),
        };
        let layers = doc.track_order().len();
        let rows: Vec<RowView> = (0..layers)
            .rev()
            .map(|layer| {
                let settings = &doc.track(doc.track_order()[layer]).unwrap().settings;
                let (spans, gaps) = match self.mode {
                    Mode::Sheet => sheet_row(doc, layer),
                    Mode::Sequence => (sequence_row(doc, layer), Vec::new()),
                };
                RowView {
                    layer,
                    name: settings.name.clone(),
                    visible: settings.visible,
                    opacity: settings.opacity,
                    draft: settings.is_draft,
                    line_plane: true,
                    paint_plane: true,
                    solo: false,
                    soloed_out: false,
                    label: 0,
                    spans,
                    gaps,
                    numbers: doc
                        .sequence_entries(layer)
                        .iter()
                        .map(|e| e.number.get())
                        .collect(),
                    normalize: doc.normalization_changes(layer).len(),
                }
            })
            .collect();
        let range_start = self.range_start;
        let range_end = self
            .range_end
            .map_or(frame_count, |end| end.max(range_start + 1));
        TimelineView {
            loaded: true,
            mode: self.mode,
            frame_count,
            sheet_frames,
            current,
            current_column: self.current_column(doc),
            active_layer: active,
            fps: self.fps,
            playing: self.playing,
            follow_playback: self.follow_playback,
            onion: self.onion,
            range: (range_start, range_end),
            normalize_pending: match self.mode {
                Mode::Sheet => rows.iter().map(|row| row.normalize).sum(),
                Mode::Sequence => 0,
            },
            clipboard: self.clipboard.is_some(),
            can_undo: history.0,
            can_redo: history.1,
            rows,
            selection: self.selection.iter().copied().collect(),
            timelines: doc.timeline_names(),
            active_timeline: doc.active_timeline(),
        }
    }

    /// 選択を今のコマだけにする（Qt の select_current の setCurrentCell）。
    pub fn select_current(&mut self, doc: &Document) {
        self.selection.clear();
        if let Some(column) = self.current_column(doc) {
            let (_, active) = current_index(doc);
            self.selection.insert((active, column));
            self.anchor = Some((active, column));
        }
    }

    /// 文書の形が変わったあと、無くなったセルの選択を外す。
    pub fn prune_selection(&mut self, doc: &Document) {
        let layers = doc.track_order().len();
        self.selection.retain(|&(layer, _)| layer < layers);
    }

    /// 表示の列 `column`・レイヤー `layer` のコマへ移る（Qt の select_exposure）。
    /// シートでは最後のコマより後ろを選ぶとコマを延ばす。連番では番号の代表のコマへ移る。
    pub fn set_frame(&self, doc: &mut Document, column: usize, layer: usize) -> Result<(), String> {
        let layer = layer.min(doc.track_order().len().saturating_sub(1));
        match self.mode {
            Mode::Sheet => {
                if column >= doc.frame_order().len() {
                    doc.ensure_frame_count(column + 1)
                        .map_err(crate::i18n::err)?;
                }
                doc.set_selection_index(column, layer)
                    .map_err(crate::i18n::err)?;
            }
            Mode::Sequence => {
                if let Some(frame) = sequence_view(doc, layer, column as i64 + 1) {
                    doc.set_selection_index(frame, layer)
                        .map_err(crate::i18n::err)?;
                } else {
                    let (current, _) = current_index(doc);
                    doc.set_selection_index(current, layer)
                        .map_err(crate::i18n::err)?;
                }
            }
        }
        Ok(())
    }

    /// セルを選ぶ。`how` は `replace`（クリック）・`toggle`（Ctrl）・`range`（Shift）。
    /// Qt と同じく、選んだセルのコマへも移る。
    pub fn select(
        &mut self,
        doc: &mut Document,
        layer: usize,
        column: usize,
        how: &str,
    ) -> Result<(), String> {
        let limit = match self.mode {
            Mode::Sheet => usize::MAX,
            Mode::Sequence => doc.sequence_frame_count(),
        };
        if column >= limit {
            return Ok(());
        }
        match how {
            "toggle" => {
                if !self.selection.remove(&(layer, column)) {
                    self.selection.insert((layer, column));
                }
                self.anchor = Some((layer, column));
            }
            "range" => {
                let anchor = self.anchor.unwrap_or((layer, column));
                self.select_rect(anchor, (layer, column));
                self.anchor = Some(anchor);
            }
            _ => {
                self.selection.clear();
                self.selection.insert((layer, column));
                self.anchor = Some((layer, column));
            }
        }
        self.set_frame(doc, column, layer)
    }

    /// ドラッグで囲んだ範囲を選ぶ。
    pub fn select_rect(&mut self, from: (usize, usize), to: (usize, usize)) {
        self.selection.clear();
        for layer in from.0.min(to.0)..=from.0.max(to.0) {
            for column in from.1.min(to.1)..=from.1.max(to.1) {
                self.selection.insert((layer, column));
            }
        }
    }

    /// 前後のコマ・前後の区切り・先頭・末尾へ移る（Qt の timeline_ops の移動）。
    pub fn navigate(&mut self, doc: &mut Document, to: &str) -> Result<(), String> {
        let (current, active) = current_index(doc);
        let count = doc.frame_order().len();
        let target = match (self.mode, to) {
            (Mode::Sequence, "previous") => sequence_step(doc, active, current, -1, false),
            (Mode::Sequence, "next") => sequence_step(doc, active, current, 1, false),
            (Mode::Sequence, "previous_key") => sequence_step(doc, active, current, -1, true),
            (Mode::Sequence, "next_key") => sequence_step(doc, active, current, 1, true),
            (Mode::Sequence, "first") => sequence_step(doc, active, current, -1_000_000, false),
            (Mode::Sequence, "last") => sequence_step(doc, active, current, 1_000_000, false),
            (Mode::Sheet, "previous") => Some(current.saturating_sub(1)),
            (Mode::Sheet, "next") => {
                // Python の next_frame は advance_frame（最後なら1コマ延ばす）。
                doc.advance_frame().map_err(crate::i18n::err)?;
                None
            }
            (Mode::Sheet, "previous_key") => doc.previous_key_column(active, current),
            (Mode::Sheet, "next_key") => doc.next_key_column(active, current),
            (Mode::Sheet, "first") => Some(0),
            (Mode::Sheet, "last") => Some(count - 1),
            _ => return Err(i18n::tf("不明な移動：{to}", &[("to", &to)])),
        };
        if let Some(target) = target {
            doc.set_selection_index(target, active)
                .map_err(crate::i18n::err)?;
        }
        self.select_current(doc);
        Ok(())
    }

    /// シート・連番を切り替える（Qt の set_mode）。連番からシートへ移るときは配置待ちを置く。
    /// 配置待ちを置いたら（文書を変えたら）true。
    pub fn set_mode(&mut self, doc: &mut Document, mode: Mode) -> Result<bool, String> {
        let mut placed = false;
        if self.mode == Mode::Sequence && mode == Mode::Sheet {
            // 連番で見るために足した仮のコマは、シートへ置かずに取り除く。
            doc.clear_sequence_views().map_err(crate::i18n::err)?;
        }
        if self.mode == Mode::Sequence && mode == Mode::Sheet && doc.has_pending_positions() {
            doc.place_pending_entries().map_err(crate::i18n::err)?;
            placed = true;
        }
        if mode != self.mode {
            let (current, active) = current_index(doc);
            if let Some(column) = doc.mode_switch_column(active, current, mode == Mode::Sequence) {
                let _ = doc.set_selection_index(column, active);
            }
        }
        let entering = mode == Mode::Sequence && self.mode != Mode::Sequence;
        self.mode = mode;
        if entering {
            let column = self.current_column(doc);
            self.show_sequence_column(doc, column)?;
        }
        // 切り替え前の選択を残すと、赤枠が旧タブの列へ残る。
        self.select_current(doc);
        Ok(placed)
    }

    /// 連番の表示で、列 `column`（番号 - 1）をその列のコマ（すべてのレイヤーのその番号を
    /// 重ねたコマ）で見せる。列が無ければ今のコマのまま。
    pub fn show_sequence_column(
        &self,
        doc: &mut Document,
        column: Option<usize>,
    ) -> Result<(), String> {
        let Some(column) = column else {
            return Ok(());
        };
        let (_, active) = current_index(doc);
        let column = column.min(doc.sequence_frame_count().saturating_sub(1));
        if let Some(frame) = sequence_view(doc, active, column as i64 + 1) {
            doc.set_selection_index(frame, active)
                .map_err(crate::i18n::err)?;
        }
        Ok(())
    }

    /// 連番の表示で文書を変えたあと、仮のコマを作り直す（番号の付け替えで、仮のコマの
    /// レイヤーごとの番号がずれるため）。今の列は、選択レイヤーの絵の番号に付いていく。
    pub fn refresh_sequence_column(&self, doc: &mut Document) -> Result<(), String> {
        let column = self.current_column(doc);
        doc.clear_sequence_views().map_err(crate::i18n::err)?;
        self.show_sequence_column(doc, column)
    }

    /// 再生範囲の端を動かす（Qt の resize_range。シートだけ）。
    pub fn set_range_edge(&mut self, frame_count: usize, end: bool, column: usize) {
        if self.mode != Mode::Sheet {
            return;
        }
        if let Some((start, stop)) = timeline_panel::playback_range_edge(
            self.range_start,
            self.range_end,
            frame_count,
            end,
            column,
        ) {
            self.range_start = start;
            self.range_end = stop;
        }
    }

    pub fn playback_bounds(&self, frame_count: usize) -> (usize, usize) {
        timeline_panel::playback_bounds(self.range_start, self.range_end, frame_count)
    }

    /// 再生を始める（範囲の外なら範囲の先頭から）。新しい再生の世代を返す。
    pub fn start_playback(&mut self, doc: &mut Document) -> Option<u64> {
        let bounds = self.playback_bounds(doc.frame_order().len());
        let (current, active) = current_index(doc);
        let start = timeline_panel::playback_start_frame(current, bounds);
        doc.set_selection_index(start, active).ok()?;
        self.playing = true;
        self.clock = PlayClock {
            generation: self.clock.generation + 1,
            started: Instant::now(),
            emitted: 0,
        };
        Some(self.clock.generation)
    }

    pub fn stop_playback(&mut self, doc: Option<&Document>) {
        self.playing = false;
        self.clock.generation += 1;
        // 再生中に省いた選択の同期を、止めたときに一度行う。
        if let Some(doc) = doc {
            self.select_current(doc);
        }
    }

    /// 再生の一刻み。進めたら新しい現在コマを返す。世代が変わっていたら Err（止める）。
    /// 再生の刻みで、時間からはいま何コマ進むはずか（0 なら進まない）。
    fn playback_due(&self, generation: u64) -> Result<u64, ()> {
        if !self.playing || self.clock.generation != generation {
            return Err(());
        }
        Ok(timeline_panel::playback_due_steps(
            self.clock.started.elapsed().as_secs_f64(),
            self.fps,
            self.clock.emitted,
        ))
    }

    /// 今のコマから `steps` コマ進める。
    fn playback_step(&mut self, doc: &mut Document, steps: u64) -> Result<Option<Playhead>, ()> {
        if steps == 0 {
            return Ok(None);
        }
        self.clock.emitted += steps;
        let bounds = self.playback_bounds(doc.frame_order().len());
        let (current, active) = current_index(doc);
        let next = timeline_panel::playback_advance(current, steps as usize, bounds);
        doc.set_selection_index(next, active).map_err(|_| ())?;
        Ok(Some(self.playhead(Some(doc))))
    }

    pub fn set_fps(&mut self, fps: u32) {
        self.fps = fps.clamp(1, 60);
        // 再生中なら、変えたところから数え直す。
        self.clock.started = Instant::now();
        self.clock.emitted = 0;
    }
}

// ---------------------------------------------------------------------------
// 編集の操作
// ---------------------------------------------------------------------------

/// 画面からの編集。位置はレイヤー番号（0 が一番下）と表示の列。
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Edit {
    /// キーの箱をドラッグして移動。
    MoveCell {
        layer: usize,
        column: usize,
        to_layer: usize,
        to_column: usize,
    },
    /// Alt を押してドラッグ：同じ絵番号を参照するキーを複製。
    CopyCell {
        layer: usize,
        column: usize,
        to_layer: usize,
        to_column: usize,
    },
    /// 選んだ範囲をそのままドラッグ：まとめて移動。
    MoveSelection {
        anchor_layer: usize,
        anchor_column: usize,
        to_layer: usize,
        to_column: usize,
    },
    /// 帯の左端・右端をドラッグして露出を変える。
    ResizeExposure {
        layer: usize,
        key_column: usize,
        boundary: usize,
        left: bool,
    },
    /// 表示コマを1コマ伸ばす。
    ExtendExposure {
        layer: usize,
        column: usize,
    },
    /// 空フレーム（○）を作る。
    CreateBlank {
        layer: usize,
        column: usize,
    },
    /// 削除ボタン：現在コマの保持の先頭を消す（連番では番号ごと消す）。
    DeleteFrame,
    ClearCell {
        layer: usize,
        column: usize,
    },
    CopyClip {
        layer: usize,
        column: usize,
    },
    CutClip {
        layer: usize,
        column: usize,
    },
    PasteClip {
        layer: usize,
        column: usize,
    },
    NewCell {
        layer: usize,
        column: usize,
    },
    ToggleGenga {
        layer: usize,
        column: usize,
    },
    Inbetween {
        layer: usize,
        column: usize,
        count: usize,
    },
    /// 選んだコマの絵の表示コマ（保持）を `count + 1` 等分し、分け目に中割りの○を入れる
    /// （ツールバーの「中割りを追加」。原画の印は要らない）。
    AddInbetween {
        layer: usize,
        column: usize,
        count: usize,
    },
    NewNumberHere {
        layer: usize,
        column: usize,
    },
    SplitClip {
        layer: usize,
        column: usize,
    },
    MergeClip {
        layer: usize,
        column: usize,
    },
    InsertFrameAt {
        layer: usize,
        column: usize,
    },
    DeleteFrameAt {
        layer: usize,
        column: usize,
    },
    RecallNumber {
        layer: usize,
        column: usize,
        number: i64,
    },
    ReleaseTween {
        layer: usize,
        column: usize,
    },
    SelectLayer {
        layer: usize,
    },
    AddLayer,
    DeleteLayers {
        layers: Vec<usize>,
    },
    DuplicateLayers {
        layers: Vec<usize>,
    },
    /// 【Group C】レイヤーの結合（Qt の merge_rows）。
    MergeLayers {
        layers: Vec<usize>,
    },
    /// レイヤー名のドラッグで並べ替え。行は画面の行（上から 0）。
    MoveLayerRows {
        rows: Vec<usize>,
        to_row: usize,
    },
    RenameLayer {
        layer: usize,
        name: String,
    },
    SetVisible {
        layer: usize,
        visible: bool,
    },
    /// 目をなぞって、何枚かのレイヤーをまとめて同じ表示にする（#198）。
    SetVisibleLayers {
        layers: Vec<usize>,
        visible: bool,
    },
    SetOpacity {
        layer: usize,
        opacity: f64,
    },
    ToggleDraft {
        layers: Vec<usize>,
    },
    Normalize {
        layers: Vec<usize>,
    },
}

impl Edit {
    /// ヒストリーパネルに出す名前（Qt の undo_entries の HISTORY_LABEL と同じ）。
    /// None は履歴に積まない操作（Qt でも選択・表示・不透明度・コピーは積まない）。
    ///
    /// - レイヤーの追加と、一つだけの削除（「−」ボタン。Qt の canvas.delete_layer）は
    ///   LayerRemoveUndo／LayerInsertUndo の「レイヤー構成」。
    /// - 帯の右端を動かす（伸ばす）のは ExposureUndo の「コマの長さ変更」。
    /// - ほかは push_doc_undo（DocUndo）の「全体編集」。
    pub fn history_label(&self) -> Option<&'static str> {
        match self {
            Edit::SelectLayer { .. }
            | Edit::SetVisible { .. }
            | Edit::SetVisibleLayers { .. }
            | Edit::SetOpacity { .. }
            | Edit::CopyClip { .. } => None,
            Edit::AddLayer => Some(LABEL_LAYERS),
            Edit::DeleteLayers { layers } if layers.len() == 1 => Some(LABEL_LAYERS),
            Edit::ResizeExposure { left: false, .. } | Edit::ExtendExposure { .. } => {
                Some(LABEL_EXPOSURE)
            }
            _ => Some(LABEL_DOCUMENT),
        }
    }

    /// シート表示でだけ行う操作。
    fn sheet_only(&self) -> bool {
        matches!(
            self,
            Edit::CopyCell { .. }
                | Edit::ResizeExposure { .. }
                | Edit::ExtendExposure { .. }
                | Edit::PasteClip { .. }
                | Edit::NewCell { .. }
                | Edit::Inbetween { .. }
                | Edit::AddInbetween { .. }
                | Edit::NewNumberHere { .. }
                | Edit::SplitClip { .. }
                | Edit::MergeClip { .. }
                | Edit::InsertFrameAt { .. }
                | Edit::DeleteFrameAt { .. }
                | Edit::RecallNumber { .. }
                | Edit::ReleaseTween { .. }
                | Edit::Normalize { .. }
        )
    }
}

fn number(value: i64) -> Result<CellNumber, String> {
    CellNumber::new(value).map_err(crate::i18n::err)
}

/// 文書の命令の失敗を、画面に出す文に。
fn failed(message: &str) -> impl Fn(pma_core::Error) -> String + '_ {
    move |_| i18n::t(message)
}

/// Qt の DocUndo（push_doc_undo）の名前。
pub const LABEL_DOCUMENT: &str = "全体編集";
/// Qt の ExposureUndo の名前。
pub const LABEL_EXPOSURE: &str = "コマの長さ変更";
/// Qt の LayerRemoveUndo・LayerInsertUndo の名前。
pub const LABEL_LAYERS: &str = "レイヤー構成";

/// 編集を当てた結果。
struct Applied {
    /// 画面の下に出す文。
    message: Option<String>,
    /// 文書を変えたか（変えなければ履歴に積まない）。
    changed: bool,
}

/// 文書を変えた。
fn done() -> Applied {
    Applied {
        message: None,
        changed: true,
    }
}

/// 文書を変え、文を出す。
fn said(message: String) -> Applied {
    Applied {
        message: Some(message),
        changed: true,
    }
}

/// 何も変えなかった（範囲の外・動かす先が同じなど。Qt でも Undo を積まずに戻る）。
fn nothing() -> Applied {
    Applied {
        message: None,
        changed: false,
    }
}

impl TimelineUi {
    /// 連番表示の列（番号 - 1）を、その番号の代表のコマにする。シートではそのまま。
    fn frame_of(&self, doc: &Document, layer: usize, column: usize) -> Result<usize, String> {
        match self.mode {
            Mode::Sheet => Ok(column),
            Mode::Sequence => doc
                .sequence_number_column(layer, column as i64 + 1)
                .ok_or_else(|| i18n::t("シートに置いていない番号です。")),
        }
    }

    fn apply_inner(&mut self, doc: &mut Document, edit: Edit) -> Result<Applied, String> {
        let mode = self.mode;
        match edit {
            Edit::MoveCell {
                layer,
                column,
                to_layer,
                to_column,
            } => {
                if mode == Mode::Sequence {
                    if layer != to_layer {
                        return Err(i18n::t("連番画像は同じレイヤー内で入れ替えてください。"));
                    }
                    doc.move_sequence_image(
                        layer,
                        number(column as i64 + 1)?,
                        number(to_column as i64 + 1)?,
                    )
                    .map_err(failed("連番画像を入れ替えられませんでした。"))?;
                    self.selection = BTreeSet::from([(layer, to_column)]);
                    return Ok(done());
                }
                doc.move_sheet_cell((column, layer), (to_column, to_layer))
                    .map_err(failed("コマを移動できませんでした。"))?;
                self.select_current(doc);
                Ok(done())
            }
            Edit::CopyCell {
                layer,
                column,
                to_layer,
                to_column,
            } => {
                if layer != to_layer {
                    return Err(i18n::t("複製は同じレイヤー内で行ってください。"));
                }
                match doc.timeline_block_at(column, layer) {
                    Some((false, _, _)) => {}
                    _ => return Err(i18n::t("絵のあるセルを選んでください。")),
                }
                doc.copy_sheet_cell(column, to_column, layer)
                    .map_err(failed("セルを複製できませんでした。"))?;
                self.select_current(doc);
                Ok(done())
            }
            Edit::MoveSelection {
                anchor_layer,
                anchor_column,
                to_layer,
                to_column,
            } => {
                if mode == Mode::Sequence {
                    if anchor_layer != to_layer {
                        return Err(i18n::t("連番画像は同じレイヤー内で入れ替えてください。"));
                    }
                    return self.apply_inner(
                        doc,
                        Edit::MoveCell {
                            layer: anchor_layer,
                            column: anchor_column,
                            to_layer,
                            to_column,
                        },
                    );
                }
                let layer_delta = to_layer as isize - anchor_layer as isize;
                let column_delta = to_column as isize - anchor_column as isize;
                if layer_delta == 0 && column_delta == 0 {
                    return Ok(nothing());
                }
                let cells: Vec<_> = self.selection.iter().copied().collect();
                let moves = doc
                    .prepare_sheet_moves(&cells, layer_delta, column_delta)
                    .ok_or_else(|| i18n::t("移動先がタイムライン範囲外です。"))?;
                if moves.is_empty() {
                    return Ok(nothing());
                }
                let active = to_layer.min(doc.track_order().len() - 1);
                doc.move_sheet_cells(&moves, to_column, active)
                    .map_err(failed("コマを移動できませんでした。"))?;
                // 動かしたセルを選び直す。
                self.selection = cells
                    .into_iter()
                    .filter_map(|(layer, column)| {
                        Some((
                            layer.checked_add_signed(layer_delta)?,
                            column.checked_add_signed(column_delta)?,
                        ))
                    })
                    .collect();
                Ok(done())
            }
            Edit::ResizeExposure {
                layer,
                key_column,
                boundary,
                left,
            } => {
                let Some(r) = doc.prepare_exposure_resize(layer, key_column, boundary, left) else {
                    return Ok(nothing());
                };
                doc.resize_sheet_exposure(
                    layer,
                    left,
                    r.key_column,
                    r.old_end,
                    r.new_start,
                    r.new_end,
                )
                .map_err(failed("露出を変えられませんでした。"))?;
                self.select_current(doc);
                Ok(done())
            }
            Edit::ExtendExposure { layer, column } => {
                let (_, key, exposure) = doc
                    .timeline_block_at(column, layer)
                    .ok_or_else(|| i18n::t("伸ばせるセルがありません。"))?;
                self.apply_inner(
                    doc,
                    Edit::ResizeExposure {
                        layer,
                        key_column: key,
                        boundary: key + exposure.max(1),
                        left: false,
                    },
                )
            }
            Edit::CreateBlank { layer, column } => {
                match mode {
                    Mode::Sheet => {
                        doc.create_blank_key(column, layer)
                            .map_err(failed("空フレームを作れませんでした。"))?;
                    }
                    Mode::Sequence => {
                        doc.insert_sequence_blank(layer, column as i64 + 1, None)
                            .map_err(failed("空き番号を入れられませんでした。"))?;
                    }
                }
                self.select_current(doc);
                Ok(done())
            }
            Edit::DeleteFrame => {
                let column = self.current_column(doc);
                let (current, active) = current_index(doc);
                match mode {
                    Mode::Sequence => {
                        let column = column.ok_or_else(|| i18n::t("消せる番号がありません。"))?;
                        doc.delete_sequence_entry(active, number(column as i64 + 1)?)
                            .map_err(failed("番号を消せませんでした。"))?;
                    }
                    Mode::Sheet => {
                        doc.clear_sheet_key_archived(active, current)
                            .map_err(failed("消せるセルがありません。"))?;
                    }
                }
                self.select_current(doc);
                Ok(done())
            }
            Edit::ClearCell { layer, column } => {
                let frame = self.frame_of(doc, layer, column)?;
                let (_, start, length) = doc
                    .timeline_block_at(frame, layer)
                    .ok_or_else(|| i18n::t("消せるセルがありません。"))?;
                doc.clear_sheet_span(layer, start..start + length)
                    .map_err(failed("セルを消せませんでした。"))?;
                Ok(done())
            }
            Edit::CopyClip { layer, column } => {
                let frame = self.frame_of(doc, layer, column)?;
                let (_, start, length) = doc
                    .timeline_block_at(frame, layer)
                    .ok_or_else(|| i18n::t("コピーできるセルがありません。"))?;
                let key = position(doc, start, layer).map(|p| p.reference);
                let (Some(Reference::Number(n)), Some(cell)) =
                    (key, doc.position_cell(start, layer))
                else {
                    return Err(i18n::t("番号のある絵を選んでください。"));
                };
                self.clipboard = Some(Clip {
                    cell: cell.clone(),
                    number: n,
                    length,
                });
                Ok(Applied {
                    message: Some(i18n::t("セルをコピーしました。")),
                    changed: false,
                })
            }
            Edit::CutClip { layer, column } => {
                self.apply_inner(doc, Edit::CopyClip { layer, column })?;
                self.apply_inner(doc, Edit::ClearCell { layer, column })?;
                Ok(said(i18n::t("セルを切り取りました。")))
            }
            Edit::PasteClip { layer, column } => {
                let clip = self
                    .clipboard
                    .clone()
                    .ok_or_else(|| i18n::t("貼り付けられるセルがありません。"))?;
                if column >= doc.frame_order().len() {
                    return Err(i18n::t("貼り付けられる位置ではありません。"));
                }
                doc.paste_sheet_cell((column, layer), clip.number, &clip.cell, clip.length)
                    .map_err(failed("セルを貼り付けられませんでした。"))?;
                Ok(said(i18n::t("セルを貼り付けました。")))
            }
            Edit::NewCell { layer, column } => {
                doc.new_sheet_cell(column, layer)
                    .map_err(failed("セルを作れませんでした。"))?;
                Ok(done())
            }
            Edit::ToggleGenga { layer, column } => {
                let frame = self.frame_of(doc, layer, column)?;
                let (state, _) = doc
                    .toggle_genga(frame, layer)
                    .map_err(failed("絵のあるセルを選んでください。"))?;
                Ok(said(i18n::t(if state {
                    "原画の印を付けました。"
                } else {
                    "原画の印を外しました。"
                })))
            }
            Edit::Inbetween {
                layer,
                column,
                count,
            } => {
                let columns = doc
                    .inbetween_columns(column, layer, count)
                    .map_err(|e| match e {
                        InbetweenError::NotGenga => i18n::t("原画の印のあるセルを選んでください。"),
                        InbetweenError::NoNextGenga => {
                            i18n::t("この原画のあとに、次の原画がありません。")
                        }
                        InbetweenError::Occupied => i18n::t(
                            "原画と次の原画のあいだに、もうセルがあります。\
                         中割りは原画どうしが隣り合っているときに入れられます。",
                        ),
                        InbetweenError::TooMany { span } => i18n::tf(
                            "原画のあいだが{span}コマなので、中割りは{limit}枚まで入れられます。",
                            &[("span", &span), ("limit", &span.saturating_sub(1))],
                        ),
                    })?;
                let mut edited = doc.clone();
                for &blank in &columns {
                    edited
                        .create_blank_key(blank, layer)
                        .map_err(failed("中割りを入れられませんでした。"))?;
                }
                *doc = edited;
                Ok(said(i18n::tf(
                    "原画のあいだに中割りを{count}枚入れました（○に描くと番号が付きます）。",
                    &[("count", &columns.len())],
                )))
            }
            Edit::AddInbetween {
                layer,
                column,
                count,
            } => {
                let Some((false, start, span)) = doc.timeline_block_at(column, layer) else {
                    return Err(i18n::t("絵のあるセルを選んでください。"));
                };
                if count < 1 || span < count + 1 {
                    return Err(i18n::tf(
                        "この絵は{span}コマなので、中割りは{limit}枚まで入れられます。",
                        &[("span", &span), ("limit", &span.saturating_sub(1))],
                    ));
                }
                let columns: std::collections::BTreeSet<_> = (1..=count)
                    .map(|k| start + (k * span) / (count + 1))
                    .collect();
                let mut edited = doc.clone();
                for &blank in &columns {
                    edited
                        .create_blank_key(blank, layer)
                        .map_err(failed("中割りを入れられませんでした。"))?;
                }
                *doc = edited;
                Ok(said(i18n::tf(
                    "中割りを{count}枚入れました（○に描くと番号が付きます）。",
                    &[("count", &columns.len())],
                )))
            }
            Edit::NewNumberHere { layer, column } => {
                let Some((false, start, _)) = doc.timeline_block_at(column, layer) else {
                    return Err(i18n::t("絵のあるセルを選んでください。"));
                };
                if position(doc, start, layer)
                    .and_then(Position::number)
                    .is_none()
                {
                    return Err(i18n::t("番号のある絵を選んでください。"));
                }
                doc.new_sheet_number(column, layer)
                    .map_err(failed("新しい番号にできませんでした。"))?;
                let n = position(doc, column, layer)
                    .and_then(Position::number)
                    .map_or(0, CellNumber::get);
                Ok(said(i18n::tf(
                    "この位置を新しい番号 {n} にしました。",
                    &[("n", &n)],
                )))
            }
            Edit::SplitClip { layer, column } => {
                let (_, start, length) = doc
                    .timeline_block_at(column, layer)
                    .ok_or_else(|| i18n::t("分割できるセルがありません。"))?;
                if column <= start || column > start + length - 1 {
                    return Err(i18n::t(
                        "露出の途中を選んでください。先頭では分割できません。",
                    ));
                }
                doc.split_sheet_clip(column, layer)
                    .map_err(failed("クリップを分割できませんでした。"))?;
                Ok(done())
            }
            Edit::MergeClip { layer, column } => {
                let (_, start, _) = doc
                    .timeline_block_at(column, layer)
                    .ok_or_else(|| i18n::t("結合できるセルがありません。"))?;
                if start == 0 || doc.timeline_block_at(start - 1, layer).is_none() {
                    return Err(i18n::t("前に結合できるセルがありません。"));
                }
                doc.merge_sheet_clip(start, layer)
                    .map_err(failed("クリップを結合できませんでした。"))?;
                Ok(done())
            }
            Edit::InsertFrameAt { layer, column } => {
                doc.insert_track_frame(column, layer)
                    .map_err(failed("フレームを挿入できませんでした。"))?;
                Ok(done())
            }
            Edit::DeleteFrameAt { layer, column } => {
                doc.delete_track_frame(column, layer)
                    .map_err(failed("フレームを削除できませんでした。"))?;
                Ok(done())
            }
            Edit::RecallNumber {
                layer,
                column,
                number: n,
            } => {
                let mut edited = doc.clone();
                edited
                    .ensure_frame_count(column + 1)
                    .map_err(crate::i18n::err)?;
                edited
                    .recall_sheet_number(column, layer, number(n)?)
                    .map_err(failed("番号を呼び出せませんでした。"))?;
                *doc = edited;
                self.select_current(doc);
                Ok(done())
            }
            Edit::ReleaseTween { layer, column } => {
                let group = doc
                    .tween_groups(layer)
                    .into_iter()
                    .find(|g| (g.start..g.start + g.length).contains(&column))
                    .ok_or_else(|| i18n::t("確定したトゥイーンがありません。"))?;
                doc.release_tween(group.start, layer, group.length)
                    .map_err(failed("トゥイーンを解除できませんでした。"))?;
                Ok(said(i18n::t(
                    "トゥイーンを解除しました（中割りは通常のセルになりました）。",
                )))
            }
            Edit::SelectLayer { layer } => {
                let (current, _) = current_index(doc);
                doc.set_selection_index(current, layer)
                    .map_err(crate::i18n::err)?;
                self.select_current(doc);
                Ok(nothing())
            }
            Edit::AddLayer => {
                doc.add_track()
                    .map_err(failed("レイヤーを追加できませんでした。"))?;
                self.select_current(doc);
                Ok(done())
            }
            Edit::DeleteLayers { layers } => {
                let count = doc.track_order().len();
                let layers: Vec<usize> = layers
                    .into_iter()
                    .filter(|&l| l < count)
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect();
                if layers.is_empty() {
                    return Ok(nothing());
                }
                if layers.len() >= count {
                    return Err(i18n::t(
                        "すべてのレイヤーは削除できません。1つ以上残してください。",
                    ));
                }
                // 一つだけ消すときは、Qt の delete_layer と同じく一つ下を選ぶ。
                let active = (layers.len() == 1).then(|| layers[0].saturating_sub(1));
                doc.remove_tracks(&layers, active)
                    .map_err(failed("レイヤーを削除できませんでした。"))?;
                self.select_current(doc);
                Ok(done())
            }
            Edit::DuplicateLayers { layers } => {
                let names: Vec<(usize, String)> = layers
                    .into_iter()
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .filter_map(|layer| {
                        let track = doc.track(*doc.track_order().get(layer)?)?;
                        Some((
                            layer,
                            i18n::tf("{name} コピー", &[("name", &track.settings.name)]),
                        ))
                    })
                    .collect();
                doc.duplicate_tracks(&names)
                    .map_err(failed("レイヤーを複製できませんでした。"))?;
                self.select_current(doc);
                Ok(done())
            }
            Edit::MergeLayers { layers } => {
                let layers: Vec<usize> = layers
                    .into_iter()
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect();
                if layers.len() < 2 {
                    return Err(
                        "結合するレイヤーをShift＋クリックで2つ以上選択してください。".into(),
                    );
                }
                if layers != (layers[0]..=layers[layers.len() - 1]).collect::<Vec<_>>() {
                    return Err(i18n::t("結合できるのは連続しているレイヤーです。"));
                }
                doc.merge_layers(&layers)
                    .map_err(failed("レイヤーを結合できませんでした。"))?;
                self.select_current(doc);
                Ok(done())
            }
            Edit::MoveLayerRows { rows, to_row } => {
                let count = doc.track_order().len();
                let rows: Vec<usize> = rows
                    .into_iter()
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect();
                if rows.is_empty()
                    || rows.iter().any(|&r| r >= count)
                    || rows != (rows[0]..=rows[rows.len() - 1]).collect::<Vec<_>>()
                {
                    return Ok(nothing());
                }
                let block = rows.len();
                let to_row = to_row.min(count - block);
                if to_row == rows[0] {
                    return Ok(nothing());
                }
                let mut visual: Vec<usize> = (0..count).rev().collect();
                let moved: Vec<usize> = visual.drain(rows[0]..=rows[block - 1]).collect();
                visual.splice(to_row..to_row, moved);
                let order: Vec<usize> = visual.into_iter().rev().collect();
                doc.move_tracks(&order)
                    .map_err(failed("レイヤーを並べ替えられませんでした。"))?;
                self.select_current(doc);
                Ok(done())
            }
            Edit::RenameLayer { layer, name } => {
                let name = match name.trim() {
                    "" => timeline_panel::default_layer_name(layer),
                    name => name.to_owned(),
                };
                doc.set_track_properties(&[layer], &[TrackProperty::Name(name)], true)
                    .map_err(failed("レイヤー名を変えられませんでした。"))?;
                Ok(done())
            }
            Edit::SetVisible { layer, visible } => {
                doc.set_track_properties(&[layer], &[TrackProperty::Visible(visible)], false)
                    .map_err(crate::i18n::err)?;
                Ok(done())
            }
            Edit::SetVisibleLayers { layers, visible } => {
                doc.set_track_properties(&layers, &[TrackProperty::Visible(visible)], false)
                    .map_err(crate::i18n::err)?;
                Ok(done())
            }
            Edit::SetOpacity { layer, opacity } => {
                doc.set_track_properties(
                    &[layer],
                    &[TrackProperty::Opacity(opacity.clamp(0.0, 1.0))],
                    false,
                )
                .map_err(crate::i18n::err)?;
                Ok(done())
            }
            Edit::ToggleDraft { layers } => {
                let layers: Vec<usize> = layers
                    .into_iter()
                    .filter(|&l| l < doc.track_order().len())
                    .collect();
                if layers.is_empty() {
                    return Ok(nothing());
                }
                // 一つでも下書きでなければ、すべて下書きにする。
                let state = !layers.iter().all(|&layer| {
                    doc.track(doc.track_order()[layer])
                        .is_some_and(|t| t.settings.is_draft)
                });
                doc.set_track_properties(&layers, &[TrackProperty::IsDraft(state)], false)
                    .map_err(crate::i18n::err)?;
                Ok(said(i18n::t(if state {
                    "下書きレイヤーモードを有効化しました。"
                } else {
                    "下書きレイヤーモードを解除しました。"
                })))
            }
            Edit::Normalize { layers } => {
                let layers: Vec<usize> = layers
                    .into_iter()
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect();
                if layers.is_empty() {
                    return Ok(nothing());
                }
                doc.normalize_sheet_numbers(&layers)
                    .map_err(failed("番号を正規化できませんでした。"))?;
                Ok(said(i18n::t("番号をタイムラインの順番に正規化しました。")))
            }
        }
    }
}

/// 正規化の確認画面に出す、レイヤーごとの番号の振り直し。
#[derive(Clone, Debug, Serialize)]
pub struct NormalizePreview {
    pub layer: usize,
    pub name: String,
    pub changes: Vec<(i64, i64)>,
}

pub fn normalize_preview(doc: &Document) -> Vec<NormalizePreview> {
    (0..doc.track_order().len())
        .rev()
        .map(|layer| NormalizePreview {
            layer,
            name: doc
                .track(doc.track_order()[layer])
                .map(|t| t.settings.name.clone())
                .unwrap_or_default(),
            changes: doc
                .normalization_changes(layer)
                .into_iter()
                .map(|(old, new)| (old.get(), new.get()))
                .collect(),
        })
        .collect()
}

/// サムネイル（幅・高さに収まるよう縮めた RGBA。先頭 8 バイトに幅と高さ）。
pub fn thumbnail(
    doc: &Document,
    layer: usize,
    column: Option<usize>,
    number: Option<i64>,
    width: usize,
    height: usize,
) -> Vec<u8> {
    let cell = match column {
        Some(column) => doc.position_cell(column, layer),
        None => number.and_then(|n| {
            let track = doc.track(*doc.track_order().get(layer)?)?;
            track.cells.get(&CellNumber::new(n).ok()?)
        }),
    };
    match cell {
        Some(cell) => shrink(&cell.image, width, height),
        None => vec![0; 8],
    }
}

// ---------------------------------------------------------------------------
// Session の作品に対するタイムラインの操作
// ---------------------------------------------------------------------------

impl Session {
    fn document(&self) -> Option<&Document> {
        self.project.as_ref().map(|p| &p.document)
    }

    pub fn timeline_view(&self) -> TimelineView {
        let mut view = self.timeline.view(self.document(), self.history_state());
        if let Some(doc) = self.document() {
            let out = self.view.soloed_out(doc);
            for row in &mut view.rows {
                if let Some(&track) = doc.track_order().get(row.layer) {
                    let planes = self.view.planes_of(track);
                    row.line_plane = planes.line;
                    row.paint_plane = planes.paint;
                    row.solo = self.view.is_solo(track);
                    row.soloed_out = out.contains(&track);
                    row.label = self.view.labels.get(&track).copied().unwrap_or(0);
                }
            }
        }
        view
    }

    /// 編集を当てる。成功したら画面の下に出す文（無ければ None）、失敗したら理由を返す。
    /// 文書を変えた編集は、Qt と同じ名前で作品の履歴に積む。失敗したら文書も履歴も変えない。
    pub fn timeline_apply(&mut self, edit: Edit) -> Result<Option<String>, String> {
        if self.project.is_none() {
            return Err(i18n::t("作品を開いていません"));
        }
        if self.timeline.mode == Mode::Sequence && edit.sheet_only() {
            return Err(i18n::t("この操作はシートの表示で行ってください。"));
        }
        let label = edit.history_label();
        self.edit_with(label, |doc, ui| {
            let applied = ui.apply_inner(doc, edit)?;
            if applied.changed && ui.mode == Mode::Sequence {
                ui.refresh_sequence_column(doc)?;
            }
            Ok((applied.message, applied.changed))
        })
    }

    /// 文書の今のコマ・選択だけを変える操作（履歴に積まない）。
    /// コマを延ばしたときは、形が変わったとして合成の控えを捨てる。
    fn timeline_move(
        &mut self,
        f: impl FnOnce(&mut TimelineUi, &mut Document) -> Result<(), String>,
    ) -> Result<(), String> {
        let p = self
            .project
            .as_mut()
            .ok_or_else(|| i18n::t("作品を開いていません"))?;
        let frames = p.document.frame_order().len();
        f(&mut self.timeline, &mut p.document)?;
        let after = p.document.frame_order().len();
        if after > frames {
            // 移動で足すのは末尾のコマだけ（シートの延長・連番で見る仮のコマ）。前のコマの
            // 合成はそのまま使えるので、控えを全部は捨てない。
            self.touch_appended_frames(frames);
        } else if after != frames {
            self.touch_structure();
        }
        self.recompose()
    }

    pub fn timeline_select(
        &mut self,
        layer: usize,
        column: usize,
        how: &str,
    ) -> Result<(), String> {
        self.timeline_move(|ui, doc| ui.select(doc, layer, column, how))
    }

    /// 見出しのクリック・ドラッグ（シーク）。選択は今のコマだけにする。
    pub fn timeline_set_frame(&mut self, column: usize) -> Result<(), String> {
        self.timeline_move(|ui, doc| {
            let (_, layer) = current_index(doc);
            ui.set_frame(doc, column, layer)?;
            ui.select_current(doc);
            Ok(())
        })
    }

    pub fn timeline_navigate(&mut self, to: &str) -> Result<(), String> {
        self.timeline_move(|ui, doc| ui.navigate(doc, to))
    }

    /// シート・連番を切り替える。配置待ちを置いたときは「全体編集」として履歴に積む。
    pub fn timeline_set_mode(&mut self, mode: Mode) -> Result<(), String> {
        if self.project.is_none() {
            self.timeline.mode = mode;
            return Ok(());
        }
        // 連番で見るために足した仮のコマは、履歴に積まずに取り除く（形が変わる）。
        if self.timeline.mode == Mode::Sequence && mode == Mode::Sheet {
            let cleared = match &mut self.project {
                Some(p) => p
                    .document
                    .clear_sequence_views()
                    .map_err(crate::i18n::err)?,
                None => false,
            };
            if cleared {
                self.touch_structure();
            }
        }
        self.edit_with(Some(LABEL_DOCUMENT), |doc, ui| {
            ui.set_mode(doc, mode).map(|placed| ((), placed))
        })
    }

    /// 兼用カットのタイムラインを切り替える（履歴には積まない。配置待ちがあれば先に置き、
    /// そのときは「全体編集」として積む）。再生範囲は新しいタイムラインの全体にする。
    pub fn timeline_switch(&mut self, index: usize) -> Result<(), String> {
        if self.project.is_none() {
            return Err(i18n::t("作品を開いていません"));
        }
        self.timeline
            .stop_playback(self.project.as_ref().map(|p| &p.document));
        self.edit_with(Some(LABEL_DOCUMENT), |doc, ui| {
            doc.clear_sequence_views().map_err(crate::i18n::err)?;
            let placed = doc.has_pending_positions();
            if placed {
                doc.place_pending_entries().map_err(crate::i18n::err)?;
            }
            doc.switch_timeline(index).map_err(crate::i18n::err)?;
            ui.range_start = 0;
            ui.range_end = None;
            if ui.mode == Mode::Sequence {
                let column = ui.current_column(doc);
                ui.show_sequence_column(doc, column)?;
            }
            ui.select_current(doc);
            Ok(((), placed))
        })?;
        self.touch_structure();
        self.recompose()
    }

    pub fn timeline_set_range(&mut self, end: bool, column: usize) {
        let frames = self.document().map_or(1, |doc| doc.frame_order().len());
        self.timeline.set_range_edge(frames, end, column);
    }

    /// 再生を始める。新しい再生の世代を返す（作品が無ければ None）。
    pub fn timeline_start_playback(&mut self) -> Option<u64> {
        if self.timeline.playing {
            return None;
        }
        let p = self.project.as_mut()?;
        let generation = self.timeline.start_playback(&mut p.document)?;
        let _ = self.recompose();
        Some(generation)
    }

    pub fn timeline_stop_playback(&mut self) {
        let doc = self.project.as_ref().map(|p| &p.document);
        self.timeline.stop_playback(doc);
    }

    /// 再生の一刻み。進めたら合成し直し、新しい現在コマを返す。世代が変わっていたら Err。
    pub fn timeline_playback_tick(&mut self, generation: u64) -> Result<Option<Playhead>, ()> {
        let due = self.timeline.playback_due(generation)?;
        let steps = self.playback_ready_steps(due);
        let p = self.project.as_mut().ok_or(())?;
        let tick = self.timeline.playback_step(&mut p.document, steps)?;
        if tick.is_some() {
            self.recompose().map_err(|_| ())?;
        }
        Ok(tick)
    }

    /// 再生が遅れて `due` コマ進むはずのとき、実際に進むコマ数。間のコマのうち、先読みで
    /// 用意のできている一番先のコマまで進む（無ければ `due` コマ）。進まなかった分は時計に
    /// 残り、次の刻みで追いつく。用意の無いコマへ飛ぶと、そのコマをここで作るあいだに先読みと
    /// CPU を取り合い、先読みしたコマも飛ばしてしまう。
    fn playback_ready_steps(&self, due: u64) -> u64 {
        let Some(doc) = self.document() else {
            return due;
        };
        if due <= 1 {
            return due;
        }
        let bounds = self.timeline.playback_bounds(doc.frame_order().len());
        let (current, _) = current_index(doc);
        (1..=due)
            .rev()
            .find(|&steps| {
                let frame = timeline_panel::playback_advance(current, steps as usize, bounds);
                self.frame_prepared(frame)
            })
            .unwrap_or(due)
    }

    /// 再生でこれから出すコマ（今のコマの次から `count` コマ、範囲の先頭へ戻る）。
    pub fn playback_upcoming(&self, count: usize) -> Vec<usize> {
        let Some(doc) = self.document() else {
            return Vec::new();
        };
        let bounds = self.timeline.playback_bounds(doc.frame_order().len());
        let (current, _) = current_index(doc);
        let span = bounds.1.saturating_sub(bounds.0).max(1);
        (1..=count.min(span))
            .map(|step| timeline_panel::playback_advance(current, step, bounds))
            .collect()
    }

    pub fn timeline_playhead(&self) -> Playhead {
        self.timeline.playhead(self.document())
    }

    pub fn timeline_normalize_preview(&self) -> Vec<NormalizePreview> {
        self.document().map_or_else(Vec::new, normalize_preview)
    }

    pub fn timeline_thumbnail(
        &self,
        layer: usize,
        column: Option<usize>,
        number: Option<i64>,
        width: usize,
        height: usize,
    ) -> Vec<u8> {
        match self.document() {
            Some(doc) => thumbnail(doc, layer, column, number, width, height),
            None => vec![0; 8],
        }
    }
}

/// 画像を幅・高さに収まるよう、縦横比を保って平均で縮める。
fn shrink(image: &RgbaImage, max_width: usize, max_height: usize) -> Vec<u8> {
    let (w, h) = (image.width(), image.height());
    if w == 0 || h == 0 || max_width == 0 || max_height == 0 {
        return vec![0; 8];
    }
    let scale = (max_width as f64 / w as f64)
        .min(max_height as f64 / h as f64)
        .min(1.0);
    let tw = ((w as f64 * scale).round() as usize).max(1);
    let th = ((h as f64 * scale).round() as usize).max(1);
    let Ok(pixels) = image.copy_rgba_rect(Rect {
        x: 0,
        y: 0,
        width: w,
        height: h,
    }) else {
        return vec![0; 8];
    };
    let mut out = Vec::with_capacity(8 + tw * th * 4);
    out.extend_from_slice(&(tw as u32).to_le_bytes());
    out.extend_from_slice(&(th as u32).to_le_bytes());
    for ty in 0..th {
        let y0 = ty * h / th;
        let y1 = ((ty + 1) * h / th).max(y0 + 1);
        for tx in 0..tw {
            let x0 = tx * w / tw;
            let x1 = ((tx + 1) * w / tw).max(x0 + 1);
            let mut sum = [0u64; 4];
            for y in y0..y1 {
                for x in x0..x1 {
                    let i = (y * w + x) * 4;
                    for (s, &p) in sum.iter_mut().zip(&pixels[i..i + 4]) {
                        *s += u64::from(p);
                    }
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as u64;
            out.extend(sum.iter().map(|s| (s / n) as u8));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// 見本の文書（確かめ用。PMA_TIMELINE_SAMPLE で Session の作品として開く）
// ---------------------------------------------------------------------------

/// 列ごとの記号から文書のグラフを作る。記号：数字は番号の絵、`o` は空キーの頭、`-` は
/// 空キーの続き、`.` は未使用、`pN` は配置待ちの番号 N。最初の行が一番下のレイヤー。
/// `edit` で位置の JSON を書き換えられる（トゥイーンの印など）。画像は番号ごとに色の丸。
pub fn document_from_rows(
    names: &[&str],
    rows: &[Vec<String>],
    size: (usize, usize),
    edit: impl Fn(usize, usize, &mut Value),
) -> Result<Document, String> {
    let frames = rows.first().map_or(0, Vec::len);
    let mut images = Vec::new();
    let mut tracks = Vec::new();
    for (layer, row) in rows.iter().enumerate() {
        let numbers: BTreeSet<i64> = row
            .iter()
            .filter_map(|t| t.trim_start_matches('p').parse().ok())
            .collect();
        let cells: Vec<Value> = numbers
            .iter()
            .map(|&n| {
                images.push(sample_image(size, layer, n));
                json!([n, {"image": images.len() - 1, "initial_image": null, "cell_name": null}])
            })
            .collect();
        tracks.push(json!({
            "settings": {"name": names.get(layer).copied().unwrap_or("A"), "visible": true,
                         "opacity": 1.0, "alpha_locked": false, "is_paper": false,
                         "is_draft": false, "color_filter_enabled": false,
                         "color_filter_rgb": null},
            "cells": cells, "hints": [],
        }));
    }
    let frames: Vec<Value> = (0..frames)
        .map(|column| {
            let positions: Vec<Value> = rows
                .iter()
                .enumerate()
                .map(|(layer, row)| {
                    let token = row[column].as_str();
                    let n: Option<i64> = token.trim_start_matches('p').parse().ok();
                    let mut value = json!({
                        "has_content": n.is_some(),
                        "is_blank_key": token == "o" || token == "-",
                        "blank_start": token == "o",
                        "sequence_number": n,
                        "sequence_only": token.starts_with('p'),
                        "tween": null, "tween_member": null,
                    });
                    edit(layer, column, &mut value);
                    value
                })
                .collect();
            json!({"duration": 1, "positions": positions})
        })
        .collect();
    let graph = json!({
        "width": size.0, "height": size.1, "current_frame": 0, "active_layer": 0,
        "tracks": tracks, "frames": frames,
    });
    Document::from_graph(&graph, &images).map_err(crate::i18n::err)
}

fn sample_image((width, height): (usize, usize), layer: usize, number: i64) -> RgbaImage {
    let hue = (number as f64 * 0.17 + layer as f64 * 0.33).fract();
    let (r, g, b) = hsv(hue, 0.6, 0.9);
    let cx = width as f64 * (0.2 + 0.6 * ((number as f64 * 0.13).fract()));
    let cy = height as f64 * (0.3 + 0.1 * layer as f64);
    let radius = height as f64 * 0.25;
    let mut pixels = vec![255u8; width * height * 4];
    for y in 0..height {
        for x in 0..width {
            let (dx, dy) = (x as f64 - cx, y as f64 - cy);
            if dx * dx + dy * dy <= radius * radius {
                let i = (y * width + x) * 4;
                pixels[i..i + 3].copy_from_slice(&[r, g, b]);
            }
        }
    }
    RgbaImage::from_rgba(width, height, &pixels).expect("見本の画像")
}

fn hsv(h: f64, s: f64, v: f64) -> (u8, u8, u8) {
    let i = (h * 6.0).floor();
    let f = h * 6.0 - i;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - f * s), v * (1.0 - (1.0 - f) * s));
    let (r, g, b) = match i as i64 % 6 {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    ((r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8)
}

/// 見本の文書：保持・空キー・空き・トゥイーンの帯・原画の印を含む `frames` コマの3レイヤー。
pub fn sample_document(frames: usize, size: (usize, usize)) -> Result<Document, String> {
    let frames = frames.max(12);
    let mut a = Vec::with_capacity(frames);
    let mut b = Vec::with_capacity(frames);
    let mut c = Vec::with_capacity(frames);
    for column in 0..frames {
        // A：3コマ打ち。24コマごとに○を2コマ。
        a.push(if column % 24 >= 22 {
            if column % 24 == 22 {
                "o".into()
            } else {
                "-".into()
            }
        } else {
            (column / 3 + 1).to_string()
        });
        // B：6コマ打ちで、ところどころ空き。
        b.push(if column % 18 >= 15 {
            ".".into()
        } else {
            (column / 6 + 1).to_string()
        });
        // C：0〜5 がトゥイーンの帯（キー1と中割り2〜6）、その後は2コマ打ち。
        c.push(if column < 6 {
            (column + 1).to_string()
        } else {
            ((column - 6) / 2 + 7).to_string()
        });
    }
    let mut doc = document_from_rows(
        &["C", "B", "A"],
        &[c, b, a],
        size,
        |layer, column, value| {
            if layer == 0 && column == 0 {
                value["tween"] = json!({"id": "sample", "length": 6, "reverse": false,
                                        "mode": "free", "start_points": [],
                                        "final_points": [], "mesh_cols": 4, "mesh_rows": 4,
                                        "mesh_reference_points": []});
            } else if layer == 0 && column < 6 {
                value["tween_member"] = json!("sample");
            }
        },
    )?;
    // 原画の印：A の 1 番と 4 番。
    let a_layer = 2;
    for column in [0, 9] {
        doc.toggle_genga(column, a_layer)
            .map_err(crate::i18n::err)?;
    }
    doc.set_selection_index(0, a_layer)
        .map_err(crate::i18n::err)?;
    Ok(doc)
}

/// 確かめ用：`PMA_TIMELINE_SAMPLE=コマ数` で起動すると、見本の文書を Session の作品として開く
/// （起動の引数で .pman を渡したときは使わない）。大きさは `PMA_TIMELINE_SAMPLE_SIZE=幅x高さ`
/// （既定 160x90）。
pub fn open_sample_from_env(session: &mut Session) -> Result<bool, String> {
    let Some(frames) = std::env::var("PMA_TIMELINE_SAMPLE")
        .ok()
        .and_then(|v| v.parse().ok())
    else {
        return Ok(false);
    };
    let size = std::env::var("PMA_TIMELINE_SAMPLE_SIZE")
        .ok()
        .and_then(|v| {
            let (w, h) = v.split_once('x')?;
            Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
        })
        .unwrap_or((160, 90));
    session.open_document(sample_document(frames, size)?)?;
    Ok(true)
}

// ---------------------------------------------------------------------------
// Tauri の命令
// ---------------------------------------------------------------------------

type SessionArg<'a> = tauri::State<'a, Shared>;

/// 編集の結果：新しい表示と、画面の下に出す文。
#[derive(Serialize)]
pub struct EditResult {
    pub view: TimelineView,
    pub message: Option<String>,
    pub error: bool,
}

/// タイムラインからの操作で文書が変わったときの知らせのもと。
const SOURCE: &str = "timeline";

#[tauri::command]
pub fn timeline_view(state: SessionArg) -> TimelineView {
    state.lock().unwrap().timeline_view()
}

/// 確かめ用の起動の設定（環境変数）。画面が読み込んだあとに当てる。
#[derive(Serialize, Default)]
pub struct DebugOptions {
    /// PMA_TIMELINE_AUTOPLAY：読み込んだら再生する。
    pub autoplay: bool,
    /// PMA_TIMELINE_SCROLL=x,y：表のスクロール位置。
    pub scroll: Option<(f64, f64)>,
    /// PMA_TIMELINE_EXPAND：すべてのレイヤーのサムネイルを開く。
    pub expand: bool,
    /// PMA_TIMELINE_MODE=sequence：連番の表示で開く。
    pub sequence: bool,
}

#[tauri::command]
pub fn timeline_debug_options() -> DebugOptions {
    let var = |name: &str| std::env::var(name).ok();
    DebugOptions {
        autoplay: var("PMA_TIMELINE_AUTOPLAY").is_some(),
        scroll: var("PMA_TIMELINE_SCROLL").and_then(|v| {
            let (x, y) = v.split_once(',')?;
            Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
        }),
        expand: var("PMA_TIMELINE_EXPAND").is_some(),
        sequence: var("PMA_TIMELINE_MODE").as_deref() == Some("sequence"),
    }
}

#[tauri::command]
pub fn timeline_select(
    app: tauri::AppHandle,
    layer: usize,
    column: usize,
    how: String,
) -> Result<TimelineView, String> {
    with_session(&app, SOURCE, |s| {
        s.timeline_select(layer, column, &how)?;
        Ok(s.timeline_view())
    })
}

#[tauri::command]
pub fn timeline_select_rect(
    state: SessionArg,
    from: (usize, usize),
    to: (usize, usize),
) -> TimelineView {
    // Qt と同じく、ドラッグで囲んでも現在コマは押したセルのまま。
    let mut s = state.lock().unwrap();
    s.timeline.select_rect(from, to);
    s.timeline_view()
}

/// 見出しのクリック・ドラッグ（シーク）。選択は今のコマだけにする。
#[tauri::command]
pub fn timeline_set_frame(app: tauri::AppHandle, column: usize) -> Result<TimelineView, String> {
    with_session(&app, SOURCE, |s| {
        s.timeline_set_frame(column)?;
        Ok(s.timeline_view())
    })
}

#[tauri::command]
pub fn timeline_navigate(app: tauri::AppHandle, to: String) -> Result<TimelineView, String> {
    with_session(&app, SOURCE, |s| {
        s.timeline_navigate(&to)?;
        Ok(s.timeline_view())
    })
}

#[tauri::command]
pub fn timeline_edit(app: tauri::AppHandle, edit: Edit) -> EditResult {
    with_session(&app, SOURCE, |s| {
        let (message, error) = match s.timeline_apply(edit) {
            Ok(message) => (message, false),
            Err(message) => (Some(message), true),
        };
        EditResult {
            view: s.timeline_view(),
            message,
            error,
        }
    })
}

#[tauri::command]
pub fn timeline_set_mode(app: tauri::AppHandle, mode: Mode) -> Result<TimelineView, String> {
    with_session(&app, SOURCE, |s| {
        s.timeline_set_mode(mode)?;
        Ok(s.timeline_view())
    })
}

/// 兼用カットのタイムラインを切り替える。
#[tauri::command]
pub fn timeline_switch(app: tauri::AppHandle, index: usize) -> Result<TimelineView, String> {
    with_session(&app, SOURCE, |s| {
        s.timeline_switch(index)?;
        Ok(s.timeline_view())
    })
}

#[tauri::command]
pub fn timeline_set_fps(state: SessionArg, fps: u32) -> TimelineView {
    let mut s = state.lock().unwrap();
    s.timeline.set_fps(fps);
    s.timeline_view()
}

/// 再生範囲の端（`start` か `end`）を動かす。end の列は「このコマまで」の次。
#[tauri::command]
pub fn timeline_set_range(state: SessionArg, edge: String, column: usize) -> TimelineView {
    let mut s = state.lock().unwrap();
    s.timeline_set_range(edge == "end", column);
    s.timeline_view()
}

#[tauri::command]
pub fn timeline_set_options(
    app: tauri::AppHandle,
    state: SessionArg,
    follow_playback: Option<bool>,
    onion: Option<bool>,
) -> TimelineView {
    let mut s = state.lock().unwrap();
    if let Some(follow) = follow_playback {
        s.timeline.follow_playback = follow;
    }
    if let Some(onion) = onion {
        // 【オニオン：onion.rs】表示を作り直して画面に知らせる。
        if s.timeline.onion != onion {
            s.timeline.onion = onion;
            crate::onion::changed(&app, &mut s);
        }
    }
    s.timeline_view()
}

#[tauri::command]
pub fn timeline_normalize_preview(state: SessionArg) -> Vec<NormalizePreview> {
    state.lock().unwrap().timeline_normalize_preview()
}

#[tauri::command]
pub fn timeline_thumbnail(
    state: SessionArg,
    layer: usize,
    column: Option<usize>,
    number: Option<i64>,
    width: usize,
    height: usize,
) -> tauri::ipc::Response {
    let s = state.lock().unwrap();
    tauri::ipc::Response::new(s.timeline_thumbnail(layer, column, number, width, height))
}

/// 再生／停止。再生は別スレッドが経過時間に合わせてコマを進め、合成し直して
/// `document-changed`（`playhead` 付き）で知らせる。
#[tauri::command]
pub fn timeline_play(app: tauri::AppHandle, on: bool) -> TimelineView {
    with_session(&app, SOURCE, |s| {
        if on {
            if let Some(generation) = s.timeline_start_playback() {
                let handle = app.clone();
                std::thread::spawn(move || playback_loop(handle, generation));
            }
        } else if s.timeline.playing {
            s.timeline_stop_playback();
        }
        s.timeline_view()
    })
}

fn playback_loop(app: tauri::AppHandle, generation: u64) {
    use tauri::{Emitter, Manager};
    let state = app.state::<Shared>();
    loop {
        let (interval, tick) = {
            let mut s = state.lock().unwrap();
            // 本来の間隔より細かく確かめ、遅れたら経過時間に追いつく（Qt の advance と同じ）。
            let interval = (500.0 / f64::from(s.timeline.fps)).round().clamp(4.0, 16.0) as u64;
            (interval, s.timeline_playback_tick(generation))
        };
        match tick {
            Err(()) => break,
            Ok(Some(playhead)) => {
                let _ = app.emit("document-changed", playback_change(Some(playhead)));
            }
            Ok(None) => {}
        }
        std::thread::sleep(Duration::from_millis(interval));
    }
    // 止めたときの現在コマを一度知らせる。
    let playhead = state.lock().unwrap().timeline_playhead();
    let _ = app.emit("document-changed", playback_change(Some(playhead)));
}

/// 先読みの係を始める（起動のときに1回）。今のコマの次からのコマの表示とオニオンを1コマずつ
/// ロックの外で作って控える（初めて見るコマで合成が間に合わずに再生のコマが飛ばないように）。
/// 止まっているときは再生を始めてすぐの分だけ。線を描いているあいだは休む。
/// 止まっているときに先読みするコマ数。
const IDLE_PREFETCH_FRAMES: usize = 12;

/// 見え方・作品・オニオンの設定が変わってから、裏で全部のコマを作り始めるまで待つ時間。
const WARM_DELAY: Duration = Duration::from_millis(500);

pub fn start_prefetch(app: tauri::AppHandle) {
    std::thread::spawn(move || prefetch_loop(app));
}

fn prefetch_loop(app: tauri::AppHandle) {
    use tauri::Manager;
    let state = app.state::<Shared>();
    // 裏で全部のコマを作り始めるのは、見え方・作品・オニオンの設定が変わらずに WARM_DELAY
    // たってから（描いているあいだや設定をいじっているあいだに、何度も作り直さない）。
    let mut stable = None;
    loop {
        let (plan, warm, playing) = {
            let mut s = state.lock().unwrap();
            let playing = s.timeline.playing;
            let mut warm = None;
            let plan = if s.wants_prefetch() {
                // 止まっているときは、再生を始めてすぐの分（約 0.5 秒）だけ。
                let ahead = if playing {
                    s.prefetch_lookahead()
                } else {
                    s.prefetch_lookahead().min(IDLE_PREFETCH_FRAMES)
                };
                let frames = s.playback_upcoming(ahead);
                let plan = s.prefetch_plan(&frames);
                let stamp = s.warm_stamp();
                let since = match &stable {
                    Some((last, since)) if *last == stamp => *since,
                    _ => {
                        let now = Instant::now();
                        stable = Some((stamp, now));
                        now
                    }
                };
                // 再生中は作らない（再生の側と CPU を取り合い、1周目が遅くなった）。
                if plan.is_none() && !playing && since.elapsed() >= WARM_DELAY {
                    let frames = s.playback_upcoming(usize::MAX);
                    warm = s.warm_plan(&frames);
                }
                plan
            } else {
                stable = None;
                None
            };
            (plan, warm, playing)
        };
        match (plan, warm) {
            (Some(plan), _) => {
                let done = plan.run();
                state.lock().unwrap().prefetch_store(done);
                if !playing {
                    // 止まっているあいだは、ほかの操作に譲りながら少しずつ作る。
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            (None, Some(warm)) => {
                let done = warm.run();
                state.lock().unwrap().warm_store(done);
                std::thread::sleep(Duration::from_millis(1));
            }
            (None, None) => {
                std::thread::sleep(Duration::from_millis(if playing { 20 } else { 100 }))
            }
        }
    }
}

fn playback_change(playhead: Option<Playhead>) -> Changed {
    Changed {
        frame: true,
        structure: false,
        pixels: false,
        source: "playback",
        playhead,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn rows(rows: &[&str]) -> Vec<Vec<String>> {
        rows.iter()
            .map(|r| r.split_whitespace().map(str::to_owned).collect())
            .collect()
    }

    fn doc_sized(layers: &[&str], size: (usize, usize)) -> Document {
        let names: Vec<String> = (0..layers.len()).map(|i| format!("L{i}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        document_from_rows(&names, &rows(layers), size, |_, _, _| {}).unwrap()
    }

    /// 見本の文書を Session の作品として開く。
    fn state_sized(layers: &[&str], size: (usize, usize)) -> Session {
        let mut s = Session::empty(8, 8);
        s.open_document(doc_sized(layers, size)).unwrap();
        s
    }

    fn state(layers: &[&str]) -> Session {
        state_sized(layers, (8, 4))
    }

    fn fixture(name: &str) -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../fixtures/projects/v2")
            .join(name)
    }

    fn document(s: &Session) -> &Document {
        &s.project.as_ref().unwrap().document
    }

    fn summary(spans: &[SpanView]) -> Vec<(usize, usize, &'static str, String)> {
        spans
            .iter()
            .map(|s| (s.start, s.length, s.kind, s.label.clone()))
            .collect()
    }

    #[test]
    fn sheet_rows_show_spans_and_gaps_top_layer_first() {
        let s = state(&["1 1 . 2 o - o 3", "4 4 4 4 . . . ."]);
        let view = s.timeline_view();
        assert_eq!(view.rows.len(), 2);
        assert_eq!(view.rows[0].layer, 1);
        assert_eq!(view.rows[0].name, "L1");
        let bottom = &view.rows[1];
        assert_eq!(
            summary(&bottom.spans),
            vec![
                (0, 2, "cell", "1".into()),
                (3, 1, "cell", "2".into()),
                (4, 2, "blank", String::new()),
                (6, 1, "blank", String::new()),
                (7, 1, "cell", "3".into()),
            ]
        );
        assert_eq!(
            bottom.gaps,
            vec![GapView {
                start: 2,
                length: 1,
                cross: true
            }]
        );
        assert_eq!(view.frame_count, 8);
        assert_eq!(view.current_column, Some(0));
        assert_eq!(view.selection, vec![(0, 0)]);
    }

    #[test]
    fn tween_groups_become_one_span() {
        let names = ["A"];
        let doc = document_from_rows(&names, &rows(&["1 2 3 4 4"]), (4, 4), |_, column, v| {
            if column == 0 {
                v["tween"] = json!({"id": "t", "length": 3, "reverse": true});
            } else if column < 3 {
                v["tween_member"] = json!("t");
            }
        })
        .unwrap();
        let (spans, _) = sheet_row(&doc, 0);
        assert_eq!(
            spans
                .iter()
                .map(|s| (s.start, s.length, s.tween, s.group))
                .collect::<Vec<_>>(),
            vec![(0, 3, Some("reverse"), true), (3, 2, None, false)]
        );
    }

    #[test]
    fn sequence_mode_shows_numbers_and_follows_the_current_number() {
        // #108：同じ番号が複数のコマにあり、保持中のコマを選んでも、その番号が選ばれる。
        let mut s = state(&["1 1 2 4 4 . 4"]);
        s.timeline_set_mode(Mode::Sequence).unwrap();
        let view = s.timeline_view();
        assert_eq!(view.frame_count, 4);
        assert_eq!(
            summary(&view.rows[0].spans),
            vec![
                (0, 1, "cell", "1".into()),
                (1, 1, "cell", "2".into()),
                (3, 1, "cell", "4".into()),
            ]
        );
        s.timeline.mode = Mode::Sheet;
        let p = s.project.as_mut().unwrap();
        s.timeline.set_frame(&mut p.document, 4, 0).unwrap();
        s.timeline.mode = Mode::Sequence;
        s.timeline.select_current(&p.document);
        assert_eq!(s.timeline_view().current_column, Some(3));
        assert_eq!(s.timeline_view().selection, vec![(0, 3)]);
        // 連番で絵4を選ぶと、シートのコマではなく、4の列を重ねた仮のコマで見る。
        s.timeline_select(0, 3, "replace").unwrap();
        let view = s.timeline_view();
        assert!(view.current >= 7);
        assert_eq!(view.current_column, Some(3));
        // 仮のコマは残らず、配置待ちも無いので、シートへ戻しても履歴には積まない。
        s.timeline_set_mode(Mode::Sheet).unwrap();
        assert_eq!(s.document().unwrap().frame_order().len(), 7);
        assert!(s.history().undo.is_empty());
    }

    #[test]
    fn sequence_columns_show_every_layer_and_follow_edits() {
        let mut s = state(&["1 2", "1 2"]);
        s.timeline_set_mode(Mode::Sequence).unwrap();
        // 列2を選ぶと、両方のレイヤーの2を重ねたコマ。
        s.timeline_select(0, 1, "replace").unwrap();
        let doc = s.document().unwrap();
        let current = s.timeline_view().current;
        assert!(current >= 2);
        assert!(doc.position_cell(current, 0).is_some());
        assert!(doc.position_cell(current, 1).is_some());
        // 上のレイヤーの1の後ろに空きを入れると、上の2は3へ送られ、今は入れた空き（列2）。
        // 仮のコマは作り直され、列2は上の空きと下の2を重ねる。
        s.timeline_apply(Edit::CreateBlank {
            layer: 0,
            column: 0,
        })
        .unwrap();
        let view = s.timeline_view();
        assert_eq!(view.current_column, Some(1));
        let doc = s.document().unwrap();
        assert!(doc.position_cell(view.current, 1).is_some());
        // 列3は上の3（元の2）だけ。
        s.timeline_select(0, 2, "replace").unwrap();
        let view = s.timeline_view();
        let doc = s.document().unwrap();
        assert!(doc.position_cell(view.current, 0).is_some());
        assert!(doc.position_cell(view.current, 1).is_none());
    }

    #[test]
    fn selection_click_shift_and_rect() {
        let mut s = state(&["1 1 1 1", "2 2 2 2"]);
        s.timeline_select(0, 1, "replace").unwrap();
        s.timeline_select(1, 3, "range").unwrap();
        assert_eq!(s.timeline.selection.len(), 6);
        assert_eq!(s.timeline_view().current, 3);
        assert_eq!(s.timeline_view().active_layer, 1);
        s.timeline_select(0, 0, "toggle").unwrap();
        assert_eq!(s.timeline.selection.len(), 7);
        s.timeline.select_rect((0, 0), (0, 1));
        assert_eq!(s.timeline_view().selection, vec![(0, 0), (0, 1)]);
        // 選ぶだけでは履歴に積まない。
        assert!(s.history().undo.is_empty());
    }

    #[test]
    fn navigation_steps_frames_and_keys() {
        let mut s = state(&["1 1 2 2 . 3"]);
        s.timeline_navigate("next_key").unwrap();
        assert_eq!(s.timeline_view().current, 2);
        s.timeline_navigate("next_key").unwrap();
        assert_eq!(s.timeline_view().current, 5);
        s.timeline_navigate("previous").unwrap();
        assert_eq!(s.timeline_view().current, 4);
        s.timeline_navigate("first").unwrap();
        assert_eq!(s.timeline_view().current, 0);
        s.timeline_navigate("last").unwrap();
        // 最後のコマで「次」はコマを延ばす（advance_frame）。
        s.timeline_navigate("next").unwrap();
        assert_eq!(s.timeline_view().sheet_frames, 7);
        assert_eq!(s.timeline_view().current, 6);
        assert_eq!(s.summary().frames, 7);
    }

    #[test]
    fn edits_go_through_the_app_history_with_qt_labels() {
        let mut s = state(&["1 1 2 2"]);
        s.timeline_apply(Edit::ExtendExposure {
            layer: 0,
            column: 0,
        })
        .unwrap();
        assert_eq!(
            summary(&s.timeline_view().rows[0].spans),
            vec![(0, 3, "cell", "1".into()), (3, 2, "cell", "2".into())]
        );
        s.timeline_apply(Edit::ResizeExposure {
            layer: 0,
            key_column: 3,
            boundary: 4,
            left: true,
        })
        .unwrap();
        assert_eq!(s.timeline_view().rows[0].spans[1].start, 4);
        s.timeline_apply(Edit::AddLayer).unwrap();
        assert_eq!(
            s.history().undo,
            vec![
                LABEL_EXPOSURE.to_string(),
                LABEL_DOCUMENT.to_string(),
                LABEL_LAYERS.to_string()
            ]
        );
        assert!(s.timeline_view().can_undo);
        // アプリの取り消しで、タイムラインの表示も戻る。
        assert!(s.undo().unwrap());
        assert_eq!(s.timeline_view().rows.len(), 1);
        assert!(s.undo().unwrap());
        assert!(s.undo().unwrap());
        assert_eq!(
            summary(&s.timeline_view().rows[0].spans),
            vec![(0, 2, "cell", "1".into()), (2, 2, "cell", "2".into())]
        );
        assert!(s.timeline_view().can_redo);
        assert!(s.redo().unwrap());
        assert_eq!(s.timeline_view().rows[0].spans[0].length, 3);
        assert_eq!(s.history().redo.len(), 2);
    }

    #[test]
    fn failed_or_empty_edits_leave_document_and_history_unchanged() {
        let mut s = state(&["1 1 . . . .", "2 2 2 . . ."]);
        s.timeline_apply(Edit::ToggleGenga {
            layer: 0,
            column: 0,
        })
        .unwrap();
        let history = s.history();
        let spans = summary(&s.timeline_view().rows[1].spans);
        let selection = s.timeline.selection.clone();
        // 控えたセルが無い：失敗。
        assert_eq!(
            s.timeline_apply(Edit::PasteClip {
                layer: 0,
                column: 3
            }),
            Err("貼り付けられるセルがありません。".into())
        );
        // すべてのレイヤーは消せない：失敗。
        assert!(s
            .timeline_apply(Edit::DeleteLayers { layers: vec![0, 1] })
            .is_err());
        // 分割できない位置：失敗。
        assert!(s
            .timeline_apply(Edit::SplitClip {
                layer: 0,
                column: 0
            })
            .is_err());
        // 動かす先が同じ：何もしない。
        s.timeline_apply(Edit::MoveSelection {
            anchor_layer: 0,
            anchor_column: 0,
            to_layer: 0,
            to_column: 0,
        })
        .unwrap();
        // コピー・表示・選択は履歴に積まない。
        s.timeline_apply(Edit::CopyClip {
            layer: 0,
            column: 0,
        })
        .unwrap();
        s.timeline_apply(Edit::SetVisible {
            layer: 1,
            visible: false,
        })
        .unwrap();
        s.timeline_apply(Edit::SelectLayer { layer: 1 }).unwrap();
        assert_eq!(s.history(), history);
        assert_eq!(summary(&s.timeline_view().rows[1].spans), spans);
        assert!(!s.timeline_view().rows[0].visible);
        assert_eq!(s.timeline_view().active_layer, 1);
        assert_ne!(s.timeline.selection, selection);
    }

    #[test]
    fn sweeping_eyes_and_planes_sets_every_layer_to_one_value() {
        // 目をなぞる（#198）：何枚かをまとめて同じ値にし、履歴には積まない。
        let mut s = state(&["1 1 . .", "2 2 . .", "3 3 . ."]);
        let history = s.history();
        s.timeline_apply(Edit::SetVisible {
            layer: 1,
            visible: false,
        })
        .unwrap();
        s.timeline_apply(Edit::SetVisibleLayers {
            layers: vec![0, 1, 2],
            visible: false,
        })
        .unwrap();
        assert!(s.timeline_view().rows.iter().all(|r| !r.visible));
        s.timeline_apply(Edit::SetVisibleLayers {
            layers: vec![2, 0],
            visible: true,
        })
        .unwrap();
        let shown: Vec<_> = s
            .timeline_view()
            .rows
            .iter()
            .map(|r| (r.layer, r.visible))
            .collect();
        assert!(
            shown.contains(&(0, true)) && shown.contains(&(1, false)) && shown.contains(&(2, true))
        );
        assert_eq!(s.history(), history);

        // 「主」「彩」も同じ（すでにその値の行はそのまま）。
        crate::view::set_planes(&mut s, &[0, 1], "line", false).unwrap();
        crate::view::set_planes(&mut s, &[1, 2], "line", false).unwrap();
        let rows = s.timeline_view().rows;
        assert!(rows.iter().all(|r| !r.line_plane));
        assert!(rows.iter().all(|r| r.paint_plane));
        crate::view::set_planes(&mut s, &[0, 1, 2], "line", true).unwrap();
        assert!(s.view.planes.is_empty());
        assert!(crate::view::set_planes(&mut s, &[0], "other", true).is_err());
        assert!(crate::view::set_planes(&mut s, &[9], "line", true).is_err());
    }

    #[test]
    fn frame_change_and_undo_recompose_the_display() {
        // 番号ごとに位置の違う丸の絵。コマ 0 は絵 1、コマ 1 は絵 2。
        let mut s = state_sized(&["1 2 2"], (32, 16));
        let first = s.display.rgba().to_vec();
        assert_eq!((s.display.width(), s.display.height()), (32, 16));
        s.timeline_set_frame(1).unwrap();
        let second = s.display.rgba().to_vec();
        assert_ne!(first, second);
        // アプリのコマ送り（Session::set_frame）でも同じ表示になり、選択も追う。
        s.set_frame(0).unwrap();
        assert_eq!(s.display.rgba(), &first[..]);
        assert_eq!(s.timeline_view().selection, vec![(0, 0)]);
        // 絵 1 を伸ばすと、コマ 1 にも絵 1 が出る。取り消すと絵 2 に戻る。
        s.timeline_set_frame(1).unwrap();
        s.timeline_apply(Edit::ExtendExposure {
            layer: 0,
            column: 0,
        })
        .unwrap();
        s.timeline_set_frame(1).unwrap();
        assert_eq!(s.display.rgba(), &first[..]);
        // 取り消すと、伸ばす前の文書（今のコマ 1、絵 2）に戻る。
        assert!(s.undo().unwrap());
        assert_eq!(s.summary().frame, 1);
        assert_eq!(s.display.rgba(), &second[..]);
        // 変わったところの知らせ。
        let before = s.mark();
        assert!(s.changes_since(before, "timeline").is_none());
        s.timeline_navigate("first").unwrap();
        let changed = s.changes_since(before, "timeline").unwrap();
        assert!(changed.frame && !changed.structure && !changed.pixels);
        let before = s.mark();
        s.timeline_apply(Edit::AddLayer).unwrap();
        assert!(s.changes_since(before, "timeline").unwrap().structure);
    }

    #[test]
    fn fixture_projects_open_in_the_timeline_and_share_the_history() {
        let mut s = Session::empty(8, 8);
        s.open(&fixture("basic-bank-sheet.pman")).unwrap();
        let sum = s.summary();
        let view = s.timeline_view();
        assert!(view.loaded);
        assert_eq!(view.rows.len(), sum.layers);
        assert_eq!(view.sheet_frames, sum.frames);
        s.timeline_apply(Edit::AddLayer).unwrap();
        assert_eq!(s.summary().layers, sum.layers + 1);
        assert_eq!(s.history().undo, vec![LABEL_LAYERS.to_string()]);
        assert!(s.undo().unwrap());
        assert_eq!(s.timeline_view().rows.len(), sum.layers);
        for name in [
            "paper-draft.pman",
            "pending-compat.pman",
            "tween-initial-display.pman",
        ] {
            s.open(&fixture(name)).unwrap();
            assert!(s.timeline_view().loaded, "{name}");
            assert!(s.history().undo.is_empty(), "{name}");
        }
    }

    #[test]
    fn group_drag_moves_selected_blocks() {
        let mut s = state(&["1 1 . . .", "2 . . . ."]);
        s.timeline.select_rect((0, 0), (1, 0));
        s.timeline_apply(Edit::MoveSelection {
            anchor_layer: 0,
            anchor_column: 0,
            to_layer: 0,
            to_column: 2,
        })
        .unwrap();
        let view = s.timeline_view();
        assert_eq!(view.rows[1].spans[0].start, 2);
        assert_eq!(view.rows[0].spans[0].start, 2);
        assert_eq!(view.selection, vec![(0, 2), (1, 2)]);
        assert_eq!(s.history().undo, vec![LABEL_DOCUMENT.to_string()]);
        // 範囲外へは動かさず、履歴も積まない。
        let error = s.timeline_apply(Edit::MoveSelection {
            anchor_layer: 0,
            anchor_column: 2,
            to_layer: 0,
            to_column: 0,
        });
        assert!(error.is_err() || s.history().undo.len() == 2);
        if error.is_err() {
            assert_eq!(s.history().undo.len(), 1);
        }
    }

    #[test]
    fn clipboard_copy_paste_and_messages() {
        let mut s = state(&["1 1 . . . ."]);
        s.timeline_apply(Edit::CopyClip {
            layer: 0,
            column: 1,
        })
        .unwrap();
        s.timeline_apply(Edit::PasteClip {
            layer: 0,
            column: 3,
        })
        .unwrap();
        assert_eq!(
            summary(&s.timeline_view().rows[0].spans),
            vec![(0, 2, "cell", "1".into()), (3, 2, "cell", "1".into())]
        );
        assert!(s.timeline_view().clipboard);
        assert_eq!(s.history().undo, vec![LABEL_DOCUMENT.to_string()]);
    }

    #[test]
    fn genga_and_inbetweens_from_the_menu() {
        let mut s = state(&["1 1 1 1 2 2"]);
        s.timeline_apply(Edit::ToggleGenga {
            layer: 0,
            column: 0,
        })
        .unwrap();
        s.timeline_apply(Edit::ToggleGenga {
            layer: 0,
            column: 4,
        })
        .unwrap();
        assert!(s.timeline_view().rows[0].spans[0].genga);
        let message = s
            .timeline_apply(Edit::Inbetween {
                layer: 0,
                column: 0,
                count: 1,
            })
            .unwrap()
            .unwrap();
        assert!(message.contains("1枚"));
        assert_eq!(s.timeline_view().rows[0].spans[1].kind, "blank");
        assert_eq!(s.timeline_view().rows[0].spans[1].start, 2);
        assert_eq!(s.history().undo.len(), 3);
    }

    #[test]
    fn add_inbetween_splits_the_hold_without_genga() {
        let mut s = state(&["1 1 1 2 2 2"]);
        let message = s
            .timeline_apply(Edit::AddInbetween {
                layer: 0,
                column: 1,
                count: 1,
            })
            .unwrap()
            .unwrap();
        assert!(message.contains("1枚"));
        let spans = &s.timeline_view().rows[0].spans;
        assert_eq!(spans[1].kind, "blank");
        assert_eq!(spans[1].start, 1);
        // 3コマの絵には2枚まで。
        assert!(s
            .timeline_apply(Edit::AddInbetween {
                layer: 0,
                column: 3,
                count: 3,
            })
            .is_err());
        s.timeline_apply(Edit::AddInbetween {
            layer: 0,
            column: 3,
            count: 2,
        })
        .unwrap();
        let starts: Vec<_> = s.timeline_view().rows[0]
            .spans
            .iter()
            .map(|span| (span.kind, span.start))
            .collect();
        assert_eq!(starts[3..], [("blank", 4), ("blank", 5)]);
    }

    #[test]
    fn layer_edits_follow_python() {
        let mut s = state(&["1", "2", "3"]);
        // 画面の行 0（一番上、レイヤー 2）を一番下へ。
        s.timeline_apply(Edit::MoveLayerRows {
            rows: vec![0],
            to_row: 2,
        })
        .unwrap();
        let names: Vec<_> = s
            .timeline_view()
            .rows
            .iter()
            .map(|r| r.name.clone())
            .collect();
        assert_eq!(names, vec!["L1", "L0", "L2"]);
        s.timeline_apply(Edit::RenameLayer {
            layer: 0,
            name: "  ".into(),
        })
        .unwrap();
        assert_eq!(s.timeline_view().rows[2].name, "A");
        s.timeline_apply(Edit::ToggleDraft { layers: vec![0, 1] })
            .unwrap();
        assert!(s.timeline_view().rows[2].draft && s.timeline_view().rows[1].draft);
        assert!(s
            .timeline_apply(Edit::DeleteLayers {
                layers: vec![0, 1, 2]
            })
            .is_err());
        s.timeline_apply(Edit::DuplicateLayers { layers: vec![1] })
            .unwrap();
        assert_eq!(s.timeline_view().rows.len(), 4);
        s.timeline_apply(Edit::DeleteLayers { layers: vec![3] })
            .unwrap();
        let undo = s.history().undo;
        assert_eq!(undo.last().map(String::as_str), Some(LABEL_LAYERS));
        s.timeline_apply(Edit::SetVisible {
            layer: 0,
            visible: false,
        })
        .unwrap();
        assert_eq!(s.history().undo, undo);
    }

    #[test]
    fn playback_advances_within_the_range_recomposes_and_wraps() {
        let mut s = state_sized(&["1 1 2 2 3 3"], (16, 8));
        s.timeline_set_range(false, 2);
        s.timeline_set_range(true, 5);
        assert_eq!(s.timeline_view().range, (2, 5));
        let generation = s.timeline_start_playback().unwrap();
        assert_eq!(s.timeline_view().current, 2);
        // 経過時間を進めたことにして、刻みを当てる（24fps で 0.5 秒 = 12 コマ）。
        s.timeline.clock.started -= Duration::from_millis(500);
        let playhead = s.timeline_playback_tick(generation).unwrap().unwrap();
        // 範囲は 2..5 の 3 コマ。12 コマ進むとちょうど一周して 2 へ戻る。
        assert_eq!(playhead.current, 2);
        assert_eq!(playhead.column, Some(playhead.current));
        // 1コマずつ進め、表示がそのコマの合成になっていることを確かめる。
        for _ in 0..3 {
            s.timeline.clock.started -= Duration::from_millis(42);
            let Some(playhead) = s.timeline_playback_tick(generation).unwrap() else {
                continue;
            };
            let expected = pma_core::compose::composite(
                document(&s),
                playhead.current,
                &pma_core::compose::DisplayOptions::default(),
                pma_core::compose::Background::White,
            )
            .unwrap()
            .to_straight_bytes();
            assert_eq!(s.display.rgba(), &expected[..]);
        }
        // 範囲の 3 コマは控えにある（同じ絵 2 のコマ 2・3 は画素を共有する）。
        assert!(s.cached_frames() >= 2);
        s.timeline_stop_playback();
        assert!(s.timeline_playback_tick(generation).is_err());
        assert!(s.history().undo.is_empty());
    }

    #[test]
    fn late_playback_stops_at_the_furthest_prepared_frame_and_catches_up() {
        let mut s = state_sized(&["1 2 3 4 5 6 7 8"], (16, 8));
        // コマ 3 だけを先に合成しておく（先読みしたことにする）。
        s.set_frame(3).unwrap();
        s.set_frame(0).unwrap();
        let generation = s.timeline_start_playback().unwrap();
        let current = s.timeline_view().current;
        assert!(!s.frame_prepared(current + 4));
        // 5 コマ分遅れた。間のコマで用意のあるのは 3 だけなので、3 で止まる。
        s.timeline.clock.started -= Duration::from_millis(5 * 1000 / 24 + 5);
        let playhead = s.timeline_playback_tick(generation).unwrap().unwrap();
        assert_eq!(playhead.current, 3);
        // 時計は進めていないが、残りの 2 コマ分で追いつく（用意が無いので、ここで作る）。
        let playhead = s.timeline_playback_tick(generation).unwrap().unwrap();
        assert_eq!(playhead.current, 5);
        assert!(s.timeline_playback_tick(generation).unwrap().is_none());
        s.timeline_stop_playback();
    }

    #[test]
    fn mode_switch_places_pending_and_normalize_counts() {
        let mut s = state(&["3 1 2 p4"]);
        assert_eq!(s.timeline_view().normalize_pending, 3);
        s.timeline_set_mode(Mode::Sequence).unwrap();
        assert_eq!(s.timeline_view().frame_count, 4);
        s.timeline_set_mode(Mode::Sheet).unwrap();
        assert!(!document(&s).has_pending_positions());
        // 配置待ちを置いたのは「全体編集」として取り消せる。
        assert_eq!(s.history().undo, vec![LABEL_DOCUMENT.to_string()]);
        let preview = s.timeline_normalize_preview();
        assert_eq!(preview[0].changes, vec![(3, 1), (1, 2), (2, 3)]);
        s.timeline_apply(Edit::Normalize { layers: vec![0] })
            .unwrap();
        assert_eq!(s.timeline_view().normalize_pending, 0);
    }

    #[test]
    fn sample_document_and_thumbnail() {
        let mut s = Session::empty(8, 8);
        s.open_document(sample_document(72, (160, 90)).unwrap())
            .unwrap();
        let view = s.timeline_view();
        assert_eq!(view.rows.len(), 3);
        assert_eq!(view.sheet_frames, 72);
        assert!(view.rows[2].spans[0].tween.is_some());
        assert!(view.rows[0].spans[0].genga);
        assert_eq!((s.display.width(), s.display.height()), (160, 90));
        let thumb = s.timeline_thumbnail(2, Some(0), None, 40, 40);
        assert_eq!(&thumb[0..4], &40u32.to_le_bytes());
        assert_eq!(&thumb[4..8], &23u32.to_le_bytes());
        assert_eq!(thumb.len(), 8 + 40 * 23 * 4);
        // 長いカットでも組み立てられる。
        s.open_document(sample_document(3000, (16, 9)).unwrap())
            .unwrap();
        assert_eq!(s.timeline_view().sheet_frames, 3000);
    }
}
