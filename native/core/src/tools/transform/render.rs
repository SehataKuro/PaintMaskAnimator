//! 変形した画像を描く（通常の変形・メッシュ・クオリティ変形）。
//!
//! Python の `_project_transform_source`・`_mesh_preview_image`・`_tp_mask_preview_image`
//! に対応する。どれも「透明なレイヤーの大きさの画像に、変形した元の画像を描いたもの」を
//! 作る。ここでは画素のある範囲（`window`）だけを持つ乗算済みの画像として返す。

use super::geometry::{curved_mesh_points, homography, invert3, outer_polygon, quad_transform, Pt};
use crate::compose::painter::{draw_image_at, Device};
use crate::compose::{premultiply, unpremultiply, PremulImage};
use crate::image::Rect;
use crate::image_ops::line_tidy::is_line_colour;
use crate::image_ops::line_tidy::redraw::{strokes_by_colour, Strokes};
use crate::image_ops::line_tidy::Mask;
use crate::mask_transform::{
    labels_to_rgba, render_mesh, render_quad, splat_labels, ForwardMap, Homography, LabelImage,
    Mesh,
};
use crate::Error;
use rustc_hash::{FxHashMap, FxHashSet};

/// RGB の色。
pub type Rgb = [u8; 3];

/// クオリティ変形で、1 つの色を 1 つの番号にする上限（`TP_MASK_MAX_TRANSFORM_COLORS`）。
pub const MAX_TRANSFORM_COLORS: usize = 4096;
/// 被覆を数える 1 画素あたりの縦横の分割数（`mask_transform.DEFAULT_SUBSAMPLES`）。
pub const SUBSAMPLES: usize = 4;
/// メッシュの逆写像で一度に解く行数（`mask_transform.DEFAULT_BAND_ROWS`）。
pub const BAND_ROWS: usize = 64;

/// 変形の形（描くのに要る値だけ）。
#[derive(Clone, Debug, PartialEq)]
pub struct Shape<'a> {
    /// メッシュ変形か（偽なら四角形の 4 点）。
    pub mesh: bool,
    /// 変形の点。
    pub points: &'a [Pt],
    /// メッシュの基準格子。
    pub reference: &'a [Pt],
    /// メッシュの横の点の数。
    pub cols: usize,
    /// メッシュの縦の点の数。
    pub rows: usize,
}

/// 描いた結果。`window` はレイヤーの座標での範囲、`pixels` はその範囲の乗算済みの画素。
#[derive(Clone, Debug)]
pub struct Rendered {
    /// 範囲。
    pub window: Rect,
    /// 範囲の画素。
    pub pixels: PremulImage,
}

fn clip_window(left: f64, top: f64, right: f64, bottom: f64, size: (usize, usize)) -> Option<Rect> {
    if !(left.is_finite() && top.is_finite() && right.is_finite() && bottom.is_finite()) {
        return Some(Rect {
            x: 0,
            y: 0,
            width: size.0,
            height: size.1,
        });
    }
    let x0 = (left.floor() as i64 - 2).clamp(0, size.0 as i64);
    let y0 = (top.floor() as i64 - 2).clamp(0, size.1 as i64);
    let x1 = (right.ceil() as i64 + 2).clamp(0, size.0 as i64);
    let y1 = (bottom.ceil() as i64 + 2).clamp(0, size.1 as i64);
    (x1 > x0 && y1 > y0).then_some(Rect {
        x: x0 as usize,
        y: y0 as usize,
        width: (x1 - x0) as usize,
        height: (y1 - y0) as usize,
    })
}

fn bounds_of(points: &[Pt]) -> (f64, f64, f64, f64) {
    let mut b = (
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    );
    for p in points {
        b = (b.0.min(p.0), b.1.min(p.1), b.2.max(p.0), b.3.max(p.1));
    }
    b
}

fn empty() -> Result<Rendered, Error> {
    Ok(Rendered {
        window: Rect {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
        },
        pixels: PremulImage::transparent(0, 0)?,
    })
}

/// 通常の変形（`_project_transform_source`・`_mesh_preview_image`）。
pub fn render_plain(
    source: &PremulImage,
    shape: &Shape,
    size: (usize, usize),
) -> Result<Rendered, Error> {
    if shape.mesh {
        return render_mesh_plain(source, shape, size);
    }
    if shape.points.len() != 4 || source.width() == 0 || source.height() == 0 {
        return empty();
    }
    let b = bounds_of(shape.points);
    let Some(window) = clip_window(b.0, b.1, b.2, b.3, size) else {
        return empty();
    };
    let matrix = quad_transform(source.width() as f64, source.height() as f64, shape.points);
    let mut pixels = PremulImage::transparent(window.width, window.height)?;
    let mut device = Device::window(
        &mut pixels,
        window.x as i64,
        window.y as i64,
        size.0,
        size.1,
    );
    draw_image_at(&mut device, &matrix, 0.0, 0.0, source, 1.0);
    Ok(Rendered { window, pixels })
}

/// `_mesh_preview_image`。三角形ごとに重心座標で元の画素を最近傍で拾う。
fn render_mesh_plain(
    source: &PremulImage,
    shape: &Shape,
    size: (usize, usize),
) -> Result<Rendered, Error> {
    let (sw, sh) = (source.width(), source.height());
    let (cw, ch) = size;
    if sw == 0 || sh == 0 || cw == 0 || ch == 0 || shape.points.len() != shape.cols * shape.rows {
        return empty();
    }
    let (curved, dense_cols, dense_rows) =
        curved_mesh_points(shape.points, shape.reference, shape.cols, shape.rows, 8);
    let b = bounds_of(&curved);
    let Some(window) = clip_window(b.0, b.1, b.2, b.3, size) else {
        return empty();
    };
    // Qt は RGBA8888 へ変えて（ストレートにして）拾い、乗算済みへ戻す。
    let straight: Vec<[u8; 4]> = source
        .pixels()
        .chunks_exact(4)
        .map(|p| unpremultiply([p[0], p[1], p[2], p[3]]))
        .collect();
    let mut output = vec![[0u8; 4]; window.width * window.height];
    let mut raster = |t: [Pt; 3], s: [Pt; 3]| {
        let tx = [t[0].0, t[1].0, t[2].0];
        let ty = [t[0].1, t[1].1, t[2].1];
        let min_x = 0.max(tx.iter().copied().fold(f64::INFINITY, f64::min).floor() as i64);
        let max_x =
            (cw as i64 - 1).min(tx.iter().copied().fold(f64::NEG_INFINITY, f64::max).ceil() as i64);
        let min_y = 0.max(ty.iter().copied().fold(f64::INFINITY, f64::min).floor() as i64);
        let max_y =
            (ch as i64 - 1).min(ty.iter().copied().fold(f64::NEG_INFINITY, f64::max).ceil() as i64);
        if max_x < min_x || max_y < min_y {
            return;
        }
        let den = (ty[1] - ty[2]) * (tx[0] - tx[2]) + (tx[2] - tx[1]) * (ty[0] - ty[2]);
        if den.abs() < 1e-8 {
            return;
        }
        for y in min_y.max(window.y as i64)..=max_y.min((window.y + window.height) as i64 - 1) {
            let yy = y as f64;
            for x in min_x.max(window.x as i64)..=max_x.min((window.x + window.width) as i64 - 1) {
                let xx = x as f64;
                let w0 = ((ty[1] - ty[2]) * (xx - tx[2]) + (tx[2] - tx[1]) * (yy - ty[2])) / den;
                let w1 = ((ty[2] - ty[0]) * (xx - tx[2]) + (tx[0] - tx[2]) * (yy - ty[2])) / den;
                let w2 = 1.0 - w0 - w1;
                if !(w0 >= -1e-6 && w1 >= -1e-6 && w2 >= -1e-6) {
                    continue;
                }
                let sx = w0 * s[0].0 + w1 * s[1].0 + w2 * s[2].0;
                let sy = w0 * s[0].1 + w1 * s[1].1 + w2 * s[2].1;
                let px = (sx.round_ties_even() as i32).clamp(0, sw as i32 - 1) as usize;
                let py = (sy.round_ties_even() as i32).clamp(0, sh as i32 - 1) as usize;
                let at = (y as usize - window.y) * window.width + (x as usize - window.x);
                output[at] = straight[py * sw + px];
            }
        }
    };
    let span = |count: usize| (count.max(2) - 1).max(1) as f64;
    for dy in 0..dense_rows - 1 {
        let sy0 = (sh - 1) as f64 * dy as f64 / span(dense_rows);
        let sy1 = (sh - 1) as f64 * (dy + 1) as f64 / span(dense_rows);
        for dx in 0..dense_cols - 1 {
            let sx0 = (sw - 1) as f64 * dx as f64 / span(dense_cols);
            let sx1 = (sw - 1) as f64 * (dx + 1) as f64 / span(dense_cols);
            let i = dy * dense_cols + dx;
            let (p00, p10) = (curved[i], curved[i + 1]);
            let (p01, p11) = (curved[i + dense_cols], curved[i + dense_cols + 1]);
            raster([p00, p10, p11], [(sx0, sy0), (sx1, sy0), (sx1, sy1)]);
            raster([p00, p11, p01], [(sx0, sy0), (sx1, sy1), (sx0, sy1)]);
        }
    }
    let mut pixels = Vec::with_capacity(output.len() * 4);
    for pixel in output {
        pixels.extend_from_slice(&premultiply(pixel));
    }
    Ok(Rendered {
        window,
        pixels: PremulImage::from_premultiplied(window.width, window.height, pixels)?,
    })
}

/// クオリティ変形の元（1 画素 1 番号）。`_prepare_tp_transform_masks` の結果。
#[derive(Clone, Debug)]
pub struct Labels {
    /// 番号（0 は「何もない」）。
    pub labels: Vec<u16>,
    /// 幅。
    pub width: usize,
    /// 高さ。
    pub height: usize,
    /// 番号ごとの RGBA（行 0 は透明）。
    pub colors: Vec<[u8; 4]>,
    /// 線の色と、その番号（指定の順）。
    pub lines: Vec<(Rgb, u16)>,
    /// 線を中心線から描き直すとき（#113）：線の色ごとの中心線（`lines` と同じ順）と、
    /// 描き直す線の画素を下の塗りで埋めた番号の画像（変形はこちらで描き、線は上に描く）と、
    /// 縮めるときに途切れないよう前向きに写す線の番号の画像（瞳のような太い点は除く）。
    pub redraw: Option<(Strokes, Vec<u16>, Vec<u16>)>,
}

/// 元の画像（乗算済み）から番号の画像を作る（`_prepare_tp_transform_masks`）。
///
/// 色が [`MAX_TRANSFORM_COLORS`] を超えるとき、Python は減色してから変形するが、
/// その減色（Pillow の quantize）はまだ移していないので None を返す。
///
/// `redraw` なら、線を中心線と線の幅に分けて、変形した先で描き直す（#113）。線の色を
/// 選んでいない（画像に無い）ときは、線整えと同じく暗い色・原色を線とみなす。
pub fn prepare_labels(source: &PremulImage, line_colors: &[Rgb], redraw: bool) -> Option<Labels> {
    let (width, height) = (source.width(), source.height());
    if width == 0 || height == 0 {
        return None;
    }
    // 透明は不透明の白にする（v0.7 の規則）。
    let prepared: Vec<[u8; 4]> = source
        .pixels()
        .chunks_exact(4)
        .map(|p| {
            let s = unpremultiply([p[0], p[1], p[2], p[3]]);
            if s[3] == 0 {
                [255, 255, 255, 255]
            } else {
                s
            }
        })
        .collect();
    let pack = |c: [u8; 4]| (u32::from(c[0]) << 16) | (u32::from(c[1]) << 8) | u32::from(c[2]);
    // 色の集合は FxHashSet で集め、値の昇順に並べ直す（下の輝度の安定ソートは同じ輝度を
    // この順に残す）。
    let palette: FxHashSet<u32> = prepared
        .iter()
        .filter(|p| p[3] > 0)
        .map(|&p| pack(p))
        .collect();
    if palette.len() > MAX_TRANSFORM_COLORS {
        return None;
    }
    let mut palette: Vec<u32> = palette.into_iter().collect();
    palette.sort_unstable();
    let mut palette: Vec<Rgb> = palette
        .into_iter()
        .map(|v| [(v >> 16) as u8, (v >> 8) as u8, v as u8])
        .collect();
    let mut lines = Vec::new();
    for &line in line_colors {
        let present = prepared.iter().any(|p| p[3] > 0 && p[..3] == line);
        if present {
            lines.push(line);
            palette.retain(|c| *c != line);
        }
    }
    if redraw && lines.is_empty() {
        // 透明を置き換えた白は線ではない（白は線の色にならない）。
        lines = palette
            .iter()
            .copied()
            .filter(|&c| is_line_colour(c))
            .collect();
        palette.retain(|c| !lines.contains(c));
    }
    let luminance = |c: &Rgb| 0.299 * c[0] as f64 + 0.587 * c[1] as f64 + 0.114 * c[2] as f64;
    palette.sort_by(|a, b| luminance(a).total_cmp(&luminance(b)));
    let mut ordered: Vec<Rgb> = Vec::new();
    for color in lines.iter().chain(palette.iter()) {
        if !ordered.contains(color) {
            ordered.push(*color);
        }
    }
    let mut ids = FxHashMap::default();
    let mut colors = vec![[0u8; 4]];
    for (index, c) in ordered.iter().enumerate() {
        ids.insert(*c, index as u16 + 1);
        colors.push([c[0], c[1], c[2], 255]);
    }
    let labels: Vec<u16> = prepared
        .iter()
        .map(|p| {
            if p[3] == 0 {
                0
            } else {
                ids[&[p[0], p[1], p[2]]]
            }
        })
        .collect();
    let lines: Vec<(Rgb, u16)> = lines.iter().map(|c| (*c, ids[c])).collect();
    let redraw = redraw.then(|| redraw_lines(&labels, width, height, &lines));
    Some(Labels {
        labels,
        width,
        height,
        colors,
        lines,
        redraw,
    })
}

/// 線の中心線を取り（色の違う線もまとめて。色は点ごとに付ける）、描き直す線の画素を、
/// いちばん近い線でない画素の番号で埋める（線の下まで塗りを広げる。変形した塗りに線を
/// 消した隙間が出ない）。
fn redraw_lines(
    labels: &[u16],
    width: usize,
    height: usize,
    lines: &[(Rgb, u16)],
) -> (Strokes, Vec<u16>, Vec<u16>) {
    let slot: Vec<Option<usize>> = labels
        .iter()
        .map(|&l| lines.iter().position(|&(_, id)| id == l))
        .collect();
    let mask = Mask::from_values(width, height, slot.iter().map(Option::is_some).collect());
    let colour: Vec<u16> = slot.iter().map(|s| s.unwrap_or(0) as u16).collect();
    let strokes = strokes_by_colour(&mask, &colour);
    let replaced = strokes.replaced.values().to_vec();
    // 線でない画素から幅優先で広げる。
    let mut fill = labels.to_vec();
    let mut queue: std::collections::VecDeque<usize> =
        (0..labels.len()).filter(|&i| !replaced[i]).collect();
    let mut done: Vec<bool> = replaced.iter().map(|&r| !r).collect();
    while let Some(i) = queue.pop_front() {
        let (x, y) = (i % width, i / width);
        let mut visit = |j: usize| {
            if !done[j] {
                done[j] = true;
                fill[j] = fill[i];
                queue.push_back(j);
            }
        };
        if x > 0 {
            visit(i - 1);
        }
        if x + 1 < width {
            visit(i + 1);
        }
        if y > 0 {
            visit(i - width);
        }
        if y + 1 < height {
            visit(i + width);
        }
    }
    // 全部が線なら、透明（白）で埋める。
    for (slot, d) in fill.iter_mut().zip(&done) {
        if !d {
            *slot = 0;
        }
    }
    let protect = without_thick_lines(&fill, width, height, lines);
    (strokes, fill, protect)
}

/// 描き直さずに残った線のうち、太い点（3×3 がすべて線の画素を含むつながり）を
/// 塗りの番号 0 にした画像。縮めるときに前向きに写すと、太い点は縮まずに残るため
/// （瞳が白目を潰す）。細い線は途切れないよう前向きに写す。
fn without_thick_lines(
    fill: &[u16],
    width: usize,
    height: usize,
    lines: &[(Rgb, u16)],
) -> Vec<u16> {
    let is_line = |i: usize| lines.iter().any(|&(_, id)| id == fill[i]);
    let mut out = fill.to_vec();
    let mut seen = vec![false; fill.len()];
    for start in 0..fill.len() {
        if seen[start] || !is_line(start) {
            continue;
        }
        let mut group = vec![start];
        seen[start] = true;
        let mut k = 0;
        while k < group.len() {
            let (x, y) = (group[k] % width, group[k] / width);
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                    if nx < 0 || ny < 0 || nx >= width as i32 || ny >= height as i32 {
                        continue;
                    }
                    let j = ny as usize * width + nx as usize;
                    if !seen[j] && is_line(j) {
                        seen[j] = true;
                        group.push(j);
                    }
                }
            }
            k += 1;
        }
        let thick = group.iter().any(|&i| {
            let (x, y) = (i % width, i / width);
            x > 0
                && y > 0
                && x + 1 < width
                && y + 1 < height
                && (0..9).all(|k| is_line((y + k / 3 - 1) * width + x + k % 3 - 1))
        });
        if thick {
            for &i in &group {
                out[i] = 0;
            }
        }
    }
    out
}

/// クオリティ変形で描く範囲（`_tp_transform_bbox`）。外周の外接矩形を 3 画素広げて画像に収める。
pub fn quality_bbox(shape: &Shape, size: (usize, usize)) -> Option<Rect> {
    let outline = outer_polygon(
        shape.mesh,
        shape.points,
        shape.reference,
        shape.cols,
        shape.rows,
    );
    if outline.is_empty() {
        return None;
    }
    let b = bounds_of(&outline);
    let (left, top) = ((b.0 - 3.0).max(0.0), (b.1 - 3.0).max(0.0));
    let (right, bottom) = (
        (b.2 + 3.0).min(size.0 as f64),
        (b.3 + 3.0).min(size.1 as f64),
    );
    if right <= left || bottom <= top {
        return None;
    }
    let x0 = 0.max(left.floor() as i64);
    let y0 = 0.max(top.floor() as i64);
    let x1 = (size.0 as i64).min(right.ceil() as i64);
    let y1 = (size.1 as i64).min(bottom.ceil() as i64);
    (x1 > x0 && y1 > y0).then_some(Rect {
        x: x0 as usize,
        y: y0 as usize,
        width: (x1 - x0) as usize,
        height: (y1 - y0) as usize,
    })
}

/// クオリティ変形（`_tp_mask_preview_image`）。`threshold` は線の太さのしきい値（1〜254）。
/// 変形の形が写像にならなければ None（Python は通常の変形で描く）。
pub fn render_quality(
    labels: &Labels,
    shape: &Shape,
    size: (usize, usize),
    threshold: u8,
) -> Result<Option<Rendered>, Error> {
    let Some(bbox) = quality_bbox(shape, size) else {
        return Ok(Some(empty()?));
    };
    let (left, top) = (bbox.x as f64, bbox.y as f64);
    let (width, height) = (bbox.width, bbox.height);
    let image = LabelImage {
        labels: labels.redraw.as_ref().map_or(&labels.labels, |r| &r.1),
        width: labels.width,
        height: labels.height,
    };
    let line_labels: Vec<u16> = labels.lines.iter().map(|&(_, l)| l).collect();
    let (sw, sh) = (labels.width as f64, labels.height as f64);
    let dense;
    let (mut result, mut coverage, forward) = if shape.mesh {
        if shape.points.len() != shape.cols * shape.rows {
            return Ok(None);
        }
        let (curved, cols, rows) =
            curved_mesh_points(shape.points, shape.reference, shape.cols, shape.rows, 8);
        dense = curved
            .iter()
            .map(|p| (p.0 - left, p.1 - top))
            .collect::<Vec<_>>();
        let mesh = Mesh {
            points: &dense,
            cols,
            rows,
        };
        let (r, c) = render_mesh(
            &image,
            &mesh,
            width,
            height,
            SUBSAMPLES,
            BAND_ROWS,
            &line_labels,
        );
        (r, c, ForwardMap::Mesh(mesh))
    } else {
        if shape.points.len() != 4 {
            return Ok(None);
        }
        let target: [Pt; 4] =
            std::array::from_fn(|i| (shape.points[i].0 - left, shape.points[i].1 - top));
        let source = [(0.0, 0.0), (sw, 0.0), (sw, sh), (0.0, sh)];
        let Some(h) = homography(&target, &source) else {
            return Ok(None);
        };
        let matrix = [h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7], 1.0];
        let (r, c) = render_quad(
            &image,
            &Homography(matrix),
            width,
            height,
            SUBSAMPLES,
            &line_labels,
        );
        let Some(inverse) = invert3(&matrix) else {
            return Ok(None);
        };
        (r, c, ForwardMap::Quad(Homography(inverse)))
    };
    // 縮小のときは線を前向きに写して途切れないようにする（`_protect_lines`）。
    if !line_labels.is_empty() && area_scale(&forward, labels.width, labels.height) < 0.999 {
        let protect = LabelImage {
            labels: labels.redraw.as_ref().map_or(image.labels, |r| &r.2),
            ..image
        };
        let hits = splat_labels(&protect, &forward, width, height, &line_labels)?;
        for (slot, indices) in hits.iter().enumerate() {
            for &index in indices {
                result[index] = line_labels[slot];
                coverage[slot][index] = 255;
            }
        }
    }
    // 線は中心線を写して、元の太さの帯として描く（#113）。
    let drawn: Vec<Mask> = match &labels.redraw {
        Some((strokes, _, _)) => {
            let (sw, sh) = (labels.width, labels.height);
            let (mask, owner) =
                strokes.draw_by_colour(|x, y| forward_point(&forward, sw, sh, x, y), width, height);
            (0..labels.lines.len())
                .map(|slot| {
                    let values = mask
                        .values()
                        .iter()
                        .zip(&owner)
                        .map(|(&on, &o)| on && usize::from(o) == slot)
                        .collect();
                    Mask::from_values(width, height, values)
                })
                .collect()
        }
        None => Vec::new(),
    };
    if !drawn.is_empty() {
        let mut on_line = vec![false; width * height];
        for mask in &drawn {
            for (slot, &on) in on_line.iter_mut().zip(mask.values()) {
                *slot |= on;
            }
        }
        clear_specks(&mut result, &on_line, &line_labels, width, height);
    }
    let palette: Vec<u8> = labels.colors.iter().flatten().copied().collect();
    let mut rgba = labels_to_rgba(
        &LabelImage {
            labels: &result,
            width,
            height,
        },
        &palette,
        true,
    )?;
    for (slot, &(color, _)) in labels.lines.iter().enumerate() {
        for (index, &value) in coverage[slot].iter().enumerate() {
            if value >= threshold {
                rgba[index * 4..index * 4 + 4]
                    .copy_from_slice(&[color[0], color[1], color[2], 255]);
            }
        }
    }
    for (mask, &(color, _)) in drawn.iter().zip(&labels.lines) {
        for (index, &on) in mask.values().iter().enumerate() {
            if on {
                rgba[index * 4..index * 4 + 4]
                    .copy_from_slice(&[color[0], color[1], color[2], 255]);
            }
        }
    }
    let pixels = rgba
        .chunks_exact(4)
        .flat_map(|p| premultiply([p[0], p[1], p[2], p[3]]))
        .collect();
    Ok(Some(Rendered {
        window: bbox,
        pixels: PremulImage::from_premultiplied(width, height, pixels)?,
    }))
}

/// 描き直した線に接する、線でない色の小さな粒（上下左右のつながりで 12 画素まで）を、
/// まわりのいちばん多い色にする。線の下まで広げた塗りが、描き直した線の外側に
/// はみ出して残ったもの（拡大や、線の交わる所では 4 画素を超えることがある）。
/// 線で囲まれた小さな塗り（ハイライトなど）は、まわりに線でない画素が無いので変えない。
fn clear_specks(
    result: &mut [u16],
    on_line: &[bool],
    line_labels: &[u16],
    width: usize,
    height: usize,
) {
    const LIMIT: usize = 12;
    let neighbours = |i: usize| {
        let (x, y) = (i % width, i / width);
        [
            (x > 0).then(|| i - 1),
            (x + 1 < width).then(|| i + 1),
            (y > 0).then(|| i - width),
            (y + 1 < height).then(|| i + width),
        ]
        .into_iter()
        .flatten()
    };
    let free = |i: usize, result: &[u16]| !on_line[i] && !line_labels.contains(&result[i]);
    let mut seen = vec![false; result.len()];
    for start in 0..result.len() {
        // 線に接する画素から始める（粒は線に接する画素を含む）。
        if seen[start] || !free(start, result) || !neighbours(start).any(|j| on_line[j]) {
            continue;
        }
        // 同じ色のつながりを集める。LIMIT を超えても最後までたどる。途中でやめると、
        // 残りが別の小さな粒に見えて、大きな塗りの一部を塗り替えてしまう。
        let label = result[start];
        let mut group = vec![start];
        seen[start] = true;
        let mut k = 0;
        while k < group.len() {
            for j in neighbours(group[k]) {
                if !seen[j] && free(j, result) && result[j] == label {
                    seen[j] = true;
                    group.push(j);
                }
            }
            k += 1;
        }
        if group.len() > LIMIT || !group.iter().any(|&i| neighbours(i).any(|j| on_line[j])) {
            continue;
        }
        let mut counts: Vec<(u16, usize)> = Vec::new();
        for &i in &group {
            for j in neighbours(i) {
                if free(j, result) && result[j] != label {
                    match counts.iter_mut().find(|(l, _)| *l == result[j]) {
                        Some((_, n)) => *n += 1,
                        None => counts.push((result[j], 1)),
                    }
                }
            }
        }
        if let Some(&(other, _)) = counts
            .iter()
            .max_by_key(|(l, n)| (*n, std::cmp::Reverse(*l)))
        {
            for &i in &group {
                result[i] = other;
            }
        }
    }
}

/// 元の画素の中心 (`x`, `y`) を、描く範囲の画素の中心の座標へ写す。画素 n は [n, n+1)。
/// メッシュは、逆写像で塗るときと同じ三角形（左上・右上・右下と左上・右下・左下）で写す。
fn forward_point(
    forward: &ForwardMap,
    width: usize,
    height: usize,
    x: f64,
    y: f64,
) -> Option<(f64, f64)> {
    let (ox, oy) = match forward {
        ForwardMap::Quad(matrix) => matrix.map(x + 0.5, y + 0.5)?,
        ForwardMap::Mesh(mesh) => {
            // 格子は元画像の画素の中心に載っている。
            let axis = |c: f64, size: usize, points: usize| {
                let last = (size as f64 - 1.0).max(1e-9);
                let span = (points - 1) as f64;
                let grid = (c / last * span).clamp(0.0, span);
                let base = (grid.floor() as usize).min(points - 2);
                (base, grid - base as f64)
            };
            let (col, fx) = axis(x, width, mesh.cols);
            let (row, fy) = axis(y, height, mesh.rows);
            let i = row * mesh.cols + col;
            let (tl, tr) = (mesh.points[i], mesh.points[i + 1]);
            let (bl, br) = (mesh.points[i + mesh.cols], mesh.points[i + mesh.cols + 1]);
            let mix = |w: [f64; 3], p: [(f64, f64); 3]| {
                (
                    w[0] * p[0].0 + w[1] * p[1].0 + w[2] * p[2].0,
                    w[0] * p[0].1 + w[1] * p[1].1 + w[2] * p[2].1,
                )
            };
            if fx >= fy {
                mix([1.0 - fx, fx - fy, fy], [tl, tr, br])
            } else {
                mix([1.0 - fy, fx, fy - fx], [tl, br, bl])
            }
        }
    };
    Some((ox - 0.5, oy - 0.5))
}

/// 中央での出力と元の長さの比（`_area_scale`）。
fn area_scale(forward: &ForwardMap, width: usize, height: usize) -> f64 {
    let (w, h) = (width as f64, height as f64);
    let (cx, cy) = (w / 2.0, h / 2.0);
    let span = (w.min(h) / 8.0).max(1.0);
    let map = |x: f64, y: f64| -> (f64, f64) {
        match forward {
            ForwardMap::Quad(Homography(m)) => {
                let d = m[6] * x + m[7] * y + m[8];
                if d.abs() > 1e-12 {
                    (
                        (m[0] * x + m[1] * y + m[2]) / d,
                        (m[3] * x + m[4] * y + m[5]) / d,
                    )
                } else {
                    (f64::NAN, f64::NAN)
                }
            }
            ForwardMap::Mesh(mesh) => {
                let axis = |c: f64, size: f64, points: usize| {
                    let last = (size - 1.0).max(1e-9);
                    let span = (points.max(2) - 1) as f64;
                    let grid = (c / last * span).clamp(0.0, span);
                    let base = (grid as usize).min(points - 2);
                    (base, grid - base as f64)
                };
                let (col, fx) = axis(x, w, mesh.cols);
                let (row, fy) = axis(y, h, mesh.rows);
                let i = row * mesh.cols + col;
                let (a, b) = (mesh.points[i], mesh.points[i + 1]);
                let (c, d) = (mesh.points[i + mesh.cols], mesh.points[i + mesh.cols + 1]);
                let lerp = |a: f64, b: f64, c: f64, d: f64| {
                    let top = a * (1.0 - fx) + b * fx;
                    let bottom = c * (1.0 - fx) + d * fx;
                    top * (1.0 - fy) + bottom * fy
                };
                (lerp(a.0, b.0, c.0, d.0), lerp(a.1, b.1, c.1, d.1))
            }
        }
    };
    let p0 = map(cx, cy);
    let p1 = map(cx + span, cy);
    let p2 = map(cx, cy + span);
    if ![p0.0, p1.0, p2.0].iter().all(|v| v.is_finite()) {
        return 1.0;
    }
    let ex = (p1.0 - p0.0, p1.1 - p0.1);
    let ey = (p2.0 - p0.0, p2.1 - p0.1);
    (ex.0 * ey.1 - ex.1 * ey.0).abs().sqrt() / span
}

#[cfg(test)]
mod tests {
    use super::{clear_specks, without_thick_lines};

    /// 文字の絵から（`#` は描き直した線、数字は塗りの番号）。
    fn parse(rows: &[&str]) -> (Vec<u16>, Vec<bool>, usize, usize) {
        let (w, h) = (rows[0].len(), rows.len());
        let mut labels = Vec::new();
        let mut line = Vec::new();
        for row in rows {
            for ch in row.chars() {
                line.push(ch == '#');
                labels.push(ch.to_digit(10).map_or(0, |d| d as u16));
            }
        }
        (labels, line, w, h)
    }

    #[test]
    fn a_speck_left_by_a_redrawn_line_is_cleared_but_an_enclosed_fill_is_kept() {
        // 線の下にはみ出して残った 2 の粒（6 画素）は、まわりの 1 にする。
        // 線で囲まれた 3（ハイライト）は、まわりに線でない画素が無いので残す。
        let (mut labels, line, w, h) = parse(&[
            "1111111111111",
            "1111111111111",
            "#############",
            "1222111111111",
            "1222111####11",
            "1111111#33#11",
            "1111111#33#11",
            "1111111####11",
            "1111111111111",
        ]);
        clear_specks(&mut labels, &line, &[], w, h);
        let count = |l: u16| {
            labels
                .iter()
                .zip(&line)
                .filter(|&(&x, &on)| !on && x == l)
                .count()
        };
        assert_eq!(count(2), 0);
        assert_eq!(count(3), 4);
    }

    #[test]
    fn a_thick_dot_is_not_protected_when_shrunk_but_a_thin_line_is() {
        // 9 は線。瞳のような太い点（3×3 がすべて線）は前向きに写さない（0 にする）。
        // 細い線はそのまま（縮めても途切れないよう前向きに写す）。
        let (fill, _, w, h) = parse(&[
            "1111111111111",
            "1999991111111",
            "1999991111111",
            "1999991111111",
            "1111111111111",
            "9999999999999",
            "1111111111111",
        ]);
        let out = without_thick_lines(&fill, w, h, &[([0, 0, 0], 9)]);
        assert!((1..4).all(|y| (1..6).all(|x| out[y * w + x] == 0)));
        assert!((0..w).all(|x| out[5 * w + x] == 9));
        assert_eq!(out[0], 1);
    }

    #[test]
    fn a_large_fill_along_a_line_is_not_split_into_specks() {
        // 線に沿った細長い 1（20 画素）は粒ではない。13 画素目で数えるのをやめると、
        // 残りの 7 画素が別の粒に見えて 2 に塗り替わってしまう。
        let (mut labels, line, w, h) = parse(&[
            "####################",
            "11111111111111111111",
            "22222222222222222222",
            "22222222222222222222",
        ]);
        let before = labels.clone();
        clear_specks(&mut labels, &line, &[], w, h);
        assert_eq!(labels, before);
    }
}
