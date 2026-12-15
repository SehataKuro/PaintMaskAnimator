//! 紙のタイムシートのパネル（ui/timesheet_paper.js）。
//!
//! 今のシート（XDTS に書き出すのと同じ中身）を、Clip2xdts と同じ紙の形の画像にする
//! （clip2xdts-paper）。押したところのコマ・列は紙の上の位置から引く（`Geometry`）。
//!
//! 紙の CELL（動画）欄の A, B, C … はレイヤー番号 0, 1, 2 …（XDTS の書き出しと同じ並び）。
//! 紙からの操作はタイムラインと同じ編集（`timeline::Edit`）で文書を変え、
//! `document-changed` の source は `paper` にする（タイムラインも読み直すように）。
//!
//! 紙の色・レイアウト・欄の名前は環境設定の「タイムシート」（`PaperSettings`、
//! prefs の `timesheet_paper`）。各社の紙に合わせたものは名前を付けて残し、ファイルで
//! 渡せる（`timesheet_paper_presets`・`paper_settings_export`・`paper_settings_import`）。
//!
//! 紙はクリップボードへ画像で写せる（1 枚）。書き出しは PNG・PDF と、タイムシートの
//! ファイル（XDTS・TDTS）。

use crate::i18n::{t, tf};
use crate::session::Shared;
use crate::shell::ShellShared;
use crate::timeline::Edit;
use crate::with_session;
use clip2xdts_paper::{Colors, Column, Geometry, Header, Labels, Layout, SheetKind};
use image::RgbaImage;
use pma_core::export::cut_folder::SheetFormat;
use pma_core::export::sheet;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::ipc::Response;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;

/// 紙からの操作で文書が変わったときの知らせのもと。
const SOURCE: &str = "paper";

/// 紙の設定を書いたファイルの印（`paper_settings_export`）。
const FILE_FORMAT: &str = "pma-timesheet-paper";

/// 最後に描いた紙（PNG）と、その紙の上の位置。
#[derive(Default)]
pub struct PaperCache(Mutex<Option<Drawn>>);

struct Drawn {
    geometry: Geometry,
    pages: Vec<Vec<u8>>,
}

// ---------------------------------------------------------------------------
// 設定
// ---------------------------------------------------------------------------

/// 環境設定の「タイムシート」。色は `#rrggbb`、大きさは紙（150 dpi）の画素。
/// 足りない鍵・読めない値は既定（Clip2xdts の緑の紙）にする。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaperSettings {
    /// 紙の色。
    pub paper: String,
    /// 刷ってある罫線・文字の色。
    pub ink: String,
    /// 書き込み（番号・×・止め線）の色。
    pub pen: String,
    /// `auto`（列が多ければ 3 秒の紙）・`six`・`three`。
    pub sheet: String,
    pub six_columns: usize,
    pub most_on_six: usize,
    pub three_columns: usize,
    pub row: i32,
    pub frame_col: i32,
    pub second_col: i32,
    pub speech_col: i32,
    pub camera_col: i32,
    pub block_width: i32,
    /// この長さ（コマ）以上止まっている絵にだけ止め線を引く（0：いつも）。
    pub hold: usize,
    pub labels: PaperLabels,
}

/// 欄の名前。`header` は上の欄の左から（話数・TITLE・SCENE・CUT・SECOND・NAME・シート）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaperLabels {
    pub action: String,
    pub speech: String,
    pub cell: String,
    pub camera: String,
    pub header: Vec<String>,
}

const DEFAULT_HOLD: usize = 6;
const LABEL_CHARS: usize = 24;

fn hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

impl Default for PaperLabels {
    fn default() -> Self {
        let l = Labels::default();
        PaperLabels {
            action: l.action,
            speech: l.speech,
            cell: l.cell,
            camera: l.camera,
            header: l.header.to_vec(),
        }
    }
}

impl Default for PaperSettings {
    fn default() -> Self {
        let c = Colors::default();
        PaperSettings::with_layout(
            hex(c.paper),
            hex(c.ink),
            hex(c.pen),
            Layout::default(),
            DEFAULT_HOLD,
            PaperLabels::default(),
        )
    }
}

impl PaperSettings {
    fn with_layout(
        paper: String,
        ink: String,
        pen: String,
        l: Layout,
        hold: usize,
        labels: PaperLabels,
    ) -> Self {
        PaperSettings {
            paper,
            ink,
            pen,
            sheet: match l.sheet {
                SheetKind::Auto => "auto",
                SheetKind::Six => "six",
                SheetKind::Three => "three",
            }
            .into(),
            six_columns: l.six_columns,
            most_on_six: l.most_on_six,
            three_columns: l.three_columns,
            row: l.row,
            frame_col: l.frame_col,
            second_col: l.second_col,
            speech_col: l.speech_col,
            camera_col: l.camera_col,
            block_width: l.block_width,
            hold,
            labels,
        }
    }

    /// 保存してある値（無い・読めなければ既定）。
    pub fn from_value(value: Option<&Value>) -> Self {
        value
            .and_then(|v| serde_json::from_value::<PaperSettings>(v.clone()).ok())
            .unwrap_or_default()
            .normalized()
    }

    /// 色は読めるものだけ、大きさは描ける範囲に、名前は長すぎないように丸める。
    pub fn normalized(self) -> Self {
        let defaults = Colors::default();
        let color = |text: &str, default: [u8; 3]| {
            hex(clip2xdts_paper::hex_color(text.trim()).unwrap_or(default))
        };
        let short = |text: &str| text.trim().chars().take(LABEL_CHARS).collect::<String>();
        let base = PaperLabels::default();
        let header = (0..base.header.len())
            .map(|i| match self.labels.header.get(i) {
                Some(text) => short(text),
                None => base.header[i].clone(),
            })
            .collect();
        PaperSettings::with_layout(
            color(&self.paper, defaults.paper),
            color(&self.ink, defaults.ink),
            color(&self.pen, defaults.pen),
            self.layout().clamped(),
            self.hold.min(240),
            PaperLabels {
                action: short(&self.labels.action),
                speech: short(&self.labels.speech),
                cell: short(&self.labels.cell),
                camera: short(&self.labels.camera),
                header,
            },
        )
    }

    pub fn layout(&self) -> Layout {
        Layout {
            sheet: match self.sheet.as_str() {
                "six" => SheetKind::Six,
                "three" => SheetKind::Three,
                _ => SheetKind::Auto,
            },
            six_columns: self.six_columns,
            most_on_six: self.most_on_six,
            three_columns: self.three_columns,
            row: self.row,
            frame_col: self.frame_col,
            second_col: self.second_col,
            speech_col: self.speech_col,
            camera_col: self.camera_col,
            block_width: self.block_width,
        }
    }

    fn colors(&self) -> Colors {
        let d = Colors::default();
        let read = |text: &str, default| clip2xdts_paper::hex_color(text).unwrap_or(default);
        Colors {
            paper: read(&self.paper, d.paper),
            ink: read(&self.ink, d.ink),
            pen: read(&self.pen, d.pen),
        }
    }

    fn labels(&self) -> Labels {
        let mut header = Labels::default().header;
        for (slot, text) in header.iter_mut().zip(&self.labels.header) {
            slot.clone_from(text);
        }
        Labels {
            action: self.labels.action.clone(),
            speech: self.labels.speech.clone(),
            cell: self.labels.cell.clone(),
            camera: self.labels.camera.clone(),
            header,
        }
    }
}

/// 環境設定から変える値を確かめて、保存する形にする（既定と同じなら null：鍵を消す）。
pub fn checked_settings(value: Value) -> Result<Value, String> {
    if value.is_null() {
        return Ok(Value::Null);
    }
    let settings = serde_json::from_value::<PaperSettings>(value)
        .map_err(crate::i18n::err)?
        .normalized();
    if settings == PaperSettings::default() {
        Ok(Value::Null)
    } else {
        serde_json::to_value(settings).map_err(crate::i18n::err)
    }
}

/// 名前を付けて残した紙の設定（`[{ name, settings }]`）を確かめる。
pub fn checked_presets(value: Value) -> Result<Value, String> {
    let Value::Array(items) = value else {
        return Err(t("設定の値が不正です"));
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .ok_or_else(|| t("設定の値が不正です"))?;
        let settings = PaperSettings::from_value(item.get("settings"));
        out.push(json!({ "name": name, "settings": settings }));
    }
    Ok(if out.is_empty() {
        Value::Null
    } else {
        Value::Array(out)
    })
}

fn current_settings(app: &AppHandle) -> PaperSettings {
    let shell = app.state::<ShellShared>();
    let shell = shell.lock().unwrap();
    PaperSettings::from_value(shell.prefs.get(crate::prefs::TIMESHEET_PAPER))
}

// ---------------------------------------------------------------------------
// 描く
// ---------------------------------------------------------------------------

/// 今のシートと、紙の上の欄（作品の名前・fps・環境設定の色とレイアウト）。
struct Source {
    sheet: xdts::Sheet,
    header: Header,
    /// 書き出すファイルの名前のもと（作品のファイル名）。
    stem: String,
}

fn source(app: &AppHandle) -> Result<Source, String> {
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
    let settings = current_settings(app);
    let mut sheet = xdts::from_str(&text).map_err(|e| e.to_string())?;
    join_blanks(&mut sheet);
    let header = Header {
        cut: cut.clone(),
        fps,
        hold: settings.hold,
        colors: settings.colors(),
        layout: settings.layout(),
        labels: settings.labels(),
        ..Header::for_sheet(&sheet)
    };
    Ok(Source {
        sheet,
        header,
        stem: cut,
    })
}

/// 続く空セルを最初の × だけにする。シートは空セルを毎コマ書くが、紙は × のあとの続きを
/// 波線で描くので、× が並ばず、× のあとは波線になる。
fn join_blanks(sheet: &mut xdts::Sheet) {
    for table in &mut sheet.tables {
        for track in &mut table.tracks {
            let mut previous: Option<String> = None;
            track.frames.retain(|(_, cell)| {
                let repeat =
                    cell.value == xdts::NULL_CELL && previous.as_deref() == Some(xdts::NULL_CELL);
                if !repeat && cell.value != "SYMBOL_HYPHEN" {
                    previous = Some(cell.value.clone());
                }
                !repeat
            });
        }
    }
}

fn draw(src: &Source) -> Result<(Geometry, Vec<RgbaImage>), String> {
    let geometry = Geometry::of_with(&src.sheet, src.header.layout)
        .ok_or_else(|| t("タイムシートが空です。"))?;
    let images = clip2xdts_paper::render(&src.sheet, &src.header)?;
    Ok((geometry, images))
}

fn png(image: &RgbaImage) -> Result<Vec<u8>, String> {
    let mut png = Vec::new();
    image
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(png)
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
    let src = source(&app)?;
    let (geometry, images) = draw(&src)?;
    let pages = images.iter().map(png).collect::<Result<Vec<_>, _>>()?;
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

// ---------------------------------------------------------------------------
// 選ぶ・書く
// ---------------------------------------------------------------------------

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

// ---------------------------------------------------------------------------
// コピー・書き出し
// ---------------------------------------------------------------------------

/// 紙の 1 枚を画像でクリップボードへ写す（パネルに出ている紙）。
#[tauri::command]
pub fn paper_copy_image(cache: State<PaperCache>, page: usize) -> Result<String, String> {
    let png = {
        let drawn = cache.0.lock().unwrap();
        drawn
            .as_ref()
            .and_then(|d| d.pages.get(page))
            .cloned()
            .ok_or_else(|| t("タイムシートが空です。"))?
    };
    let image = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?
        .to_rgba8();
    crate::tools::set_clipboard_image(
        image.width() as usize,
        image.height() as usize,
        image.as_raw(),
    )?;
    Ok(tf(
        "{page} 枚目をクリップボードへ写しました。",
        &[("page", &(page + 1))],
    ))
}

/// 紙を書き出す。`kind` は `png`（1 枚ずつ）・`pdf`・`xdts`・`tdts`（タイムシートのファイル）。
/// 置き場所を尋ね、やめたら None。返すのは下に出す文。
///
/// 保存の窓は押した窓を親にして開く（窓が出ているあいだパネルを閉じられないように）。
/// 窓を待つあいだ主スレッドを止めないよう、async で動かす。
#[tauri::command]
pub async fn paper_export(
    app: AppHandle,
    window: tauri::Window,
    kind: String,
) -> Result<Option<String>, String> {
    let src = source(&app)?;
    let (ext, filter) = match kind.as_str() {
        "png" => ("png", t("PNG 画像")),
        "pdf" => ("pdf", t("PDF")),
        "xdts" => ("xdts", "XDTS".to_string()),
        "tdts" => ("tdts", "TDTS".to_string()),
        _ => return Err(t("書き出しの形式が不正です")),
    };
    let sheet_file = matches!(ext, "xdts" | "tdts");
    let stem = match (src.stem.is_empty(), sheet_file) {
        (true, _) => "timesheet".to_string(),
        (false, true) => src.stem.clone(),
        (false, false) => format!("{}_timesheet", src.stem),
    };
    let Some(path) = app
        .dialog()
        .file()
        .set_parent(&window)
        .set_title(t("タイムシートを書き出す"))
        .add_filter(filter, &[ext])
        .set_file_name(format!("{stem}.{ext}"))
        .blocking_save_file()
        .and_then(|p| p.into_path().ok())
    else {
        return Ok(None);
    };
    let path = with_extension(path, ext);
    let written = match ext {
        "xdts" | "tdts" => {
            let format = if ext == "tdts" {
                SheetFormat::Tdts
            } else {
                SheetFormat::Xdts
            };
            let text = sheet_file_text(&app, format)?;
            pma_io::write_timesheet(&path, &text).map_err(crate::i18n::err)?;
            vec![path.clone()]
        }
        "pdf" => {
            let (_, images) = draw(&src)?;
            std::fs::write(&path, pdf(&images)?).map_err(crate::i18n::err)?;
            vec![path.clone()]
        }
        _ => {
            let (_, images) = draw(&src)?;
            write_pngs(&images, &path)?
        }
    };
    Ok(Some(match written.as_slice() {
        [one] => tf(
            "{path} に書き出しました。",
            &[("path", &one.display().to_string())],
        ),
        many => tf(
            "{count} 枚を {folder} に書き出しました。",
            &[
                ("count", &many.len()),
                (
                    "folder",
                    &path
                        .parent()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default(),
                ),
            ],
        ),
    }))
}

/// 今のシートをタイムシートのファイルの文字にする（メニューの XDTS 書き出しと同じ中身）。
fn sheet_file_text(app: &AppHandle, format: SheetFormat) -> Result<String, String> {
    let state = app.state::<Shared>();
    let s = state.lock().unwrap();
    let project = s
        .project
        .as_ref()
        .ok_or_else(|| t("作品を開いていません"))?;
    sheet::sheet_text(
        &project.document,
        format,
        "PaintMaskAnimator",
        &Default::default(),
        s.timeline.range_end.map(|end| end as i64),
    )
    .map_err(crate::i18n::err)
}

fn with_extension(path: PathBuf, ext: &str) -> PathBuf {
    let has = path
        .extension()
        .is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case(ext));
    if has {
        path
    } else {
        let mut name = path.into_os_string();
        name.push(".");
        name.push(ext);
        PathBuf::from(name)
    }
}

/// 1 枚なら選んだ名前、何枚もあれば `名前_1.png`、`名前_2.png` …（clip2xdts の write_pages と同じ）。
fn write_pngs(images: &[RgbaImage], path: &Path) -> Result<Vec<PathBuf>, String> {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "timesheet".into());
    let mut out = Vec::with_capacity(images.len());
    for (i, image) in images.iter().enumerate() {
        let file = if images.len() == 1 {
            path.to_path_buf()
        } else {
            path.with_file_name(format!("{stem}_{}.png", i + 1))
        };
        std::fs::write(&file, png(image)?).map_err(crate::i18n::err)?;
        out.push(file);
    }
    Ok(out)
}

/// 紙を 1 枚 1 ページの PDF にする。紙は 150 dpi で描いているので、その大きさで置く
/// （既定の紙は A4）。画像は RGB を Flate で縮めて入れる。
fn pdf(images: &[RgbaImage]) -> Result<Vec<u8>, String> {
    const DPI: f32 = 150.0;
    let mut out: Vec<u8> = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets: Vec<usize> = Vec::new();
    // 1：カタログ、2：ページの束、そのあと 1 枚ごとにページ・画像・中身の 3 つ。
    let page_id = |i: usize| 3 + i * 3;
    let mut object = |out: &mut Vec<u8>, body: &[u8]| {
        offsets.push(out.len());
        let id = offsets.len();
        out.extend_from_slice(format!("{id} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    };
    object(&mut out, b"<< /Type /Catalog /Pages 2 0 R >>");
    let kids: Vec<String> = (0..images.len())
        .map(|i| format!("{} 0 R", page_id(i)))
        .collect();
    object(
        &mut out,
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.join(" "),
            images.len()
        )
        .as_bytes(),
    );
    for (i, image) in images.iter().enumerate() {
        let (w, h) = image.dimensions();
        let (pw, ph) = (w as f32 * 72.0 / DPI, h as f32 * 72.0 / DPI);
        let id = page_id(i);
        object(
            &mut out,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {pw:.2} {ph:.2}] \
                 /Resources << /XObject << /P{i} {} 0 R >> >> /Contents {} 0 R >>",
                id + 1,
                id + 2
            )
            .as_bytes(),
        );
        let rgb: Vec<u8> = image.pixels().flat_map(|p| [p[0], p[1], p[2]]).collect();
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(&rgb).map_err(crate::i18n::err)?;
        let data = z.finish().map_err(crate::i18n::err)?;
        let mut body = format!(
            "<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB \
             /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>\nstream\n",
            data.len()
        )
        .into_bytes();
        body.extend_from_slice(&data);
        body.extend_from_slice(b"\nendstream");
        object(&mut out, &body);
        let draw = format!("q {pw:.2} 0 0 {ph:.2} 0 0 cm /P{i} Do Q");
        object(
            &mut out,
            format!("<< /Length {} >>\nstream\n{draw}\nendstream", draw.len()).as_bytes(),
        );
    }
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).as_bytes(),
    );
    for offset in &offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            offsets.len() + 1
        )
        .as_bytes(),
    );
    Ok(out)
}

// ---------------------------------------------------------------------------
// 紙の設定のファイル
// ---------------------------------------------------------------------------

/// 紙の設定をファイルに書く（各社の紙を、ほかの人の PC へ渡すため）。やめたら false。
#[tauri::command]
pub async fn paper_settings_export(
    app: AppHandle,
    window: tauri::Window,
    name: String,
    settings: Value,
) -> Result<bool, String> {
    let settings = PaperSettings::from_value(Some(&settings));
    let file_name = {
        let base: String = name
            .trim()
            .chars()
            .map(|c| if "\\/:*?\"<>|".contains(c) { '_' } else { c })
            .collect();
        if base.is_empty() {
            "timesheet-paper.json".to_string()
        } else {
            format!("{base}.json")
        }
    };
    let Some(path) = app
        .dialog()
        .file()
        .set_parent(&window)
        .set_title(t("紙の設定を書き出す"))
        .add_filter(t("紙の設定"), &["json"])
        .set_file_name(file_name)
        .blocking_save_file()
        .and_then(|p| p.into_path().ok())
    else {
        return Ok(false);
    };
    let text = serde_json::to_string_pretty(&json!({
        "format": FILE_FORMAT,
        "version": 1,
        "name": name.trim(),
        "settings": settings,
    }))
    .map_err(crate::i18n::err)?;
    std::fs::write(with_extension(path, "json"), text).map_err(crate::i18n::err)?;
    Ok(true)
}

/// 紙の設定のファイルを読む。返すのは `{ name, settings }`（やめたら None）。
#[tauri::command]
pub async fn paper_settings_import(
    app: AppHandle,
    window: tauri::Window,
) -> Result<Option<Value>, String> {
    let Some(path) = app
        .dialog()
        .file()
        .set_parent(&window)
        .set_title(t("紙の設定を読み込む"))
        .add_filter(t("紙の設定"), &["json"])
        .blocking_pick_file()
        .and_then(|p| p.into_path().ok())
    else {
        return Ok(None);
    };
    let text = std::fs::read_to_string(&path).map_err(crate::i18n::err)?;
    read_settings_file(&text, &path).map(Some)
}

fn read_settings_file(text: &str, path: &Path) -> Result<Value, String> {
    let value: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|_| t("紙の設定のファイルではありません。"))?;
    if value.get("format").and_then(Value::as_str) != Some(FILE_FORMAT) {
        return Err(t("紙の設定のファイルではありません。"));
    }
    let name = value
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(String::from)
        .or_else(|| path.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .unwrap_or_else(|| t("読み込んだ紙"));
    let settings = PaperSettings::from_value(value.get("settings"));
    Ok(json!({ "name": name, "settings": settings }))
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

    /// 既定は Clip2xdts の紙のまま。読めない色・大きすぎる値は丸め、既定と同じなら消す。
    #[test]
    fn settings_are_rounded_and_default_is_not_stored() {
        let d = PaperSettings::default();
        assert_eq!(d.paper, "#c6ecb8");
        assert_eq!(d.layout(), Layout::default());
        assert_eq!(d.labels(), Labels::default());
        assert_eq!(
            checked_settings(serde_json::to_value(&d).unwrap()).unwrap(),
            Value::Null
        );

        let stored = checked_settings(json!({
            "paper": "#FFFFFF",
            "ink": "blue",
            "row": 999,
            "sheet": "three",
            "labels": { "speech": "台詞", "header": ["話"] },
        }))
        .unwrap();
        let s = PaperSettings::from_value(Some(&stored));
        assert_eq!(s.paper, "#ffffff");
        assert_eq!(s.ink, d.ink);
        assert_eq!(s.row, 40);
        assert_eq!(s.layout().sheet, SheetKind::Three);
        assert_eq!(s.labels.speech, "台詞");
        assert_eq!(s.labels.header.len(), 7);
        assert_eq!(s.labels.header[0], "話");
        assert_eq!(s.labels.header[1], "TITLE");
        assert!(checked_settings(json!({ "row": "tall" })).is_err());
    }

    #[test]
    fn presets_need_a_name() {
        assert_eq!(checked_presets(json!([])).unwrap(), Value::Null);
        assert!(checked_presets(json!([{ "name": " " }])).is_err());
        let v = checked_presets(json!([{ "name": " A社 ", "settings": { "row": 20 } }])).unwrap();
        assert_eq!(v[0]["name"], "A社");
        assert_eq!(v[0]["settings"]["row"], 20);
        assert_eq!(v[0]["settings"]["camera_col"], 70);
    }

    #[test]
    fn a_settings_file_round_trips() {
        let text = serde_json::to_string(&json!({
            "format": FILE_FORMAT, "version": 1, "name": "B社",
            "settings": { "speech_col": 0 },
        }))
        .unwrap();
        let v = read_settings_file(&text, Path::new("x.json")).unwrap();
        assert_eq!(v["name"], "B社");
        assert_eq!(v["settings"]["speech_col"], 0);
        assert!(read_settings_file("{}", Path::new("x.json")).is_err());
        assert!(read_settings_file("not json", Path::new("x.json")).is_err());
    }

    #[test]
    fn repeated_blanks_become_one_cross_and_a_wave() {
        let frame = |f: usize, v: &str| {
            format!("{{\"frame\":{f},\"data\":[{{\"id\":0,\"values\":[\"{v}\"]}}]}}")
        };
        let frames = [
            frame(0, "1"),
            frame(1, "SYMBOL_HYPHEN"),
            frame(2, "SYMBOL_NULL_CELL"),
            frame(3, "SYMBOL_NULL_CELL"),
            frame(4, "SYMBOL_HYPHEN"),
            frame(5, "SYMBOL_NULL_CELL"),
            frame(6, "2"),
            frame(7, "SYMBOL_NULL_CELL"),
        ]
        .join(",");
        let mut sheet = xdts::from_str(&format!(
            "exchangeDigitalTimeSheet Save Data\n{{\"header\":{{\"cut\":\"1\",\"scene\":\"1\"}},\
             \"timeTables\":[{{\"duration\":8,\"name\":\"t\",\"fields\":[{{\"fieldId\":0,\"tracks\":[\
             {{\"trackNo\":0,\"frames\":[{frames}]}}]}}],\
             \"timeTableHeaders\":[{{\"fieldId\":0,\"names\":[\"A\"]}}]}}],\"version\":5}}"
        ))
        .unwrap();
        join_blanks(&mut sheet);
        let kept: Vec<usize> = sheet.tables[0].tracks[0]
            .frames
            .iter()
            .map(|(f, _)| *f)
            .collect();
        assert_eq!(kept, [0, 1, 2, 4, 6, 7]);
    }

    #[test]
    fn pdf_has_a_page_for_each_sheet() {
        let pages = vec![RgbaImage::new(30, 20), RgbaImage::new(30, 20)];
        let bytes = pdf(&pages).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.starts_with("%PDF-1.4"));
        assert!(text.contains("/Count 2"));
        assert_eq!(text.matches("/Type /Page ").count(), 2);
        assert!(text.trim_end().ends_with("%%EOF"));
        // xref の位置が本当にそこを指している。
        let at: usize = text
            .rsplit("startxref\n")
            .next()
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        assert!(bytes[at..].starts_with(b"xref"));
    }
}
