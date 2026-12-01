//! 線を「中心線と線の幅」に分けて、写した先で描き直す（#113 の変形）。
//!
//! 線を画素のまま変形すると、回転や小数のずれで 1px の線が途切れたり、太さがむらになったり
//! する。そこで、線整え（#111）と同じく線を中心線と線の幅に分け、中心線の点だけを写して、
//! 写した先で同じ太さの帯として描き直す。
//!
//! 1. 線のマスクを細線化して中心線をたどり、鋭い角で区切って移動平均でなめらかにする
//!    （#111 と同じ）。
//! 2. 中心線の点ごとに、その所の線の太さを測ってなめらかにする。太さは #111 と同じく、
//!    ゆるい所（45° まで）は縦に、急な所は横に数え、上下左右でつないだ段の重なり（傾きの
//!    ぶん）は引いておく。写した先でも同じ数え方で描いて角をつなぐので、回転しても
//!    1px の線は 1px のまま。
//! 3. 写した先で、中心線を帯として描く（帯の数え方は #111 の理想の帯と同じ）。最後に、
//!    角だけで接する所へ1画素足して上下左右でつなぐ（塗りが漏れない）。
//!
//! 塗りつぶした塊のように中心線で表せない線のかたまりは、[`Strokes::rest`] として画素の
//! まま残す（呼び出し側がこれまでどおり画素で変形する）。

use super::band::{fill_holes, prune, slim, smooth_points, split_at_corners, thin, trace, P};
use super::Mask;
use std::collections::HashMap;

/// 中心線の1本（なめらかにした点と、点ごとの線の太さ）。
#[derive(Clone, Debug)]
struct Stroke {
    points: Vec<(f32, f32)>,
    widths: Vec<f32>,
}

/// 線のマスクを中心線に分けたもの。
#[derive(Clone, Debug)]
pub struct Strokes {
    strokes: Vec<Stroke>,
    /// 中心線で描き直す画素（元の線のうち、描き直すかたまりの画素）。
    pub replaced: Mask,
    /// 中心線で表せなかった画素（塗りつぶした塊・小さな点など）。画素のまま変形する。
    pub rest: Mask,
}

impl Strokes {
    /// 描き直す中心線が無いか。
    pub fn is_empty(&self) -> bool {
        self.strokes.is_empty()
    }

    /// 中心線の点を `map`（元の画素の中心 → 写した先の画素の中心）で写し、
    /// `width`×`height` のマスクに帯として描く。写せない点がある線は描かない。
    pub fn draw(
        &self,
        map: impl Fn(f64, f64) -> Option<(f64, f64)>,
        width: usize,
        height: usize,
    ) -> Mask {
        let mut out = Mask::new(width, height);
        let mut centre_distance = vec![f32::INFINITY; width * height];
        for stroke in &self.strokes {
            let mapped: Option<Vec<(f32, f32)>> = stroke
                .points
                .iter()
                .map(|&(x, y)| {
                    map(f64::from(x), f64::from(y))
                        .filter(|p| p.0.is_finite() && p.1.is_finite())
                        .map(|(x, y)| (x as f32, y as f32))
                })
                .collect();
            if let Some(points) = mapped {
                draw_band(&points, &stroke.widths, &mut out, &mut centre_distance);
            }
        }
        join_corners(&mut out, &centre_distance);
        out
    }
}

/// 線のマスクを中心線に分ける。
pub fn strokes(mask: &Mask) -> Strokes {
    let (width, height) = (mask.width, mask.height);
    let full = fill_holes(mask, 2);
    // ベタ（線より太い塊）：縦横 7px の正方形が収まる所を広げ戻したもの。画素のまま変形し、
    // 中心線は残りの線の部分だけで取る（ベタにつながった線も描き直せる）。
    let blob = square(&square(&full, BLOB_RADIUS, false), BLOB_RADIUS, true);
    let base = full.zip(&blob, |line, blob| line && !blob);
    let near_blob = |(x, y): P| {
        (-1..=1).any(|dy| (-1..=1).any(|dx| blob.at((y + dy) as isize, (x + dx) as isize)))
    };
    let skeleton = slim(prune(thin(&base), 4));
    let paths = trace(&skeleton);
    let degree = |(x, y): P| {
        (-1..=1)
            .flat_map(|dy| (-1..=1).map(move |dx| (dx, dy)))
            .filter(|&(dx, dy)| {
                (dx, dy) != (0, 0) && skeleton.at((y + dy) as isize, (x + dx) as isize)
            })
            .count()
    };
    let mut candidates: Vec<(P, Stroke)> = Vec::new();
    for path in &paths {
        for piece in split_at_corners(&path.points, path.closed) {
            if piece.len() < 2 {
                continue;
            }
            let (first, last) = (piece[0], *piece.last().unwrap());
            let end = |p: P, at_path_end: bool| {
                if path.closed || !at_path_end || degree(p) > 1 {
                    None
                } else if near_blob(p) {
                    // ベタにつながる端は、ベタの中まで少し延ばして、変形したあとも離れない。
                    Some(1.5)
                } else {
                    Some(0.0)
                }
            };
            let end_first = end(first, first == path.points[0]);
            let end_last = end(last, last == *path.points.last().unwrap());
            let points = smooth_points(&piece);
            let widths = measure(&base, &points);
            let mut stroke = Stroke { points, widths };
            extend(&mut stroke, end_first, end_last);
            candidates.push((first, stroke));
        }
    }

    // かたまり（8 近傍）ごとに、中心線で描き直した形が元の形とほぼ同じかを確かめる。
    let (component, sizes) = components(&base);
    let mut own: Vec<Vec<Stroke>> = vec![Vec::new(); sizes.len()];
    for ((x, y), stroke) in candidates {
        if let Some(c) = component[y as usize * width + x as usize] {
            own[c].push(stroke);
        }
    }
    // かたまりを囲む範囲（中心線を延ばしたぶんの余白をつける）。
    const MARGIN: usize = 6;
    let mut boxes = vec![(usize::MAX, usize::MAX, 0usize, 0usize); sizes.len()];
    for (i, c) in component.iter().enumerate() {
        if let Some(c) = *c {
            let (x, y) = (i % width, i / width);
            let b = &mut boxes[c];
            *b = (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y));
        }
    }
    let mut accepted = vec![false; sizes.len()];
    for (c, strokes) in own.iter().enumerate() {
        if strokes.is_empty() {
            continue;
        }
        let (x0, y0) = (
            boxes[c].0.saturating_sub(MARGIN),
            boxes[c].1.saturating_sub(MARGIN),
        );
        let (x1, y1) = (
            (boxes[c].2 + MARGIN).min(width - 1),
            (boxes[c].3 + MARGIN).min(height - 1),
        );
        let (bw, bh) = (x1 - x0 + 1, y1 - y0 + 1);
        let drawn = Strokes {
            strokes: strokes.clone(),
            replaced: Mask::new(0, 0),
            rest: Mask::new(0, 0),
        }
        .draw(|x, y| Some((x - x0 as f64, y - y0 as f64)), bw, bh);
        let near = |bx: usize, by: usize| {
            let (x, y) = (bx as isize, by as isize);
            (-1..=1).any(|dy| (-1..=1).any(|dx| drawn.at(y + dy, x + dx)))
        };
        let (mut explained, mut over) = (0usize, 0usize);
        for by in 0..bh {
            for bx in 0..bw {
                let i = (y0 + by) * width + x0 + bx;
                if component[i] == Some(c) && near(bx, by) {
                    explained += 1;
                }
                if drawn.values[by * bw + bx] && !base.values[i] {
                    over += 1;
                }
            }
        }
        accepted[c] = explained * 10 >= sizes[c] * 9 && over * 4 <= sizes[c];
    }

    let mut strokes = Vec::new();
    for (c, list) in own.into_iter().enumerate() {
        if accepted[c] {
            strokes.extend(list);
        }
    }
    let replaced: Vec<bool> = (0..width * height)
        .map(|i| mask.values[i] && !blob.values[i] && component[i].is_some_and(|c| accepted[c]))
        .collect();
    let rest: Vec<bool> = (0..width * height)
        .map(|i| mask.values[i] && !replaced[i])
        .collect();
    Strokes {
        strokes,
        replaced: Mask::from_values(width, height, replaced),
        rest: Mask::from_values(width, height, rest),
    }
}

/// ベタとみなす太さの半分（この半径の正方形が収まる所がベタ）。
const BLOB_RADIUS: usize = 3;

/// 正方形（一辺 `2 * radius + 1`）で縮める（`grow` なら広げる）。縦横に分けて数える。
fn square(mask: &Mask, radius: usize, grow: bool) -> Mask {
    let (width, height) = (mask.width, mask.height);
    let pass = |values: &[bool], horizontal: bool| -> Vec<bool> {
        let (outer, inner) = if horizontal {
            (height, width)
        } else {
            (width, height)
        };
        let at = |o: usize, k: usize| {
            if horizontal {
                o * width + k
            } else {
                k * width + o
            }
        };
        let mut out = vec![false; values.len()];
        let mut prefix = vec![0usize; inner + 1];
        for o in 0..outer {
            // 窓の中の真の数を、累積和から数える。
            for k in 0..inner {
                prefix[k + 1] = prefix[k] + usize::from(values[at(o, k)]);
            }
            for k in 0..inner {
                let lo = k.saturating_sub(radius);
                let hi = (k + radius).min(inner - 1);
                let on = prefix[hi + 1] - prefix[lo];
                // 縮めるとき、画像の外は偽とみなす。
                out[at(o, k)] = if grow { on > 0 } else { on == 2 * radius + 1 };
            }
        }
        out
    };
    let once = pass(&mask.values, true);
    Mask::from_values(width, height, pass(&once, false))
}

/// 8 近傍のかたまりの番号と、かたまりごとの画素数。
fn components(mask: &Mask) -> (Vec<Option<usize>>, Vec<usize>) {
    let (width, height) = (mask.width, mask.height);
    let mut label = vec![None; width * height];
    let mut sizes = Vec::new();
    let mut stack = Vec::new();
    for start in 0..width * height {
        if !mask.values[start] || label[start].is_some() {
            continue;
        }
        let c = sizes.len();
        let mut size = 0;
        label[start] = Some(c);
        stack.push(start);
        while let Some(i) = stack.pop() {
            size += 1;
            let (x, y) = ((i % width) as isize, (i / width) as isize);
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let (nx, ny) = (x + dx, y + dy);
                    if mask.at(ny, nx) {
                        let j = ny as usize * width + nx as usize;
                        if label[j].is_none() {
                            label[j] = Some(c);
                            stack.push(j);
                        }
                    }
                }
            }
        }
        sizes.push(size);
    }
    (label, sizes)
}

/// 縦に数えるか（ゆるい所）。前後 3 点の向きで決める。
fn counts_vertically(points: &[(f32, f32)], i: usize) -> bool {
    let n = points.len();
    let (lo, hi) = (i.saturating_sub(3), (i + 3).min(n - 1));
    let (tx, ty) = (points[hi].0 - points[lo].0, points[hi].1 - points[lo].1);
    tx.abs() >= ty.abs()
}

/// 中心線の点ごとの線の太さ（ゆるい所は縦、急な所は横に数える）。分岐で他の線と重なる所など、
/// 測れない所は近くの値で埋め、前後でなめらかにする。
fn measure(base: &Mask, points: &[(f32, f32)]) -> Vec<f32> {
    const LIMIT: i32 = 8;
    let n = points.len();
    let raw: Vec<Option<f32>> = (0..n)
        .map(|i| {
            let vertical = counts_vertically(points, i);
            let (x, y) = (points[i].0.round() as i32, points[i].1.round() as i32);
            let on = |t: i32| {
                if vertical {
                    base.at(t as isize, x as isize)
                } else {
                    base.at(y as isize, t as isize)
                }
            };
            let c = if vertical { y } else { x };
            let start = [c, c - 1, c + 1].into_iter().find(|&t| on(t))?;
            let (mut lo, mut hi) = (start, start);
            while on(lo - 1) && start - lo < LIMIT {
                lo -= 1;
            }
            while on(hi + 1) && hi - start < LIMIT {
                hi += 1;
            }
            let count = hi - lo + 1;
            // 上下左右でつないだ線は、斜めの所で段の重なりのぶん数が増える（1px の線を
            // 30° で引くと縦に 1.6px ほど）。その傾きのぶんを引いた「線そのものの太さ」を
            // 持ち、描くときに写した先の傾きで角をつなぎ直す。
            let (lo_i, hi_i) = (i.saturating_sub(3), (i + 3).min(n - 1));
            let (tx, ty) = (
                (points[hi_i].0 - points[lo_i].0).abs(),
                (points[hi_i].1 - points[lo_i].1).abs(),
            );
            let slope = tx.min(ty) / tx.max(ty).max(1e-6);
            (count <= LIMIT).then_some((count as f32 - slope).max(1.0))
        })
        .collect();
    // 測れない所は、いちばん近い測れた値。
    let filled: Vec<f32> = (0..n)
        .map(|i| {
            (0..n)
                .flat_map(|d| [i.checked_sub(d), Some(i + d)])
                .flatten()
                .filter(|&j| j < n)
                .find_map(|j| raw[j])
                .unwrap_or(1.0)
        })
        .collect();
    // 前後 3 点の中央値（分岐の墨溜まりのとびぬけた値を除く）を、前後 2 点で平均する。
    let median: Vec<f32> = (0..n)
        .map(|i| {
            let (lo, hi) = (i.saturating_sub(3), (i + 3).min(n - 1));
            let mut window = filled[lo..=hi].to_vec();
            window.sort_by(f32::total_cmp);
            window[window.len() / 2]
        })
        .collect();
    (0..n)
        .map(|i| {
            let (lo, hi) = (i.saturating_sub(2), (i + 2).min(n - 1));
            median[lo..=hi].iter().sum::<f32>() / (hi - lo + 1) as f32
        })
        .collect()
}

/// 線の端（入り抜き）の先へ、中心線を延ばす。細線化した中心線は、太い線では先より
/// 短いので、そのぶん（太さの半分ほど）延ばして線の長さを保つ。`Some(more)` の端は、
/// さらに `more` だけ延ばす（ベタにつながる端）。
fn extend(stroke: &mut Stroke, first: Option<f32>, last: Option<f32>) {
    let n = stroke.points.len();
    let back = 3.min(n - 1);
    let ahead = |from: (f32, f32), to: (f32, f32), width: f32, more: f32| {
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let len = dx.hypot(dy);
        let reach = (width - 1.0) / 2.0 + more;
        (len > 1e-6 && reach >= 0.5).then(|| (to.0 + dx / len * reach, to.1 + dy / len * reach))
    };
    if let Some(more) = last {
        let width = stroke.widths[n - 1];
        if let Some(p) = ahead(
            stroke.points[n - 1 - back],
            stroke.points[n - 1],
            width,
            more,
        ) {
            stroke.points.push(p);
            stroke.widths.push(width);
        }
    }
    if let Some(more) = first {
        let width = stroke.widths[0];
        if let Some(p) = ahead(stroke.points[back], stroke.points[0], width, more) {
            stroke.points.insert(0, p);
            stroke.widths.insert(0, width);
        }
    }
}

/// 写した中心線を帯として描く。ゆるい所は列ごと、急な所は行ごとに、中心から
/// (中心 − 太さ/2, 中心 + 太さ/2] に中心がある画素を塗る（1 つも無ければ中心の画素）。
fn draw_band(points: &[(f32, f32)], widths: &[f32], out: &mut Mask, centre_distance: &mut [f32]) {
    let n = points.len();
    if n == 0 {
        return;
    }
    let (width, height) = (out.width as i32, out.height as i32);
    let mut paint = |(x, y): P, d: f32, out: &mut Mask| {
        if x >= 0 && y >= 0 && x < width && y < height {
            let i = y as usize * width as usize + x as usize;
            out.values[i] = true;
            if d < centre_distance[i] {
                centre_distance[i] = d;
            }
        }
    };
    if n == 1 {
        paint(
            (points[0].0.round() as i32, points[0].1.round() as i32),
            0.0,
            out,
        );
        return;
    }
    // 中心線の上の画素は必ず塗る（縦と横の数え方が切り替わる所で途切れない）。
    for pair in points.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let steps = ((b.0 - a.0).abs().max((b.1 - a.1).abs()) * 2.0)
            .ceil()
            .max(1.0) as i32;
        for k in 0..=steps {
            let t = k as f32 / steps as f32;
            let p = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
            paint((p.0.round() as i32, p.1.round() as i32), 0.0, out);
        }
    }
    // 同じ列（行）を、続く線分の境目で2回描かない。U 字に戻ってきた所は描く。
    let mut seen: HashMap<(bool, i32), f32> = HashMap::new();
    let mut vertical = counts_vertically(points, 0);
    for i in 0..n - 1 {
        let (a, b) = (points[i], points[i + 1]);
        let (lo, hi) = (i.saturating_sub(3), (i + 4).min(n - 1));
        let (tx, ty) = (points[hi].0 - points[lo].0, points[hi].1 - points[lo].1);
        if vertical && ty.abs() > tx.abs() * 1.15 {
            vertical = false;
        } else if !vertical && tx.abs() > ty.abs() * 1.15 {
            vertical = true;
        }
        let (u0, u1, v0, v1) = if vertical {
            (a.0, b.0, a.1, b.1)
        } else {
            (a.1, b.1, a.0, b.0)
        };
        let (start, end) = (u0.min(u1).ceil() as i32, u0.max(u1).floor() as i32);
        for u in start..=end {
            let t = if (u1 - u0).abs() < 1e-6 {
                0.5
            } else {
                (u as f32 - u0) / (u1 - u0)
            };
            let centre = v0 + (v1 - v0) * t;
            if seen
                .get(&(vertical, u))
                .is_some_and(|&c| (c - centre).abs() < 1.0)
            {
                continue;
            }
            seen.insert((vertical, u), centre);
            let w = widths[i] + (widths[i + 1] - widths[i]) * t;
            let half = w / 2.0;
            let mut lo = (centre - half).floor() as i32 + 1;
            let mut hi = (centre + half).floor() as i32;
            if lo > hi {
                lo = centre.round() as i32;
                hi = lo;
            }
            for v in lo..=hi {
                let p = if vertical { (u, v) } else { (v, u) };
                paint(p, (v as f32 - centre).abs(), out);
            }
        }
    }
}

/// 角だけで接する所へ1画素足し、上下左右でつなぐ。足すのは中心線に近い方。
fn join_corners(out: &mut Mask, centre_distance: &[f32]) {
    let (width, height) = (out.width as isize, out.height as isize);
    let distance = |x: isize, y: isize| {
        if x >= 0 && y >= 0 && x < width && y < height {
            centre_distance[y as usize * width as usize + x as usize]
        } else {
            f32::INFINITY
        }
    };
    let mut add = Vec::new();
    for y in 0..height {
        for x in 0..width {
            if !out.at(y, x) {
                continue;
            }
            for dx in [1, -1] {
                let (nx, ny) = (x + dx, y + 1);
                if out.at(ny, nx) && !out.at(y, nx) && !out.at(ny, x) {
                    if distance(x, ny) < distance(nx, y) {
                        add.push((x, ny));
                    } else {
                        add.push((nx, y));
                    }
                }
            }
        }
    }
    for (x, y) in add {
        out.set(y, x);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(width: usize, height: usize, a: (f32, f32), b: (f32, f32), half: f32) -> Mask {
        let mut m = Mask::new(width, height);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len2 = dx * dx + dy * dy;
        for y in 0..height {
            for x in 0..width {
                let (px, py) = (x as f32 - a.0, y as f32 - a.1);
                let t = ((px * dx + py * dy) / len2).clamp(0.0, 1.0);
                let (qx, qy) = (px - dx * t, py - dy * t);
                if qx.hypot(qy) <= half {
                    m.values[y * width + x] = true;
                }
            }
        }
        m
    }

    fn rows(m: &Mask) -> String {
        (0..m.height)
            .map(|y| {
                (0..m.width)
                    .map(|x| if m.values[y * m.width + x] { '#' } else { '.' })
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// 上下左右のつながりで、かたまりの数。
    fn components4(m: &Mask) -> usize {
        let (w, h) = (m.width, m.height);
        let mut seen = vec![false; w * h];
        let mut count = 0;
        for start in 0..w * h {
            if !m.values[start] || seen[start] {
                continue;
            }
            count += 1;
            let mut stack = vec![start];
            seen[start] = true;
            while let Some(i) = stack.pop() {
                let (x, y) = ((i % w) as isize, (i / w) as isize);
                for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    let (nx, ny) = (x + dx, y + dy);
                    if m.at(ny, nx) {
                        let j = ny as usize * w + nx as usize;
                        if !seen[j] {
                            seen[j] = true;
                            stack.push(j);
                        }
                    }
                }
            }
        }
        count
    }

    #[test]
    fn redrawing_in_place_keeps_a_line() {
        // 写さずに描き直すと、元の線とほぼ同じ。
        let m = line(40, 30, (4.0, 8.0), (36.0, 20.0), 0.6);
        let s = strokes(&m);
        assert!(!s.is_empty());
        assert_eq!(s.rest.count(), 0);
        let out = s.draw(|x, y| Some((x, y)), 40, 30);
        let differ = (0..40 * 30)
            .filter(|&i| out.values[i] != m.values[i])
            .count();
        assert!(differ * 5 <= m.count(), "{}\n\n{}", rows(&m), rows(&out));
        assert_eq!(components4(&out), 1, "{}", rows(&out));
    }

    #[test]
    fn a_rotated_thin_line_stays_thin_and_connected() {
        // 1px の横線を 30° 回して描き直すと、途切れず、列ごとの太さは 1〜2px。
        let mut m = Mask::new(60, 60);
        for x in 10..50 {
            m.values[30 * 60 + x] = true;
        }
        let s = strokes(&m);
        let (c, sn) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
        let rotate = |x: f64, y: f64| {
            let (dx, dy) = (x - 30.0, y - 30.0);
            Some((30.0 + dx * c - dy * sn, 30.0 + dx * sn + dy * c))
        };
        let out = s.draw(rotate, 60, 60);
        assert_eq!(components4(&out), 1, "{}", rows(&out));
        for x in 0..60 {
            let column = (0..60).filter(|&y| out.values[y * 60 + x]).count();
            assert!(column <= 2, "x {x}: {column}\n{}", rows(&out));
        }
        // 長さは保たれる（30° の線は横に 40·cos30° ≈ 35 列ほど）。
        let used = (0..60)
            .filter(|&x| (0..60).any(|y| out.values[y * 60 + x]))
            .count();
        assert!((33..=37).contains(&used), "{used}\n{}", rows(&out));
    }

    #[test]
    fn a_line_attached_to_a_filled_blob_is_still_redrawn() {
        // ベタ（塗りつぶした四角）から出る 1px の線：ベタは画素のまま、線は描き直す。
        let mut m = Mask::new(50, 30);
        for y in 5..20 {
            for x in 5..20 {
                m.values[y * 50 + x] = true;
            }
        }
        for x in 20..45 {
            m.values[12 * 50 + x] = true;
        }
        let s = strokes(&m);
        assert!(!s.is_empty());
        assert!(s.replaced.values()[12 * 50 + 30]);
        assert!(s.rest.values()[12 * 50 + 10]);
        // 描き直した線は、ベタに届く。
        let out = s.draw(|x, y| Some((x, y)), 50, 30);
        let both = out.zip(&s.rest, |a, b| a || b);
        assert_eq!(components4(&both), 1, "{}", rows(&both));
    }

    #[test]
    fn a_filled_blob_is_left_as_pixels() {
        // 塗りつぶした円は中心線で表せないので、画素のまま残す。
        let mut m = Mask::new(30, 30);
        for y in 0..30 {
            for x in 0..30 {
                let (dx, dy) = (x as f32 - 15.0, y as f32 - 15.0);
                if dx.hypot(dy) <= 8.0 {
                    m.values[y * 30 + x] = true;
                }
            }
        }
        let s = strokes(&m);
        assert!(s.is_empty());
        assert_eq!(s.rest.count(), m.count());
        assert_eq!(s.replaced.count(), 0);
    }
}
