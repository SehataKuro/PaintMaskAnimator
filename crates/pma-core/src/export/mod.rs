//! 書き出し（`main_window_export.py`・`cut_folder.py`・`timesheet_file.py`・
//! `shadow_export.py`・`project_io._thumbnail_png`・タイムリマップのコピー）。
//!
//! ファイルには触れない。書くファイルの相対パスとバイト列をここで決め、フォルダーの
//! 作成と書き込みは呼び出し側（`pma-io`）が行う。
//!
//! 一致の程度：タイムシート（XDTS・TDTS）・TS.csv・メモ・TGA は Python とバイト単位で
//! 同じ。PNG は画素が同じで、圧縮（Qt は libpng/zlib）が違うのでバイト列は一致しない。
//! PSD は psd-tools のバイト列には合わせず自前の形で書き、psd-tools と pma-core の読み込みで
//! 読み戻して確かめる（`export::psd`）。

pub mod cut_folder;
pub mod cut_folder_rules;
pub mod icc;
pub mod movie;
pub mod psd;
pub mod py;
pub mod shadow;
pub mod sheet;
pub mod tga;
pub mod thumbnail;
pub mod time_remap;
/// タイムリマップの貼り付け（After Effects・東映・XDTS の読み込みと紐づけ）。
pub mod time_remap_paste;
pub mod timesheet;

use crate::compose::{self, Background, DisplayOptions};
use crate::document::model::Document;
use crate::image::RgbaImage;
use crate::project::archive::DEFAULT_DOTS_PER_METER;
use crate::project::png::{encode_png, encode_png_srgb};
use crate::project::qt_alpha::qt_premultiplied_roundtrip;
use crate::Error;

use cut_folder::{CelSource, ExportPlan, ImageFormat};

/// 書き出す画像の形式（連番・カットフォルダー）。
pub type CelFormat = ImageFormat;

/// 書き出す画像に付ける色の印（環境設定「書き出す画像に sRGB のカラープロファイルを埋め込む」）。
///
/// どちらでも画素の値は同じ。印が無ければ、色の管理をするソフトも値をそのまま使う
/// （セルの RGB は色の名前なので、既定は印なし）。TGA には印を入れる仕組みが無い。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColorTag {
    /// 印を付けない（今までと同じバイト列）。
    #[default]
    Untagged,
    /// sRGB と書く（PNG は sRGB チャンク、PSD は ICC プロファイル）。
    Srgb,
}

/// 画像の画素を Qt の書き出しと同じ値にする（乗算済みの QImage を経由した丸め）。
fn qt_written_pixels(image: &RgbaImage) -> Vec<u8> {
    let mut pixels = image.rgba().to_vec();
    qt_premultiplied_roundtrip(&mut pixels, image.width());
    pixels
}

/// ストレート RGBA を PNG にする（Qt の `QImage.save(path, "PNG")` と同じ画素・pHYs）。
/// tag が Srgb なら sRGB チャンクも書く。
pub fn png_bytes(
    width: usize,
    height: usize,
    rgba: &[u8],
    tag: ColorTag,
) -> Result<Vec<u8>, Error> {
    let encode = match tag {
        ColorTag::Untagged => encode_png,
        ColorTag::Srgb => encode_png_srgb,
    };
    encode(
        width,
        height,
        rgba,
        Some((DEFAULT_DOTS_PER_METER, DEFAULT_DOTS_PER_METER)),
    )
}

/// 文書の絵1枚を画像ファイルのバイト列にする（`read_qimage` → PNG・TGA）。
/// tag は PNG だけに効く（TGA には印を入れる仕組みが無い）。
pub fn encode_drawing(
    image: &RgbaImage,
    format: ImageFormat,
    tag: ColorTag,
) -> Result<Vec<u8>, Error> {
    let pixels = qt_written_pixels(image);
    match format {
        ImageFormat::Png => png_bytes(image.width(), image.height(), &pixels, tag),
        ImageFormat::Tga => tga::encode_tga_rle(image.width(), image.height(), &pixels),
    }
}

/// 位置 (frame, layer) の絵（なければ文書の大きさの透明な画像）。
pub fn drawing_at(document: &Document, frame: usize, layer: usize) -> Result<RgbaImage, Error> {
    match sheet::slot_image(document, frame, layer) {
        Some(image) => Ok(image.clone()),
        None => {
            let (width, height) = document.size();
            RgbaImage::blank(width, height)
        }
    }
}

/// カットフォルダーのセル画像1枚のバイト列。
pub fn encode_cel(
    document: &Document,
    cel: &CelSource,
    format: ImageFormat,
    tag: ColorTag,
) -> Result<Vec<u8>, Error> {
    encode_drawing(
        &drawing_at(document, cel.frame, cel.layer_index)?,
        format,
        tag,
    )
}

/// カットフォルダーのタイムシートの (相対パス, 文字列)。書かない構成なら None。
pub fn cut_folder_sheet(
    document: &Document,
    plan: &ExportPlan,
    playback_range_end: Option<i64>,
) -> Result<Option<(String, String)>, Error> {
    let (Some(path), Some(name)) = (plan.timesheet_path.clone(), plan.timesheet_name()) else {
        return Ok(None);
    };
    let text = sheet::sheet_text(
        document,
        plan.timesheet_format,
        &name,
        &plan.sheet_header,
        playback_range_end,
    )?;
    Ok(Some((path, text)))
}

/// メモ（`_memo.txt`）の (相対パス, 文字列)。前後の空白を落として空なら None（Issue #25）。
pub fn cut_folder_memo(plan: &ExportPlan, memo: &str) -> Option<(String, String)> {
    let memo = py::strip(memo);
    (!memo.is_empty()).then(|| (plan.memo_path(), format!("{memo}\n")))
}

/// リテイクの内容のメモ（`_retake_r1_20261212.txt`）。`_memo.txt` の隣に置く。
pub struct RetakeNote<'a> {
    /// リテイク記号（`r1`）。空ならメモを書かない。
    pub retake: &'a str,
    /// 書き出した日（`2026-12-12`）。ファイル名には数字だけを使う。
    pub date: &'a str,
    /// タイムシートのタイミングを直したか。
    pub timing_changed: bool,
    /// 書き出しの画面で書いたリテイクの内容。
    pub text: &'a str,
}

/// リテイクの内容のメモの（相対パス, 中身）。記号が空なら None。直したセルは計画の
/// `retake` から列ごとに並べる。
pub fn cut_folder_retake_note(
    plan: &ExportPlan,
    note: &RetakeNote<'_>,
) -> Option<(String, String)> {
    let retake = py::strip(note.retake);
    if retake.is_empty() {
        return None;
    }
    let digits: String = note.date.chars().filter(char::is_ascii_digit).collect();
    let name = if digits.is_empty() {
        format!("_retake_{retake}.txt")
    } else {
        format!("_retake_{retake}_{digits}.txt")
    };
    let memo = plan.memo_path();
    let path = match memo.rsplit_once('/') {
        Some((dir, _)) => format!("{dir}/{name}"),
        None => name,
    };
    let mut columns: Vec<(&str, Vec<i64>)> = Vec::new();
    for (_, cel) in plan.files.iter().filter(|(_, cel)| cel.retake) {
        match columns.iter_mut().find(|(cell, _)| *cell == cel.cell) {
            Some((_, numbers)) => numbers.push(cel.number),
            None => columns.push((&cel.cell, vec![cel.number])),
        }
    }
    let mut text = format!("リテイク {retake}");
    let date = py::strip(note.date);
    if !date.is_empty() {
        text.push_str(&format!("　{date}"));
    }
    text.push_str("\n\n直したセル\n");
    if columns.is_empty() {
        text.push_str("なし\n");
    }
    for (cell, mut numbers) in columns {
        numbers.sort_unstable();
        numbers.dedup();
        let numbers: Vec<String> = numbers.iter().map(i64::to_string).collect();
        text.push_str(&format!("{cell}　{}\n", numbers.join(", ")));
    }
    if note.timing_changed {
        text.push_str("\nタイムシートのタイミングを直した\n");
    }
    let written = py::strip(note.text);
    if !written.is_empty() {
        text.push_str(&format!("\n{written}\n"));
    }
    Some((path, text))
}

/// 今のコマの白地の合成（`MainWindow.crop_image`）を PNG にする（カメラボタン・PNG 保存）。
pub fn frame_png(
    document: &Document,
    frame: usize,
    options: &DisplayOptions,
    tag: ColorTag,
) -> Result<Vec<u8>, Error> {
    let image = compose::composite(document, frame, options, Background::White)?;
    let rgba = thumbnail::qt_unpremultiply(&image);
    png_bytes(image.width(), image.height(), &rgba, tag)
}

/// 今のコマの白地の合成を TGA にする（`MainWindow.save_tga`）。
pub fn frame_tga(
    document: &Document,
    frame: usize,
    options: &DisplayOptions,
) -> Result<Vec<u8>, Error> {
    let image = compose::composite(document, frame, options, Background::White)?;
    let rgba = thumbnail::qt_unpremultiply(&image);
    tga::encode_tga_rle(image.width(), image.height(), &rgba)
}

/// 影素材1枚分の3種類の PNG（[`shadow::KINDS`] の順）。
pub fn shadow_pngs(
    image: &RgbaImage,
    shadow_rgbs: &[[u8; 3]],
    tag: ColorTag,
) -> Result<[Vec<u8>; 3], Error> {
    let [a, b, c] = shadow::materials(image.rgba(), shadow_rgbs);
    let (w, h) = (image.width(), image.height());
    Ok([
        png_bytes(w, h, &a, tag)?,
        png_bytes(w, h, &b, tag)?,
        png_bytes(w, h, &c, tag)?,
    ])
}

/// 影素材の相対パス（`種類/レイヤー名/レイヤー名0001.png`）。
pub fn shadow_path(kind: &str, layer_name: &str, number: i64) -> String {
    format!("{kind}/{layer_name}/{layer_name}{number:04}.png")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::png::decode_png;

    #[test]
    fn untagged_png_is_the_plain_encoder() {
        let pixels = [1, 2, 3, 0, 255, 128, 64, 127];
        let plain = encode_png(
            2,
            1,
            &pixels,
            Some((DEFAULT_DOTS_PER_METER, DEFAULT_DOTS_PER_METER)),
        )
        .unwrap();
        assert_eq!(png_bytes(2, 1, &pixels, ColorTag::Untagged).unwrap(), plain);
        assert!(!plain.windows(4).any(|w| w == b"sRGB"));
        let tagged = png_bytes(2, 1, &pixels, ColorTag::Srgb).unwrap();
        assert!(tagged.windows(4).any(|w| w == b"sRGB"));
        assert_eq!(decode_png(&tagged, 8).unwrap().pixels, pixels);
        // TGA は印に関わらず同じ。
        let image = RgbaImage::from_rgba(2, 1, &pixels).unwrap();
        assert_eq!(
            encode_drawing(&image, ImageFormat::Tga, ColorTag::Srgb).unwrap(),
            encode_drawing(&image, ImageFormat::Tga, ColorTag::Untagged).unwrap()
        );
    }
}
