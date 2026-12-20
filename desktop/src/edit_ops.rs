//! 編集メニューの操作のうち、窓を出してから文書へ書くもの（Qt 版 main_window.py の
//! resize_doc、main_window_initial_state.py の keep・clear、main_window_line_ops.py の
//! tidy_lines_dialog の画面の側）。
//!
//! 計算は pma-core（`Document::resize_canvas`・`initial_state_cells`・
//! `keep_initial_state`・`clear_initial_state`・`image_ops::line_tidy`・`tools::scope`）。
//! ここは Qt と同じ名前で履歴に積み、Qt と同じ言葉で知らせる。

use crate::i18n::{t, tf};
use crate::session::{current_index, Session, Shared};
use pma_core::compose::PremulImage;
use pma_core::document::import_commands::Anchor;
use pma_core::export::thumbnail::thumbnail_image;
use pma_core::image::Rect;
use pma_core::image_ops::line_tidy::{self, band::BandOptions, PreviewOptions};
use pma_core::image_ops::MaskRef;
use pma_core::reference_scan::Progress;
use pma_core::tools::{bucket, scope};
use serde::Serialize;
use tauri::ipc::Response;
use tauri::{AppHandle, State};

fn err(e: impl ToString) -> String {
    crate::i18n::msg(&e.to_string())
}

// ---------------------------------------------------------------------------
// キャンバスサイズの変更（resize_doc）
// ---------------------------------------------------------------------------

/// Qt の DocUndo（push_doc_undo）の名前。
const DOC_LABEL: &str = "全体編集";

/// キャンバスの大きさを変える（元の絵を `anchor` の位置に置き、はみ出す分は切る）。
/// Undo 1回「全体編集」。Qt の replace_doc(preserve=True) と同じく、今のコマ・レイヤーは
/// 先頭に戻し、選択範囲を解く。
pub fn resize_canvas(
    s: &mut Session,
    width: usize,
    height: usize,
    anchor: Anchor,
) -> Result<bool, String> {
    let max = pma_core::import::image::MAX_IMAGE_DIMENSION;
    if !(64..=max).contains(&width) || !(64..=max).contains(&height) {
        return Err(tf(
            "キャンバスの大きさは 64〜{max}px です。",
            &[("max", &max)],
        ));
    }
    let changed = s.edit_with(Some(DOC_LABEL), |doc, _| {
        let resized = doc.resize_canvas_at(width, height, anchor).map_err(err)?;
        let moved = current_index(doc) != (0, 0);
        if doc.track_order().is_empty() || doc.frame_order().is_empty() {
            return Ok((resized, resized));
        }
        doc.set_selection_index(0, 0).map_err(err)?;
        Ok((resized, resized || moved))
    })?;
    s.tools.selection.clear();
    Ok(changed)
}

#[tauri::command]
/// `anchor` は [横, 縦]（0 が左・上、1 が中央、2 が右・下）。無ければ左上。
pub fn edit_resize_canvas(
    app: AppHandle,
    width: usize,
    height: usize,
    anchor: Option<[u8; 2]>,
) -> Result<bool, String> {
    let [x, y] = anchor.unwrap_or([0, 0]);
    let anchor = Anchor::new(x, y).ok_or_else(|| t("基準の位置が不正です。"))?;
    crate::with_session(&app, "edit", |s| resize_canvas(s, width, height, anchor))
}

/// 今のキャンバスの大きさ（窓の初めの値）。
#[tauri::command]
pub fn edit_canvas_size(session: State<Shared>) -> Option<(usize, usize)> {
    let s = session.lock().unwrap();
    s.project.as_ref().map(|p| p.document.size())
}

/// キャンバスサイズの変更の窓に出す、今の表示を長辺 `max` 以下へ縮めた絵。
/// 先頭 8 バイトに幅・高さ（u32 LE）、続けて RGBA。開いていなければ 8 バイトの 0。
#[tauri::command]
pub fn edit_canvas_preview(session: State<Shared>, max: usize) -> Response {
    let s = session.lock().unwrap();
    Response::new(canvas_preview(&s, max))
}

fn canvas_preview(s: &Session, max: usize) -> Vec<u8> {
    let image = &s.display;
    let rect = Rect {
        x: 0,
        y: 0,
        width: image.width(),
        height: image.height(),
    };
    let small = (s.project.is_some() && rect.width > 0 && rect.height > 0)
        .then(|| PremulImage::from_image_rect(image, rect).ok())
        .flatten()
        .and_then(|p| thumbnail_image(&p, max.clamp(16, 1024)).ok());
    let Some(small) = small else {
        return vec![0; 8];
    };
    let mut out = Vec::with_capacity(8 + small.width() * small.height() * 4);
    out.extend_from_slice(&(small.width() as u32).to_le_bytes());
    out.extend_from_slice(&(small.height() as u32).to_le_bytes());
    out.extend_from_slice(&small.to_straight_bytes());
    out
}

// ---------------------------------------------------------------------------
// 色塗り前の初期状態（InitialStateController.keep・clear）
// ---------------------------------------------------------------------------

/// 初期状態の操作の結果：尋ねる文（題名, 本文）か、知らせ。
#[derive(Clone, Debug, Default, Serialize)]
pub struct InitialOutcome {
    pub confirm: Option<(String, String)>,
    pub message: Option<String>,
    /// 消した（画面は「初期状態と見比べる」を外す）。
    pub cleared: bool,
}

impl InitialOutcome {
    fn say(message: String) -> Self {
        Self {
            message: Some(message),
            ..Self::default()
        }
    }
}

/// 今の絵を初期状態として保持する（`keep(confirm=True)`）。すでに保持しているセルが
/// あれば、`confirmed` でない限り上書きしてよいか尋ねる。Qt も履歴に積まない。
pub fn keep_initial_state(s: &mut Session, confirmed: bool) -> Result<InitialOutcome, String> {
    let doc = &s
        .project
        .as_ref()
        .ok_or_else(|| t("作品を開いていません"))?
        .document;
    let cells = doc.initial_state_cells().map_err(err)?;
    if cells.is_empty() {
        return Ok(InitialOutcome::say(t(
            "初期状態として保持できるセルがありません。",
        )));
    }
    let kept = doc.count_initial_state(&cells);
    if kept > 0 && !confirmed {
        return Ok(InitialOutcome {
            confirm: Some((
                t("今の絵を初期状態として保持"),
                tf(
                    "{count}セルはすでに色塗り前の初期状態を保持しています。今の絵で上書きしますか？\n塗ったあとの絵で上書きすると、色塗り前の状態には戻せなくなります。",
                    &[("count", &kept)],
                ),
            )),
            ..InitialOutcome::default()
        });
    }
    let count = s.edit_with(None, |doc, _| {
        let count = doc.keep_initial_state(&cells).map_err(err)?;
        Ok((count, true))
    })?;
    Ok(InitialOutcome::say(tf(
        "{count}セルを色塗り前の初期状態として保持しました。保存するとプロジェクトに入ります。",
        &[("count", &count)],
    )))
}

/// 保持した初期状態を消す（`clear`）。`confirmed` でなければ尋ねる。Qt も履歴に積まない。
pub fn clear_initial_state(s: &mut Session, confirmed: bool) -> Result<InitialOutcome, String> {
    let doc = &s
        .project
        .as_ref()
        .ok_or_else(|| t("作品を開いていません"))?
        .document;
    let cells = doc.initial_state_cells().map_err(err)?;
    let kept = doc.count_initial_state(&cells);
    if kept == 0 {
        return Ok(InitialOutcome::say(t(
            "色塗り前の初期状態を保持していません。",
        )));
    }
    if !confirmed {
        return Ok(InitialOutcome {
            confirm: Some((
                t("保持した初期状態を消す"),
                tf(
                    "{count}セルで保持している色塗り前の初期状態を消しますか？",
                    &[("count", &kept)],
                ),
            )),
            ..InitialOutcome::default()
        });
    }
    s.edit_with(None, |doc, _| {
        doc.clear_initial_state(&cells).map_err(err)?;
        Ok(((), true))
    })?;
    Ok(InitialOutcome {
        message: Some(tf(
            "{count}セルの初期状態を消しました。",
            &[("count", &kept)],
        )),
        cleared: true,
        ..InitialOutcome::default()
    })
}

/// `kind`：keep / clear。
#[tauri::command]
pub fn edit_initial_state(
    app: AppHandle,
    kind: String,
    confirmed: bool,
) -> Result<InitialOutcome, String> {
    crate::with_session(&app, "edit", |s| match kind.as_str() {
        "keep" => keep_initial_state(s, confirmed),
        "clear" => clear_initial_state(s, confirmed),
        other => Err(format!("知らない初期状態の操作：{other}")),
    })
}

// ---------------------------------------------------------------------------
// 線整え…（tidy_lines_dialog）
// ---------------------------------------------------------------------------

/// 窓の選び：線の幅（0.1px 単位）・整えの強さ・範囲・アンチの見え方（プレビューだけ）。
#[derive(Clone, Debug, serde::Deserialize)]
pub struct TidyForm {
    pub width: i64,
    pub strength: i64,
    pub all_frames: bool,
    pub in_selection: bool,
    #[serde(default)]
    pub anti: bool,
}

/// 設定の値（線の幅は 0.1px 単位）から、帯で整える選びを作る。範囲の外は丸める。
pub fn band_options(width: i64, strength: i64) -> BandOptions {
    BandOptions {
        width: width.clamp(10, 30) as f32 / 10.0,
        strength: strength.clamp(0, 100) as u8,
    }
}

impl TidyForm {
    fn method(&self) -> BandOptions {
        band_options(self.width, self.strength)
    }
}

/// 窓を開く前の確かめ。
#[derive(Clone, Debug, Serialize)]
pub struct TidyDialog {
    /// 整える線の色が無いときの知らせ（窓は出さない）。
    pub message: Option<String>,
    /// 選択範囲がある（範囲の既定を「選択範囲（今のコマ）」にする）。
    pub has_selection: bool,
    /// 前回の線の幅（0.1px 単位）と整えの強さ。
    pub width: i64,
    pub strength: i64,
}

/// 線整えの対象色（`tidy_line_colours`）：使用色パネルで選んだ色。無ければ今のコマの線の色。
fn tidy_colours(s: &Session) -> Result<Vec<[u8; 3]>, String> {
    let doc = &s
        .project
        .as_ref()
        .ok_or_else(|| t("作品を開いていません"))?
        .document;
    let (frame, layer) = current_index(doc);
    let image = bucket::position_image(doc, frame, layer).map_err(err)?;
    let selected = crate::paint_ops::used_selection(s);
    Ok(line_tidy::tidy_line_colours(&image, &selected))
}

const NO_COLOURS: &str = "線整え：整える線の色がありません。使用色パネルで線の色を選んでください。";

#[tauri::command]
pub fn edit_tidy_dialog(session: State<Shared>) -> Result<TidyDialog, String> {
    let s = session.lock().unwrap();
    let colours = tidy_colours(&s)?;
    Ok(TidyDialog {
        message: colours.is_empty().then(|| t(NO_COLOURS)),
        has_selection: s.tools.selection.selection().is_some(),
        width: s.tools.settings.line_tidy_width,
        strength: s.tools.settings.line_tidy_strength,
    })
}

/// 選んだ範囲のマスク（選択範囲の中だけのとき）。
fn tidy_region(s: &Session, form: &TidyForm) -> Option<Vec<u8>> {
    form.in_selection
        .then(|| crate::paint_ops::selection_mask(s))
        .flatten()
}

/// プレビュー（`line_tidy_preview`）。[足す u32][消す u32][幅 u32][高さ u32][RGBA]。
/// 直す所が無ければ幅・高さが 0。
#[tauri::command]
pub fn edit_tidy_preview(session: State<Shared>, form: TidyForm) -> Result<Response, String> {
    let s = session.lock().unwrap();
    let colours = tidy_colours(&s)?;
    let doc = &s
        .project
        .as_ref()
        .ok_or_else(|| t("作品を開いていません"))?
        .document;
    let (frame, layer) = current_index(doc);
    let image = bucket::position_image(doc, frame, layer).map_err(err)?;
    let region = tidy_region(&s, &form);
    let mask = region.as_deref().map(|data| MaskRef {
        data,
        width: image.width(),
        height: image.height(),
    });
    let preview = line_tidy::tidy_preview(
        &image,
        &colours,
        form.method(),
        mask,
        PreviewOptions {
            anti: form.anti,
            ..PreviewOptions::default()
        },
    )
    .map_err(err)?;
    let mut out = Vec::new();
    match preview {
        Some(p) => {
            for v in [p.added, p.removed, p.image.width(), p.image.height()] {
                out.extend_from_slice(&(v as u32).to_le_bytes());
            }
            out.extend_from_slice(p.image.rgba());
        }
        None => out.extend_from_slice(&[0; 16]),
    }
    Ok(Response::new(out))
}

/// 線を整える（`tidy_lines`）。今のコマ／すべてのコマ、Undo 1回「線整え」。知らせを返す。
pub fn tidy_lines(s: &mut Session, form: &TidyForm) -> Result<String, String> {
    let colours = tidy_colours(s)?;
    if colours.is_empty() {
        return Ok(t(NO_COLOURS));
    }
    let region = tidy_region(s, form);
    let doc = &s
        .project
        .as_ref()
        .ok_or_else(|| t("作品を開いていません"))?
        .document;
    let (frame, layer) = current_index(doc);
    let cells = scope::scope_cells(doc, frame, layer, form.all_frames).map_err(err)?;
    let mut outcome = scope::TidyOutcome::default();
    s.edit_with(Some("線整え"), |doc, _| {
        outcome = scope::tidy_lines(
            doc,
            &cells,
            &colours,
            form.method().into(),
            region.as_deref(),
            &mut Progress::default(),
        )
        .map_err(err)?;
        Ok(((), outcome.scope.changed_cells > 0))
    })?;
    if outcome.scope.changed_cells == 0 {
        return Ok(t("線整え：直す所はありませんでした。"));
    }
    s.touch_pixels();
    Ok(tf(
        "線整え：{cells}セルで{added}px足し、{removed}px消しました。",
        &[
            ("cells", &outcome.scope.changed_cells),
            ("added", &outcome.added),
            ("removed", &outcome.removed),
        ],
    ))
}

#[tauri::command]
pub fn edit_tidy_apply(app: AppHandle, form: TidyForm) -> Result<String, String> {
    crate::with_session(&app, "paint", |s| tidy_lines(s, &form))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Session {
        let mut s = Session::unloaded(8, 8);
        s.new_document(80, 70).unwrap();
        s
    }

    #[test]
    fn resize_canvas_records_one_undo_and_rejects_small_sizes() {
        let mut s = sample();
        assert!(resize_canvas(&mut s, 10, 70, Anchor::TOP_LEFT).is_err());
        assert!(resize_canvas(&mut s, 100, 64, Anchor::TOP_LEFT).unwrap());
        assert_eq!(s.project.as_ref().unwrap().document.size(), (100, 64));
        assert_eq!(s.history().undo.len(), 1);
        assert!(!resize_canvas(&mut s, 100, 64, Anchor::TOP_LEFT).unwrap());
        assert_eq!(s.history().undo.len(), 1);
        s.undo().unwrap();
        assert_eq!(s.project.as_ref().unwrap().document.size(), (80, 70));
    }

    #[test]
    fn canvas_preview_fits_the_long_side() {
        assert_eq!(canvas_preview(&Session::unloaded(80, 70), 64), vec![0; 8]);
        let s = sample();
        let out = canvas_preview(&s, 64);
        let w = u32::from_le_bytes(out[0..4].try_into().unwrap()) as usize;
        let h = u32::from_le_bytes(out[4..8].try_into().unwrap()) as usize;
        // 80x70 の作品。
        assert_eq!((w, h), (64, 56));
        assert_eq!(out.len(), 8 + w * h * 4);
    }

    #[test]
    fn keep_asks_before_overwriting_and_clear_asks_first() {
        let mut s = sample();
        // 新しい文書の空の絵は保持できない。
        let out = keep_initial_state(&mut s, false).unwrap();
        assert!(out.message.is_some() && out.confirm.is_none());
        let out = clear_initial_state(&mut s, false).unwrap();
        assert_eq!(
            out.message.as_deref(),
            Some("色塗り前の初期状態を保持していません。")
        );
        assert!(s.history().undo.is_empty());
    }

    #[test]
    fn band_options_come_from_tenths_and_are_clamped() {
        let o = band_options(15, 50);
        assert_eq!((o.width, o.strength), (1.5, 50));
        let o = band_options(99, -5);
        assert_eq!((o.width, o.strength), (3.0, 0));
    }

    #[test]
    fn the_dialog_tidies_a_drawn_line_with_the_band_and_records_one_undo() {
        use crate::session::{Point, StrokeTool};
        let mut s = sample();
        let tool = StrokeTool {
            size: Some(3.0),
            color: Some([0, 0, 0]),
            eraser: false,
            stabilizer: Some(0),
            zoom: 1.0,
        };
        let pt = |x: f64, y: f64| Point {
            x,
            y,
            pressure: 1.0,
            pen: false,
            time: 0.0,
        };
        s.stroke_begin(&tool, pt(8.5, 10.5)).unwrap();
        s.stroke_move(&[pt(40.5, 22.5), pt(70.5, 30.5)]).unwrap();
        s.stroke_end(None).unwrap();
        crate::colors::sync(&mut s);
        let undo = s.history().undo.len();
        let form = |strength| TidyForm {
            width: 15,
            strength,
            all_frames: false,
            in_selection: false,
            anti: false,
        };
        // 強さ 0 は何も変えない。
        tidy_lines(&mut s, &form(0)).unwrap();
        assert_eq!(s.history().undo.len(), undo);
        // 強さ 100 で幅 1.5 に描き直す（3px の線は細くなる）。
        let message = tidy_lines(&mut s, &form(100)).unwrap();
        assert!(message.contains("消しました"), "{message}");
        assert_eq!(s.history().undo.len(), undo + 1);
    }
}
