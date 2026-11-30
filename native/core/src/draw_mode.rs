//! 描画モードと描画範囲（issue #103）。
//!
//! 色を塗るツールは、まず「通常」の塗り方で結果を作る。そのあとここで、
//! 描画モード（通常・消去・合成）と描画範囲（塗ってよい画素）を当てる。
//!
//! - 消去：塗る色を消しゴム（純白）に替えて塗るだけなので、ここでは扱わない。
//! - 合成：塗った画素を見分けるため、ツールには絵に無い色（[`marker_colors`]）で塗ってもらい、
//!   その色の画素を、塗る前の画素と描画色の合成に置き換える（[`apply`]）。
//! - 描画範囲：塗る前の絵から塗ってよい画素を決め（[`range_mask`]）、範囲の外は塗る前に戻す。
//!
//! 合成の式は W3C の Compositing and Blending Level 1 と同じ（減算・除算・焼き込み（リニア）・
//! 加算（発光）は一般的なペイントソフトの式）。透明は扱わず、不透明な画素どうしで計算する。

use crate::fill::islands::enclosed_by;
use crate::fill::target::{fill_target_mask, TargetColor};

/// 合成モード。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blend {
    Multiply,
    Darken,
    ColorBurn,
    LinearBurn,
    Screen,
    Lighten,
    ColorDodge,
    Add,
    Overlay,
    SoftLight,
    HardLight,
    Difference,
    Exclusion,
    Subtract,
    Divide,
    Hue,
    Saturation,
    Color,
    Luminosity,
}

/// 合成モードの名前（設定に書く値）。並びは画面のプルダウンと同じ。
pub const BLEND_NAMES: &[(&str, Blend)] = &[
    ("multiply", Blend::Multiply),
    ("darken", Blend::Darken),
    ("color_burn", Blend::ColorBurn),
    ("linear_burn", Blend::LinearBurn),
    ("screen", Blend::Screen),
    ("lighten", Blend::Lighten),
    ("color_dodge", Blend::ColorDodge),
    ("add", Blend::Add),
    ("overlay", Blend::Overlay),
    ("soft_light", Blend::SoftLight),
    ("hard_light", Blend::HardLight),
    ("difference", Blend::Difference),
    ("exclusion", Blend::Exclusion),
    ("subtract", Blend::Subtract),
    ("divide", Blend::Divide),
    ("hue", Blend::Hue),
    ("saturation", Blend::Saturation),
    ("color", Blend::Color),
    ("luminosity", Blend::Luminosity),
];

/// 描画モード。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Erase,
    Blend(Blend),
}

impl Mode {
    /// 設定の値から。知らない名前は通常。
    pub fn from_name(name: &str) -> Self {
        match name {
            "erase" => Self::Erase,
            _ => BLEND_NAMES
                .iter()
                .find(|(n, _)| *n == name)
                .map_or(Self::Normal, |(_, b)| Self::Blend(*b)),
        }
    }
}

/// 合成のときの扱い。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlendOptions {
    /// 透明な所は描画色をそのまま塗る（OFF なら透明な所には塗らない）。
    pub transparent_normal: bool,
    /// 合成の結果がちょうど白（#FFFFFF）になった所を #FEFEFE にする（OFF なら透明になる）。
    pub white_to_fe: bool,
}

impl Default for BlendOptions {
    fn default() -> Self {
        Self {
            transparent_normal: true,
            white_to_fe: true,
        }
    }
}

const WHITE: [u8; 3] = [255, 255, 255];

fn separable(blend: Blend, b: f64, s: f64) -> f64 {
    let screen = |b: f64, s: f64| b + s - b * s;
    let hard_light = |b: f64, s: f64| {
        if s <= 0.5 {
            b * 2.0 * s
        } else {
            screen(b, 2.0 * s - 1.0)
        }
    };
    match blend {
        Blend::Multiply => b * s,
        Blend::Darken => b.min(s),
        Blend::ColorBurn => {
            if b >= 1.0 {
                1.0
            } else if s <= 0.0 {
                0.0
            } else {
                1.0 - ((1.0 - b) / s).min(1.0)
            }
        }
        Blend::LinearBurn => (b + s - 1.0).max(0.0),
        Blend::Screen => screen(b, s),
        Blend::Lighten => b.max(s),
        Blend::ColorDodge => {
            if b <= 0.0 {
                0.0
            } else if s >= 1.0 {
                1.0
            } else {
                (b / (1.0 - s)).min(1.0)
            }
        }
        Blend::Add => (b + s).min(1.0),
        Blend::Overlay => hard_light(s, b),
        Blend::SoftLight => {
            if s <= 0.5 {
                b - (1.0 - 2.0 * s) * b * (1.0 - b)
            } else {
                let d = if b <= 0.25 {
                    ((16.0 * b - 12.0) * b + 4.0) * b
                } else {
                    b.sqrt()
                };
                b + (2.0 * s - 1.0) * (d - b)
            }
        }
        Blend::HardLight => hard_light(b, s),
        Blend::Difference => (b - s).abs(),
        Blend::Exclusion => b + s - 2.0 * b * s,
        Blend::Subtract => (b - s).max(0.0),
        Blend::Divide => {
            if s <= 0.0 {
                if b <= 0.0 {
                    0.0
                } else {
                    1.0
                }
            } else {
                (b / s).min(1.0)
            }
        }
        Blend::Hue | Blend::Saturation | Blend::Color | Blend::Luminosity => unreachable!(),
    }
}

type Rgb = [f64; 3];

fn lum(c: Rgb) -> f64 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

fn clip_color(c: Rgb) -> Rgb {
    let l = lum(c);
    let n = c[0].min(c[1]).min(c[2]);
    let x = c[0].max(c[1]).max(c[2]);
    let mut out = c;
    if n < 0.0 {
        for v in &mut out {
            *v = l + (*v - l) * l / (l - n);
        }
    }
    if x > 1.0 {
        for v in &mut out {
            *v = l + (*v - l) * (1.0 - l) / (x - l);
        }
    }
    out
}

fn set_lum(c: Rgb, l: f64) -> Rgb {
    let d = l - lum(c);
    clip_color([c[0] + d, c[1] + d, c[2] + d])
}

fn sat(c: Rgb) -> f64 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}

fn set_sat(c: Rgb, s: f64) -> Rgb {
    let mut idx = [0usize, 1, 2];
    idx.sort_by(|&a, &b| c[a].total_cmp(&c[b]));
    let (min, mid, max) = (idx[0], idx[1], idx[2]);
    let mut out = [0.0; 3];
    if c[max] > c[min] {
        out[mid] = (c[mid] - c[min]) * s / (c[max] - c[min]);
        out[max] = s;
    }
    out
}

/// 不透明な下地 `base` に描画色 `paint` を合成した色。
pub fn blend_rgb(blend: Blend, base: [u8; 3], paint: [u8; 3]) -> [u8; 3] {
    let b = base.map(|v| v as f64 / 255.0);
    let s = paint.map(|v| v as f64 / 255.0);
    let out = match blend {
        Blend::Hue => set_lum(set_sat(s, sat(b)), lum(b)),
        Blend::Saturation => set_lum(set_sat(b, sat(s)), lum(b)),
        Blend::Color => set_lum(s, lum(b)),
        Blend::Luminosity => set_lum(b, lum(s)),
        _ => [
            separable(blend, b[0], s[0]),
            separable(blend, b[1], s[1]),
            separable(blend, b[2], s[2]),
        ],
    };
    out.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// 1 画素の合成（RGBA）。透明な下地と白飛びの扱いもここで決める。
/// `opacity` は塗りの不透明度（1 で合成の結果そのもの）。
pub fn blend_pixel(
    blend: Blend,
    base: [u8; 4],
    paint: [u8; 3],
    options: BlendOptions,
    opacity: f64,
) -> [u8; 4] {
    let opaque = |rgb: [u8; 3]| -> [u8; 4] {
        if rgb == WHITE {
            if options.white_to_fe {
                [254, 254, 254, 255]
            } else {
                [0, 0, 0, 0]
            }
        } else {
            [rgb[0], rgb[1], rgb[2], 255]
        }
    };
    // 純白は消しゴムで消した所と同じ扱い（背景）。透明と同じにする。
    if base[3] == 0 || base[..3] == WHITE {
        if !options.transparent_normal || paint == WHITE {
            return base;
        }
        // 透明な所は描画色をそのまま（不透明度は白い下地と混ぜる。塗りの不透明度と同じ）。
        let rgb = mix([255, 255, 255], paint, opacity);
        return if rgb == WHITE {
            [254, 254, 254, 255]
        } else {
            [rgb[0], rgb[1], rgb[2], 255]
        };
    }
    let under = [base[0], base[1], base[2]];
    let rgb = mix(under, blend_rgb(blend, under, paint), opacity);
    opaque(rgb)
}

fn mix(base: [u8; 3], top: [u8; 3], amount: f64) -> [u8; 3] {
    let a = amount.clamp(0.0, 1.0);
    if a >= 0.999_999 {
        return top;
    }
    let mut out = [0u8; 3];
    for c in 0..3 {
        out[c] = (base[c] as f64 * (1.0 - a) + top[c] as f64 * a)
            .round_ties_even()
            .clamp(0.0, 255.0) as u8;
    }
    out
}

/// 描画範囲。バケツの「対象色」と同じ名前。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Range {
    All,
    Target(TargetColor),
    /// 透明以外と、その中の透明（端からたどれない透明）。
    OpaqueAndInnerTransparent,
    /// 透明と、透明に閉じ込められた透明以外。
    TransparentAndClosedOpaque,
}

impl Range {
    pub fn from_name(name: &str) -> Self {
        match name {
            "transparent" => Self::Target(TargetColor::Transparent),
            "surrounded_by_transparent" => Self::Target(TargetColor::SurroundedByTransparent),
            "black" => Self::Target(TargetColor::Black),
            "surrounded_by_black" => Self::Target(TargetColor::SurroundedByBlack),
            "white_transparent" => Self::Target(TargetColor::WhiteTransparent),
            "surrounded_by_white_transparent" => {
                Self::Target(TargetColor::SurroundedByWhiteTransparent)
            }
            "faint_as_transparent" => Self::Target(TargetColor::FaintAsTransparent),
            "opaque_and_inner_transparent" => Self::OpaqueAndInnerTransparent,
            "transparent_and_closed_opaque" => Self::TransparentAndClosedOpaque,
            _ => Self::All,
        }
    }
}

/// 塗ってよい画素（0/1、行優先）。「すべての色」なら None（どこでも塗れる）。
pub fn range_mask(rgba: &[u8], width: usize, height: usize, range: Range) -> Option<Vec<u8>> {
    let with_enclosed = |region_target: TargetColor, inside_transparent: bool| {
        let region = fill_target_mask(rgba, width, height, region_target);
        let holes = enclosed_by(&region, width, height).unwrap_or_default();
        let mut out = region;
        for (i, hole) in holes.iter().enumerate() {
            if *hole != 0 && ((rgba[i * 4 + 3] == 0) == inside_transparent) {
                out[i] = 1;
            }
        }
        out
    };
    match range {
        Range::All => None,
        Range::Target(target) => Some(fill_target_mask(rgba, width, height, target)),
        Range::OpaqueAndInnerTransparent => {
            Some(with_enclosed(TargetColor::SurroundedByTransparent, true))
        }
        Range::TransparentAndClosedOpaque => Some(with_enclosed(TargetColor::Transparent, false)),
    }
}

/// 絵に無い色（合成で塗った画素を見分けるための色）を `count` 個。白は消しゴムなので使わない。
/// `images` は RGBA の絵（いくつでも。どれにも無い色を選ぶ）。
pub fn marker_colors(images: &[&[u8]], count: usize) -> Vec<[u8; 3]> {
    // ほぼ使われない暗い色（各成分 0〜31）から順に探す。
    let mut seen = vec![false; 1 << 15];
    for rgba in images {
        for p in rgba.chunks_exact(4) {
            if p[3] != 0 && p[0] < 32 && p[1] < 32 && p[2] < 32 {
                seen[(p[0] as usize) << 10 | (p[1] as usize) << 5 | p[2] as usize] = true;
            }
        }
    }
    // (1,2,3) から始め、見つからなければ順に。32³ 色すべてが使われていることはまず無い。
    let mut out = Vec::with_capacity(count);
    for i in 0..seen.len() {
        if out.len() == count {
            break;
        }
        let key = (i + (1 << 10 | 2 << 5 | 3)) % seen.len();
        if !seen[key] {
            out.push([(key >> 10) as u8, (key >> 5 & 31) as u8, (key & 31) as u8]);
        }
    }
    out
}

/// 描画モードの当て方。
#[derive(Clone, Debug)]
pub struct Apply<'a> {
    /// 合成するなら、その合成。
    pub blend: Option<Blend>,
    /// ツールに塗ってもらった目印の色と、それが表す描画色（合成のとき）。
    pub markers: &'a [([u8; 3], [u8; 3])],
    pub options: BlendOptions,
    /// 塗りの不透明度（合成のとき。ツールには 1 で塗ってもらう）。
    pub opacity: f64,
    /// 塗ってよい画素（絵全体、行優先）。None ならどこでも。
    pub range: Option<&'a [u8]>,
}

impl Apply<'_> {
    /// 何もしない（通常・すべての色）。
    pub fn is_identity(&self) -> bool {
        self.blend.is_none() && self.range.is_none()
    }
}

/// 塗る前の画素 `before` と、ツールが塗った画素 `after`（どちらも `rect` の範囲の RGBA）から、
/// 描画モードと描画範囲を当てた画素を返す。`width` は絵全体の幅（`range` の添字に使う）。
pub fn apply(
    before: &[u8],
    after: &[u8],
    rect: (usize, usize, usize, usize),
    width: usize,
    how: &Apply<'_>,
) -> Vec<u8> {
    let (x0, y0, w, h) = rect;
    let mut out = after.to_vec();
    if how.is_identity() {
        return out;
    }
    for row in 0..h {
        for col in 0..w {
            let i = (row * w + col) * 4;
            let b = [before[i], before[i + 1], before[i + 2], before[i + 3]];
            let a = [after[i], after[i + 1], after[i + 2], after[i + 3]];
            if a == b {
                continue;
            }
            let allowed = how
                .range
                .is_none_or(|m| m[(y0 + row) * width + x0 + col] != 0);
            let px = if !allowed {
                b
            } else if let Some(blend) = how.blend {
                let rgb = [a[0], a[1], a[2]];
                match how.markers.iter().find(|(m, _)| a[3] != 0 && *m == rgb) {
                    Some((_, paint)) => blend_pixel(blend, b, *paint, how.options, how.opacity),
                    // 目印以外（消しゴムなど）はツールが塗ったまま。
                    None => a,
                }
            } else {
                a
            };
            out[i..i + 4].copy_from_slice(&px);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_names_round_trip() {
        assert_eq!(Mode::from_name("normal"), Mode::Normal);
        assert_eq!(Mode::from_name("erase"), Mode::Erase);
        assert_eq!(Mode::from_name("multiply"), Mode::Blend(Blend::Multiply));
        assert_eq!(
            Mode::from_name("luminosity"),
            Mode::Blend(Blend::Luminosity)
        );
        assert_eq!(Mode::from_name("???"), Mode::Normal);
        assert_eq!(BLEND_NAMES.len(), 19);
    }

    #[test]
    fn separable_blends_match_the_usual_formulas() {
        let base = [200, 100, 0];
        let paint = [128, 128, 128];
        assert_eq!(blend_rgb(Blend::Multiply, base, paint), [100, 50, 0]);
        assert_eq!(blend_rgb(Blend::Screen, base, [0, 0, 0]), base);
        assert_eq!(blend_rgb(Blend::Darken, base, paint), [128, 100, 0]);
        assert_eq!(blend_rgb(Blend::Lighten, base, paint), [200, 128, 128]);
        assert_eq!(blend_rgb(Blend::Difference, base, paint), [72, 28, 128]);
        assert_eq!(blend_rgb(Blend::Subtract, base, paint), [72, 0, 0]);
        assert_eq!(blend_rgb(Blend::Add, base, paint), [255, 228, 128]);
        assert_eq!(blend_rgb(Blend::LinearBurn, base, paint), [73, 0, 0]);
        assert_eq!(
            blend_rgb(Blend::Divide, [100, 0, 50], [0, 0, 100]),
            [255, 0, 128]
        );
    }

    #[test]
    fn non_separable_blends_keep_the_right_component() {
        let red = [255, 0, 0];
        let grey = [128, 128, 128];
        // 輝度：下地の色味のまま、描画色の明るさ。灰色に塗ると彩度はそのまま明るさだけ。
        let lum_of = |c: [u8; 3]| 0.3 * c[0] as f64 + 0.59 * c[1] as f64 + 0.11 * c[2] as f64;
        let out = blend_rgb(Blend::Luminosity, red, grey);
        assert!((lum_of(out) - lum_of(grey)).abs() < 1.5);
        // カラー：灰色の下地に赤を塗ると、下地の明るさの赤みがかった色。
        let out = blend_rgb(Blend::Color, grey, red);
        assert!(out[0] > out[1] && out[1] == out[2]);
        assert!((lum_of(out) - lum_of(grey)).abs() < 1.5);
        // 彩度：灰色（彩度 0）を塗ると灰色になる。
        let out = blend_rgb(Blend::Saturation, red, grey);
        assert_eq!(out[0], out[1]);
        assert_eq!(out[1], out[2]);
        // 色相：灰色の下地は彩度 0 なので変わらない。
        assert_eq!(blend_rgb(Blend::Hue, grey, red), grey);
    }

    #[test]
    fn transparent_and_white_results_follow_the_options() {
        let on = BlendOptions::default();
        let off = BlendOptions {
            transparent_normal: false,
            white_to_fe: false,
        };
        // 透明な所：ON なら描画色、OFF なら塗らない。
        assert_eq!(
            blend_pixel(Blend::Multiply, [0, 0, 0, 0], [10, 20, 30], on, 1.0),
            [10, 20, 30, 255]
        );
        assert_eq!(
            blend_pixel(Blend::Multiply, [0, 0, 0, 0], [10, 20, 30], off, 1.0),
            [0, 0, 0, 0]
        );
        // 純白（背景）も透明と同じ。
        let white = [255, 255, 255, 255];
        assert_eq!(
            blend_pixel(Blend::Multiply, white, [10, 20, 30], on, 1.0),
            [10, 20, 30, 255]
        );
        assert_eq!(
            blend_pixel(Blend::Multiply, white, [10, 20, 30], off, 1.0),
            white
        );
        // 白飛び：ON なら #FEFEFE、OFF なら透明（白は消しゴム）。
        let white = blend_pixel(
            Blend::Screen,
            [200, 200, 200, 255],
            [255, 255, 255],
            on,
            1.0,
        );
        assert_eq!(white, [254, 254, 254, 255]);
        let white = blend_pixel(
            Blend::Screen,
            [200, 200, 200, 255],
            [255, 255, 255],
            off,
            1.0,
        );
        assert_eq!(white, [0, 0, 0, 0]);
    }

    #[test]
    fn apply_blends_only_marker_pixels_inside_the_range() {
        // 1×3：左は範囲の外、真ん中は目印で塗った、右は塗っていない。
        let before = [100, 100, 100, 255, 100, 100, 100, 255, 100, 100, 100, 255];
        let marker = [1, 2, 3];
        let after = [1, 2, 3, 255, 1, 2, 3, 255, 100, 100, 100, 255];
        let range = [0u8, 1, 1];
        let markers = [(marker, [128, 128, 128])];
        let how = Apply {
            blend: Some(Blend::Multiply),
            markers: &markers,
            options: BlendOptions::default(),
            opacity: 1.0,
            range: Some(&range),
        };
        let out = apply(&before, &after, (0, 0, 3, 1), 3, &how);
        assert_eq!(&out[0..4], &[100, 100, 100, 255]);
        assert_eq!(&out[4..8], &[50, 50, 50, 255]);
        assert_eq!(&out[8..12], &[100, 100, 100, 255]);
    }

    #[test]
    fn range_with_enclosed_holes() {
        // 5×5 の枠（不透明）の中の 1 画素だけ透明。端の透明は含めない。
        let (w, h) = (5, 5);
        let mut rgba = vec![0u8; w * h * 4];
        for y in 1..4 {
            for x in 1..4 {
                if (x, y) != (2, 2) {
                    rgba[(y * w + x) * 4 + 3] = 255;
                }
            }
        }
        let mask = range_mask(&rgba, w, h, Range::OpaqueAndInnerTransparent).unwrap();
        assert_eq!(mask[2 * w + 2], 1, "囲まれた透明は含む");
        assert_eq!(mask[0], 0, "端の透明は含まない");
        assert_eq!(mask[w + 1], 1);
        assert!(range_mask(&rgba, w, h, Range::All).is_none());
    }

    #[test]
    fn marker_avoids_colours_in_the_picture() {
        let rgba = [1, 2, 3, 255, 0, 0, 0, 255];
        let m = marker_colors(&[&rgba], 2);
        assert_eq!(m.len(), 2);
        assert_ne!(m[0], m[1]);
        for c in m {
            assert_ne!(c, [1, 2, 3]);
            assert_ne!(c, [0, 0, 0]);
        }
    }
}
