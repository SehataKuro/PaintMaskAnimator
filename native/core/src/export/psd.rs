//! PSD の書き出し（`ExportController.psd_dialog`）。
//!
//! レイヤーごとにフォルダー（グループ）を作り、その中へキーの絵を1枚ずつ画素レイヤーとして
//! 入れる。Qt 版は psd-tools で書いていたが、ここでは psd-tools のバイト列はなぞらず、
//! Photoshop の仕様どおりの素直な形で書く（docs/design-principles.md の
//! 「Qt 版の計算に無理に合わせない」）。読めることは psd-tools と pma-core の読み込みで確かめる。
//!
//! - 文書は RGB・8 bit。チャンネルの画素は行ごとの RLE（PackBits）。
//! - 画素レイヤーは文書全体の大きさで、透明度チャンネル（-1）にアルファ、0〜2 に
//!   ストレートの色を持つ。レイヤーマスクは付けない。
//! - グループは描画モード「通常」（分離して合成し、フォルダーの不透明度をまとめてかける）。
//!   アプリのレイヤーの不透明度と同じ意味になる。
//! - 名前は Unicode（luni）をすべての項目に付ける。古い読み手向けの Pascal 文字列は
//!   MacRoman で、書けない文字（日本語など）は `?`。
//! - 統合画像（「互換性を優先」の合成画像）は、表示しているレイヤーを白地に重ねた不透明な
//!   RGB（RLE）。統合画像しか読まない読み手（プレビュー・サムネイルなど）でも、
//!   Photoshop で開いたときと同じ見た目になる。
//! - 色の印（[`ColorTag::Srgb`]）のときだけ、画像リソースに sRGB の ICC プロファイル
//!   （0x040F）を VersionInfo の前に足す。既定は印なし。

use crate::document::model::Document;
use crate::document::timeline_panel::default_layer_name;
use crate::project::qt_alpha::qt_premultiplied_roundtrip;
use crate::Error;

use super::sheet::{has_content, slot_image};
use super::ColorTag;

/// 版情報（VersionInfo）に書く、書き手と読み手の名前。
pub const WRITER_NAME: &str = "PaintMaskAnimator";

/// MacRoman の 0x80〜0xFF の文字（Python の `mac_roman`）。
const MAC_ROMAN_HIGH: [u16; 128] = [
    0x00C4, 0x00C5, 0x00C7, 0x00C9, 0x00D1, 0x00D6, 0x00DC, 0x00E1, 0x00E0, 0x00E2, 0x00E4, 0x00E3,
    0x00E5, 0x00E7, 0x00E9, 0x00E8, 0x00EA, 0x00EB, 0x00ED, 0x00EC, 0x00EE, 0x00EF, 0x00F1, 0x00F3,
    0x00F2, 0x00F4, 0x00F6, 0x00F5, 0x00FA, 0x00F9, 0x00FB, 0x00FC, 0x2020, 0x00B0, 0x00A2, 0x00A3,
    0x00A7, 0x2022, 0x00B6, 0x00DF, 0x00AE, 0x00A9, 0x2122, 0x00B4, 0x00A8, 0x2260, 0x00C6, 0x00D8,
    0x221E, 0x00B1, 0x2264, 0x2265, 0x00A5, 0x00B5, 0x2202, 0x2211, 0x220F, 0x03C0, 0x222B, 0x00AA,
    0x00BA, 0x03A9, 0x00E6, 0x00F8, 0x00BF, 0x00A1, 0x00AC, 0x221A, 0x0192, 0x2248, 0x2206, 0x00AB,
    0x00BB, 0x2026, 0x00A0, 0x00C0, 0x00C3, 0x00D5, 0x0152, 0x0153, 0x2013, 0x2014, 0x201C, 0x201D,
    0x2018, 0x2019, 0x00F7, 0x25CA, 0x00FF, 0x0178, 0x2044, 0x20AC, 0x2039, 0x203A, 0xFB01, 0xFB02,
    0x2021, 0x00B7, 0x201A, 0x201E, 0x2030, 0x00C2, 0x00CA, 0x00C1, 0x00CB, 0x00C8, 0x00CD, 0x00CE,
    0x00CF, 0x00CC, 0x00D3, 0x00D4, 0xF8FF, 0x00D2, 0x00DA, 0x00DB, 0x00D9, 0x0131, 0x02C6, 0x02DC,
    0x00AF, 0x02D8, 0x02D9, 0x02DA, 0x00B8, 0x02DD, 0x02DB, 0x02C7,
];

/// MacRoman にする。書けない文字は `?`。全部書けたかも返す。
fn mac_roman(text: &str) -> (Vec<u8>, bool) {
    let mut out = Vec::with_capacity(text.len());
    let mut exact = true;
    for c in text.chars() {
        let code = c as u32;
        if code < 0x80 {
            out.push(code as u8);
        } else if let Some(index) = MAC_ROMAN_HIGH.iter().position(|&m| m as u32 == code) {
            out.push(0x80 + index as u8);
        } else {
            out.push(b'?');
            exact = false;
        }
    }
    (out, exact)
}

/// PackBits（行1本分）。同じ値が 3 つ以上続けば繰り返し（128 個まで）、それ以外は
/// 128 個までの素の並び。2 つ続きは素の並びに含める（分けると短くならない）。
pub fn packbits(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + data.len() / 128 + 1);
    let mut i = 0;
    while i < data.len() {
        let mut run = 1;
        while i + run < data.len() && run < 128 && data[i + run] == data[i] {
            run += 1;
        }
        if run >= 3 {
            out.push((257 - run) as u8);
            out.push(data[i]);
            i += run;
            continue;
        }
        let start = i;
        while i < data.len() && i - start < 128 {
            if i + 2 < data.len() && data[i] == data[i + 1] && data[i] == data[i + 2] {
                break;
            }
            i += 1;
        }
        out.push((i - start - 1) as u8);
        out.extend_from_slice(&data[start..i]);
    }
    out
}

/// 面を行ごとに PackBits にする。返すのは (行の長さの並び, 圧縮した行をつないだもの)。
fn rle_rows(plane: &[u8], width: usize) -> (Vec<u8>, Vec<u8>) {
    let mut counts = Vec::new();
    let mut body = Vec::new();
    for row in plane.chunks_exact(width) {
        let packed = packbits(row);
        counts.extend_from_slice(&(packed.len() as u16).to_be_bytes());
        body.extend(packed);
    }
    (counts, body)
}

/// レイヤーの1チャンネル（行の長さの並び＋行）。圧縮の種類の 2 バイトは含まない。
fn rle_channel(plane: &[u8], width: usize) -> Vec<u8> {
    let (mut counts, body) = rle_rows(plane, width);
    counts.extend(body);
    counts
}

fn pad(out: &mut Vec<u8>, written: usize, divisor: usize) {
    let remainder = written % divisor;
    if remainder != 0 {
        out.resize(out.len() + divisor - remainder, 0);
    }
}

fn pascal(out: &mut Vec<u8>, name: &str) {
    let name = mac_roman(name).0;
    let name = &name[..name.len().min(255)];
    out.push(name.len() as u8);
    out.extend_from_slice(name);
    pad(out, 1 + name.len(), 4);
}

fn tagged(out: &mut Vec<u8>, key: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(b"8BIM");
    out.extend_from_slice(key);
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(data);
}

/// UTF-16 の文字列（長さ＋符号単位）。luni と VersionInfo で使う。
fn unicode_string(out: &mut Vec<u8>, text: &str) {
    out.extend_from_slice(&(text.encode_utf16().count() as u32).to_be_bytes());
    for unit in text.encode_utf16() {
        out.extend_from_slice(&unit.to_be_bytes());
    }
}

/// luni（Unicode の名前、4 の倍数に詰める）。
fn unicode_name(name: &str) -> Vec<u8> {
    let mut data = Vec::new();
    unicode_string(&mut data, name);
    let len = data.len();
    pad(&mut data, len, 4);
    data
}

/// 画像リソース1件（名前は空）。
fn resource(out: &mut Vec<u8>, id: u16, data: &[u8]) {
    out.extend_from_slice(b"8BIM");
    out.extend_from_slice(&id.to_be_bytes());
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(data);
    pad(out, data.len(), 2);
}

/// 区切り（lsct）の種類。
#[derive(Clone, Copy)]
enum Section {
    /// 画素レイヤー（lsct を付けない）。
    Pixels,
    /// グループの始まり（開いたフォルダー）。PSD では中身の後に置く。
    Group,
    /// グループの終わり（`</Layer group>`）。PSD では中身の前に置く。
    End,
}

/// レイヤーレコード1件。チャンネルは (ID, 圧縮したデータ)。
struct Record {
    bounds: [i32; 4],
    channels: Vec<(i16, Vec<u8>)>,
    opacity: u8,
    visible: bool,
    name: String,
    section: Section,
}

impl Record {
    fn write(&self, out: &mut Vec<u8>) {
        for value in self.bounds {
            out.extend_from_slice(&value.to_be_bytes());
        }
        out.extend_from_slice(&(self.channels.len() as u16).to_be_bytes());
        for (id, data) in &self.channels {
            out.extend_from_slice(&id.to_be_bytes());
            out.extend_from_slice(&(data.len() as u32 + 2).to_be_bytes());
        }
        out.extend_from_slice(b"8BIMnorm");
        out.push(self.opacity);
        // クリッピングなし。フラグの bit 1 が非表示、bit 3 は「bit 4 が意味を持つ」
        // （Photoshop 5 以降が立てる）。
        out.push(0);
        out.push(if self.visible { 0x08 } else { 0x0a });
        out.push(0);
        let mut extra = Vec::new();
        extra.extend_from_slice(&0u32.to_be_bytes()); // レイヤーマスクなし
        extra.extend_from_slice(&0u32.to_be_bytes()); // ブレンド条件なし（すべて通す）
        pascal(&mut extra, &self.name);
        match self.section {
            Section::Pixels => {}
            Section::Group => {
                let mut setting = 1u32.to_be_bytes().to_vec();
                setting.extend_from_slice(b"8BIMnorm");
                tagged(&mut extra, b"lsct", &setting);
            }
            Section::End => tagged(&mut extra, b"lsct", &3u32.to_be_bytes()),
        }
        tagged(&mut extra, b"luni", &unicode_name(&self.name));
        out.extend_from_slice(&(extra.len() as u32).to_be_bytes());
        out.extend(extra);
    }

    fn write_channels(&self, out: &mut Vec<u8>) {
        for (_, data) in &self.channels {
            // 空のチャンネル（グループ）は無圧縮、画素は RLE。
            out.extend_from_slice(&(if data.is_empty() { 0u16 } else { 1u16 }).to_be_bytes());
            out.extend_from_slice(data);
        }
    }
}

/// グループの終わりと始まりのレコード（どちらも画素を持たない）。
fn group_records(group: &PsdGroup) -> (Record, Record) {
    let empty = || {
        (-1..=2)
            .map(|id| (id as i16, Vec::new()))
            .collect::<Vec<_>>()
    };
    let end = Record {
        bounds: [0; 4],
        channels: empty(),
        opacity: 255,
        visible: true,
        name: "</Layer group>".into(),
        section: Section::End,
    };
    let start = Record {
        bounds: [0; 4],
        channels: empty(),
        opacity: group.opacity,
        visible: group.visible,
        name: group.name.clone(),
        section: Section::Group,
    };
    (end, start)
}

/// 統合画像の合成。白地（不透明）の上へ、グループを下から「通常」で重ねる。
///
/// グループの中は乗算済みの色と不透明度で重ね（ソースオーバー）、できたグループを
/// フォルダーの不透明度をかけて白地へ重ねる。計算は f32、8 bit へは `floor(x * 255 + 0.5)`。
struct Merged {
    /// 白地に重ねた色（0〜1。不透明なので乗算済みと同じ）。
    canvas: Vec<[f32; 3]>,
    /// 今のグループの乗算済みの色と不透明度。
    group: Vec<[f32; 4]>,
}

impl Merged {
    fn new(len: usize) -> Self {
        Self {
            canvas: vec![[1.0; 3]; len],
            group: Vec::new(),
        }
    }

    fn begin_group(&mut self) {
        self.group.clear();
        self.group.resize(self.canvas.len(), [0.0; 4]);
    }

    /// グループの中へ画素レイヤー1枚（ストレート RGBA）を重ねる。
    fn add_layer(&mut self, rgba: &[u8]) {
        for (pixel, dst) in rgba.chunks_exact(4).zip(&mut self.group) {
            let alpha = pixel[3] as f32 / 255.0;
            let keep = 1.0 - alpha;
            for channel in 0..3 {
                dst[channel] = pixel[channel] as f32 / 255.0 * alpha + dst[channel] * keep;
            }
            dst[3] = alpha + dst[3] * keep;
        }
    }

    /// できたグループを不透明度 opacity（0〜1）で白地へ重ねる。
    fn end_group(&mut self, opacity: f32) {
        for (dst, src) in self.canvas.iter_mut().zip(&self.group) {
            let keep = 1.0 - src[3] * opacity;
            for channel in 0..3 {
                dst[channel] = dst[channel] * keep + src[channel] * opacity;
            }
        }
    }

    /// R・G・B の面。
    fn planes(&self) -> [Vec<u8>; 3] {
        let byte = |v: f32| (v * 255.0 + 0.5).floor().clamp(0.0, 255.0) as u8;
        [0, 1, 2].map(|channel| self.canvas.iter().map(|c| byte(c[channel])).collect())
    }
}

/// 書き出すグループ（文書のレイヤー1本）。
#[derive(Clone, Debug)]
pub struct PsdGroup {
    /// フォルダー名。
    pub name: String,
    /// 不透明度（0〜255）。
    pub opacity: u8,
    /// 表示するか。
    pub visible: bool,
    /// 画素レイヤーの名前（絵は書くときに `pixels` で1枚ずつ受け取る）。
    pub layers: Vec<String>,
}

/// 画素レイヤーの絵（グループの番号, グループの中の番号）→ ストレート RGBA。
pub type PixelSource<'a> = dyn FnMut(usize, usize) -> Result<Vec<u8>, Error> + 'a;

/// PSD のバイト列を組む。groups は下のレイヤーから。絵は1枚ずつ受け取って圧縮するので、
/// キーの数だけ画像を抱えない。progress は (書いた枚数, 全体) を受け、false なら止めて Err。
/// tag が Srgb なら sRGB の ICC プロファイルを画像リソースに入れる（画素は同じ）。
pub fn psd_bytes(
    width: usize,
    height: usize,
    groups: &[PsdGroup],
    tag: ColorTag,
    pixels: &mut PixelSource<'_>,
    progress: &mut dyn FnMut(usize, usize) -> bool,
) -> Result<Vec<u8>, Error> {
    if width == 0 || height == 0 {
        return Err(Error::Invalid("PSD: 画像の大きさが 0 です".into()));
    }
    let len = width * height;
    let total: usize = groups.iter().map(|g| g.layers.len()).sum();
    let mut done = 0;
    let mut merged = Merged::new(len);
    let mut records = Vec::new();
    let full = [0, 0, height as i32, width as i32];
    for (group_index, group) in groups.iter().enumerate() {
        // レコードは下から。グループは「終わり → 中身 → 始まり」の順に並ぶ。
        let (end, start) = group_records(group);
        records.push(end);
        merged.begin_group();
        for (layer_index, name) in group.layers.iter().enumerate() {
            if !progress(done, total) {
                return Err(Error::Invalid("PSD: 中止しました".into()));
            }
            let rgba = pixels(group_index, layer_index)?;
            if rgba.len() != len * 4 {
                return Err(Error::Invalid("PSD: 画像の大きさが違います".into()));
            }
            let plane =
                |channel: usize| -> Vec<u8> { rgba.chunks_exact(4).map(|p| p[channel]).collect() };
            records.push(Record {
                bounds: full,
                channels: [(-1, 3), (0, 0), (1, 1), (2, 2)]
                    .map(|(id, channel)| (id, rle_channel(&plane(channel), width)))
                    .into(),
                opacity: 255,
                visible: true,
                name: name.clone(),
                section: Section::Pixels,
            });
            if group.visible {
                merged.add_layer(&rgba);
            }
            done += 1;
        }
        if group.visible {
            merged.end_group(group.opacity as f32 / 255.0);
        }
        records.push(start);
    }
    progress(total, total);

    let mut out = Vec::new();
    out.extend_from_slice(b"8BPS");
    out.extend_from_slice(&1u16.to_be_bytes()); // PSD（PSB ではない）
    out.extend_from_slice(&[0; 6]);
    out.extend_from_slice(&3u16.to_be_bytes()); // 統合画像のチャンネル数（RGB）
    out.extend_from_slice(&(height as u32).to_be_bytes());
    out.extend_from_slice(&(width as u32).to_be_bytes());
    out.extend_from_slice(&8u16.to_be_bytes());
    out.extend_from_slice(&3u16.to_be_bytes()); // RGB
    out.extend_from_slice(&0u32.to_be_bytes()); // 色モードのデータ

    // 画像リソース：VersionInfo（0x0421）。印を付けるときは ICC プロファイル（0x040F）を先に。
    let mut resources = Vec::new();
    if tag == ColorTag::Srgb {
        resource(&mut resources, 0x040F, &super::icc::srgb_profile());
    }
    let mut version = 1u32.to_be_bytes().to_vec();
    version.push(1); // 統合画像あり
    unicode_string(&mut version, WRITER_NAME);
    unicode_string(&mut version, WRITER_NAME);
    version.extend_from_slice(&1u32.to_be_bytes());
    resource(&mut resources, 0x0421, &version);
    out.extend_from_slice(&(resources.len() as u32).to_be_bytes());
    out.extend(resources);

    // レイヤーとマスクの情報。レイヤー数は正（統合画像に透明度の面はない）。
    let mut info = (records.len() as i16).to_be_bytes().to_vec();
    for record in &records {
        record.write(&mut info);
    }
    for record in &records {
        record.write_channels(&mut info);
    }
    let info_len = info.len();
    pad(&mut info, info_len, 4);
    let mut section = (info.len() as u32).to_be_bytes().to_vec();
    section.extend(info);
    section.extend_from_slice(&0u32.to_be_bytes()); // 全体のレイヤーマスクなし
    out.extend_from_slice(&(section.len() as u32).to_be_bytes());
    out.extend(section);

    // 統合画像（RLE）：全チャンネルの行の長さの並びを先に、そのあと行。
    out.extend_from_slice(&1u16.to_be_bytes());
    let rows: Vec<(Vec<u8>, Vec<u8>)> = merged
        .planes()
        .iter()
        .map(|plane| rle_rows(plane, width))
        .collect();
    for (counts, _) in &rows {
        out.extend_from_slice(counts);
    }
    for (_, body) in rows {
        out.extend(body);
    }
    Ok(out)
}

/// 文書のフォルダー名・不透明度・表示とキーの位置 (コマ, レイヤー)（`psd_dialog` が作るグループ）。
pub fn document_groups(document: &Document) -> Vec<(PsdGroup, Vec<(usize, usize)>)> {
    let mut groups = Vec::new();
    for (layer, track_id) in document.track_order().iter().enumerate() {
        let Some(track) = document.track(*track_id) else {
            continue;
        };
        let settings = &track.settings;
        let name = if settings.name.is_empty() {
            default_layer_name(layer)
        } else {
            settings.name.clone()
        };
        let opacity = (settings.opacity * 255.0)
            .round_ties_even()
            .clamp(0.0, 255.0) as u8;
        let mut names = Vec::new();
        let mut keys = Vec::new();
        for (frame, frame_id) in document.frame_order().iter().enumerate() {
            let Some(position) = document
                .frame(*frame_id)
                .and_then(|row| row.positions.get(track_id))
            else {
                continue;
            };
            if !has_content(position) || position.pending {
                continue;
            }
            names.push(format!("{name}{:04}", names.len() + 1));
            keys.push((frame, layer));
        }
        let group = PsdGroup {
            name,
            opacity,
            visible: settings.visible,
            layers: names,
        };
        groups.push((group, keys));
    }
    groups
}

/// 文書を PSD にする。書けるキーがなければ None（Qt の「書き出せるキーフレームがありません。」）。
/// 返すのは (バイト列, キーの数)。キーの絵は PNG の書き出しと同じ画素（Qt の乗算済みの往復）。
pub fn document_psd(
    document: &Document,
    tag: ColorTag,
    progress: &mut dyn FnMut(usize, usize) -> bool,
) -> Result<Option<(Vec<u8>, usize)>, Error> {
    let (width, height) = document.size();
    let planned = document_groups(document);
    let keys: usize = planned.iter().map(|(_, k)| k.len()).sum();
    if keys == 0 {
        return Ok(None);
    }
    let groups: Vec<PsdGroup> = planned.iter().map(|(g, _)| g.clone()).collect();
    let mut pixels = |group: usize, layer: usize| -> Result<Vec<u8>, Error> {
        let (frame, layer_index) = planned[group].1[layer];
        let mut pixels = match slot_image(document, frame, layer_index) {
            Some(image) => image.rgba().to_vec(),
            None => vec![0; width * height * 4],
        };
        qt_premultiplied_roundtrip(&mut pixels, width);
        Ok(pixels)
    };
    let data = psd_bytes(width, height, &groups, tag, &mut pixels, progress)?;
    Ok(Some((data, keys)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::psd::{composite_psd, read_psd};

    /// PackBits を戻す（試験用）。
    fn unpack(mut data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        while let [header, rest @ ..] = data {
            let n = *header as i8;
            if n >= 0 {
                let count = n as usize + 1;
                out.extend_from_slice(&rest[..count]);
                data = &rest[count..];
            } else {
                out.extend(std::iter::repeat_n(rest[0], (1 - n as isize) as usize));
                data = &rest[1..];
            }
        }
        out
    }

    #[test]
    fn packbits_round_trips() {
        assert_eq!(packbits(b""), Vec::<u8>::new());
        assert_eq!(packbits(&[7]), vec![0, 7]);
        assert_eq!(packbits(&[5, 5]), vec![1, 5, 5]);
        assert_eq!(packbits(b"AAABCCCC"), vec![254, b'A', 0, b'B', 253, b'C']);
        assert_eq!(packbits(&[9; 300]), vec![129, 9, 129, 9, 213, 9]);
        let mut seed = 1u32;
        for len in [1, 2, 3, 127, 128, 129, 130, 255, 256, 1000] {
            for runs in [false, true] {
                let data: Vec<u8> = (0..len)
                    .map(|i| {
                        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                        if runs && (i / 5) % 2 == 0 {
                            3
                        } else {
                            (seed >> 16) as u8
                        }
                    })
                    .collect();
                let packed = packbits(&data);
                assert!(packed.len() <= data.len() + data.len().div_ceil(128));
                assert_eq!(unpack(&packed), data, "len {len}");
            }
        }
    }

    #[test]
    fn mac_roman_names() {
        assert_eq!(mac_roman("Aé"), (vec![b'A', 0x8e], true));
        assert_eq!(mac_roman("線画1"), (vec![b'?', b'?', b'1'], false));
    }

    fn tiny() -> (Vec<PsdGroup>, Vec<Vec<u8>>) {
        // 4×2。半透明・透明・不透明の画素を混ぜる。
        let mut first = vec![0u8; 4 * 2 * 4];
        first[4..8].copy_from_slice(&[10, 20, 30, 100]);
        first[(4 + 2) * 4..(4 + 2) * 4 + 4].copy_from_slice(&[200, 20, 30, 255]);
        let mut second = vec![0u8; 4 * 2 * 4];
        second[4..8].copy_from_slice(&[250, 0, 0, 128]);
        second[8..12].copy_from_slice(&[0, 0, 255, 255]);
        let groups = vec![
            PsdGroup {
                name: "Aé".into(),
                opacity: 128,
                visible: false,
                layers: vec!["Aé0001".into()],
            },
            PsdGroup {
                name: "線画".into(),
                opacity: 140,
                visible: true,
                layers: vec!["線画0001".into(), "線画0002".into()],
            },
        ];
        (groups, vec![first.clone(), first, second])
    }

    fn write(tag: ColorTag) -> Vec<u8> {
        let (groups, images) = tiny();
        let mut next = images.into_iter();
        psd_bytes(
            4,
            2,
            &groups,
            tag,
            &mut |_, _| Ok(next.next().unwrap()),
            &mut |_, _| true,
        )
        .unwrap()
    }

    #[test]
    fn tiny_document_reads_back() {
        let bytes = write(ColorTag::Untagged);
        assert!(!bytes.windows(6).any(|w| w == b"8BIM\x04\x0f"));
        let read = read_psd(&bytes, &mut |_, _| true).unwrap().unwrap();
        assert_eq!((read.width, read.height, read.skipped), (4, 2, 0));
        let summary: Vec<_> = read
            .tracks
            .iter()
            .map(|t| {
                (
                    t.name.as_str(),
                    t.visible,
                    (t.opacity * 255.0).round() as u8,
                )
            })
            .collect();
        assert_eq!(summary, [("Aé", false, 128), ("線画", true, 140)]);
        // 読み込みは非表示のグループを描かないので、画素は表示しているグループで比べる。
        let (_, images) = tiny();
        assert_eq!(read.tracks[0].images.len(), 1);
        // 透明な画素の色は読み手が決める（pma-core は白）ので、アルファが 0 の所は不透明度だけ。
        for (got, want) in read.tracks[1].images.iter().zip(&images[1..]) {
            for (g, w) in got.chunks_exact(4).zip(want.chunks_exact(4)) {
                assert_eq!(g[3], w[3]);
                if w[3] > 0 {
                    assert_eq!(g, w);
                }
            }
        }

        // 統合画像：表示しているグループ（線画）だけを白地に重ねた不透明な色。
        let (width, height, merged) = composite_psd(&bytes).unwrap();
        assert_eq!((width, height), (4, 2));
        assert!(merged.chunks_exact(4).all(|p| p[3] == 255));
        assert_eq!(&merged[..4], [255, 255, 255, 255]);
        assert_eq!(&merged[8..12], [115, 115, 255, 255]);
    }

    #[test]
    fn srgb_tag_only_adds_the_icc_resource() {
        let bytes = write(ColorTag::Untagged);
        let tagged = write(ColorTag::Srgb);
        let icc = crate::export::icc::srgb_profile();
        let resource_len =
            |data: &[u8]| u32::from_be_bytes(data[30..34].try_into().unwrap()) as usize;
        let added = 12 + icc.len() + icc.len() % 2;
        assert_eq!(resource_len(&tagged), resource_len(&bytes) + added);
        assert_eq!(&tagged[34..38], b"8BIM");
        assert_eq!(&tagged[38..40], &0x040Fu16.to_be_bytes());
        assert_eq!(&tagged[46..46 + icc.len()], icc.as_slice());
        assert_eq!(&tagged[..30], &bytes[..30]);
        assert_eq!(&tagged[34 + added..], &bytes[34..]);
    }

    #[test]
    fn version_info_names_this_app() {
        let bytes = write(ColorTag::Untagged);
        let name: Vec<u8> = WRITER_NAME
            .encode_utf16()
            .flat_map(u16::to_be_bytes)
            .collect();
        assert_eq!(bytes.windows(name.len()).filter(|w| *w == name).count(), 2);
    }
}
