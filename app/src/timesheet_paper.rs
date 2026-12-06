//! 紙のタイムシートのパネル（ui/timesheet_paper.js）。
//!
//! 今のシート（XDTS に書き出すのと同じ中身）を、Clip2xdts と同じ紙の形の画像にする
//! （clip2xdts-paper）。押したところのコマ・列は紙の上の位置から引く（`Geometry`）。
//!
//! 紙の CELL（動画）欄の A, B, C … はレイヤー番号 0, 1, 2 …（XDTS の書き出しと同じ並び）。
//! 紙からの操作はタイムラインと同じ編集（`timeline::Edit`）で文書を変え、
//! `document-changed` の source は `paper` にする（タイムラインも読み直すように）。

use crate::i18n::t;
use crate::session::Shared;
use crate::timeline::Edit;
use crate::with_session;
use clip2xdts_paper::{Column, Geometry, Header};
use pma_core::export::cut_folder::SheetFormat;
use pma_core::export::sheet;
use serde::Serialize;
use std::sync::Mutex;
use tauri::ipc::Response;
use tauri::{AppHandle, Manager, State};

/// 紙からの操作で文書が変わったときの知らせのもと。
const SOURCE: &str = "paper";

/// 最後に描いた紙（PNG）と、その紙の上の位置。
#[derive(Default)]
pub struct PaperCache(Mutex<Option<Drawn>>);

struct Drawn {
    geometry: Geometry,
    pages: Vec<Vec<u8>>,
}

/// 描いた紙の様子（画面は `paper_page` で 1 枚ずつ PNG を読む）。
#[derive(Serialize)]
pub struct PaperView {
    pub count: usize,
    pub width: u32,
    pub height: u32,
}

/// 紙の上の箱（描いた画像の画素）。
#[derive(Serialize)]
pub struct Place {
    pub page: usize,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// 押したところ。
#[derive(Serialize)]
pub struct Hit {
    pub layer: usize,
    pub frame: usize,
    /// `action`（原画）か `cell`（動画）。書き込めるのは `cell` だけ。
    pub column: &'static str,
}

/// 今のシートを紙に描く。作品が無ければ Err。
#[tauri::command]
pub fn paper_render(app: AppHandle, cache: State<PaperCache>) -> Result<PaperView, String> {
    let (text, cut, fps) = {
        let state = app.state::<Shared>();
        let s = state.lock().unwrap();
        let project = s
            .project
            .as_ref()
            .ok_or_else(|| t("作品を開いていません"))?;
        let text = sheet::sheet_text(
            &project.document,
            SheetFormat::Xdts,
            "PaintMaskAnimator",
            &Default::default(),
            s.timeline.range_end.map(|end| end as i64),
        )
        .map_err(crate::i18n::err)?;
        let cut = project
            .path
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        (text, cut, s.timeline.fps)
    };
    let sheet = xdts::from_str(&text).map_err(|e| e.to_string())?;
    let geometry = Geometry::of(&sheet).ok_or_else(|| t("タイムシートが空です。"))?;
    let header = Header {
        cut,
        fps,
        ..Header::for_sheet(&sheet)
    };
    let images = clip2xdts_paper::render(&sheet, &header)?;
    let mut pages = Vec::with_capacity(images.len());
    for image in images {
        let mut png = Vec::new();
        image
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .map_err(|e| e.to_string())?;
        pages.push(png);
    }
    let (width, height) = geometry.page_size();
    let view = PaperView {
        count: pages.len(),
        width,
        height,
    };
    *cache.0.lock().unwrap() = Some(Drawn { geometry, pages });
    Ok(view)
}

/// 描いた紙の 1 枚（PNG）。
#[tauri::command]
pub fn paper_page(cache: State<PaperCache>, page: usize) -> Result<Response, String> {
    let drawn = cache.0.lock().unwrap();
    let png = drawn
        .as_ref()
        .and_then(|d| d.pages.get(page))
        .ok_or_else(|| t("タイムシートが空です。"))?;
    Ok(Response::new(png.clone()))
}

/// 紙の上の点の下にあるコマとレイヤー。
#[tauri::command]
pub fn paper_hit(cache: State<PaperCache>, page: usize, x: i32, y: i32) -> Option<Hit> {
    let drawn = cache.0.lock().unwrap();
    let spot = drawn.as_ref()?.geometry.hit(page, x, y)?;
    Some(Hit {
        layer: spot.track,
        frame: spot.frame,
        column: match spot.column {
            Column::Action => "action",
            Column::Cell => "cell",
        },
    })
}

/// 今のコマの行と、選んでいるレイヤーの CELL 欄の箱（印を付けるため）。
#[tauri::command]
pub fn paper_marks(
    cache: State<PaperCache>,
    layer: usize,
    frame: usize,
) -> Option<(Place, Option<Place>)> {
    let drawn = cache.0.lock().unwrap();
    let geometry = drawn.as_ref()?.geometry;
    let place = |(page, r): (usize, clip2xdts_paper::Rect)| Place {
        page,
        x: r.x,
        y: r.y,
        width: r.width,
        height: r.height,
    };
    Some((
        place(geometry.row(frame)),
        geometry.cell(Column::Cell, layer, frame).map(place),
    ))
}

/// 紙の上で押したコマ・レイヤーへ移る（タイムラインのセルを押したのと同じ）。
#[tauri::command]
pub fn paper_select(app: AppHandle, layer: usize, frame: usize) -> Result<(), String> {
    with_session(&app, SOURCE, |s| s.timeline_select(layer, frame, "replace"))
}

/// 紙の CELL 欄に書く。`text` は絵番号（今ある絵だけ）、`x`・`×`（空にする）、
/// 空文字（そのコマの絵の区切りを消す）。返すのは下に出す文。
#[tauri::command]
pub fn paper_write(
    app: AppHandle,
    layer: usize,
    frame: usize,
    text: String,
) -> Result<Option<String>, String> {
    let edit = written_edit(layer, frame, &text)?;
    let recall = matches!(edit, Edit::RecallNumber { .. });
    with_session(&app, SOURCE, |s| s.timeline_apply(edit)).map_err(|message| {
        if recall {
            t("その番号の絵はまだありません。")
        } else {
            message
        }
    })
}

/// CELL 欄に書いた文字を、タイムラインの編集にする。
fn written_edit(layer: usize, frame: usize, text: &str) -> Result<Edit, String> {
    let column = frame;
    Ok(match text.trim() {
        "" => Edit::ClearCell { layer, column },
        "x" | "X" | "×" | "✕" => Edit::CreateBlank { layer, column },
        number => {
            let number: i64 = number
                .parse()
                .ok()
                .filter(|n| *n > 0)
                .ok_or_else(|| t("絵番号（数字）か × を書いてください。"))?;
            Edit::RecallNumber {
                layer,
                column,
                number,
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn written_text_becomes_a_timeline_edit() {
        let edit = |text| format!("{:?}", written_edit(2, 7, text));
        assert_eq!(
            edit(" 3 "),
            format!(
                "{:?}",
                Ok::<_, String>(Edit::RecallNumber {
                    layer: 2,
                    column: 7,
                    number: 3
                })
            )
        );
        assert!(edit("×").contains("CreateBlank"));
        assert!(edit("x").contains("CreateBlank"));
        assert!(edit("").contains("ClearCell"));
        assert!(written_edit(0, 0, "a").is_err());
        assert!(written_edit(0, 0, "0").is_err());
        assert!(written_edit(0, 0, "-1").is_err());
    }
}
