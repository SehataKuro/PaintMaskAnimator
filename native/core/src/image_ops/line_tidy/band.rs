//! 線整えの「理想の帯」（#111）：アンチをかけたときに滑らかに見える線へ整える。
//!
//! アンチは線のふちの階段を見つけて段に沿ってぼかすので、階段が規則的なら滑らか、不規則なら
//! 凸凹に見える。そこで、線の中心線を求め、指定の線の幅で描いた「理想の帯」へ今の線を
//! 近づける。
//!
//! 1. 前処理：ヒゲ（[`spurs`]）と、離れた小さな点（2 画素まで）を消す。
//! 2. 中心線：細線化（Zhang–Suen）して、端・分岐で区切った道にたどる。鋭い角でも区切る。
//! 3. 区間ごとに中心線を移動平均でなめらかにし、線の幅で理想の帯を描く。帯の太さは、
//!    ゆるい所（45° まで）は縦に、急な所は横に数える（1.5px なら 1px と 2px が半々に出る）。
//! 4. 列（急な所は行）ごとに、今の線の上端・下端を理想の帯の上端・下端へ寄せる。
//!    寄せ方は整えの強さで決める：
//!    - 位置は、強さ 50 で理想どおり、それより弱いと大きくずれた所だけ動く。
//!    - 太さは、強さに応じて「その所の太さ（なめらかにしたもの）」と線の幅のあいだを取る。
//!      弱い・中くらいでは、ゆっくり変わる強弱が残る。強いと線の幅にそろう。
//! 5. 守ること：端（入り抜き）・分岐・鋭い角のまわりは変えない。消すと線が途切れる画素は
//!    残す。最後に、角だけで接する所へ1画素足して上下左右でつなぐ（足す側は中心線に近い方で、
//!    1本の線の中でそろう）。

use super::{spurs, Mask};
use std::collections::HashMap;

/// 線整えの設定（スライダー2本）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BandOptions {
    /// 線の幅（1.0〜3.0px）。
    pub width: f32,
    /// 整えの強さ（0〜100）。0 なら何もしない。
    pub strength: u8,
}

impl Default for BandOptions {
    fn default() -> Self {
        Self {
            width: 1.5,
            strength: 50,
        }
    }
}

impl BandOptions {
    fn width(&self) -> f32 {
        if self.width.is_finite() {
            self.width.clamp(1.0, 3.0)
        } else {
            1.5
        }
    }

    fn strength(&self) -> f32 {
        f32::from(self.strength.min(100)) / 100.0
    }
}

type P = (i32, i32);

struct Grid<'a> {
    mask: &'a Mask,
}

impl Grid<'_> {
    fn on(&self, (x, y): P) -> bool {
        self.mask.at(y as isize, x as isize)
    }
}

fn index(mask: &Mask, (x, y): P) -> Option<usize> {
    (x >= 0 && y >= 0 && (x as usize) < mask.width && (y as usize) < mask.height)
        .then(|| y as usize * mask.width + x as usize)
}

const RING: [P; 8] = [
    (0, -1),
    (1, -1),
    (1, 0),
    (1, 1),
    (0, 1),
    (-1, 1),
    (-1, 0),
    (-1, -1),
];

/// `(足す画素, 消す画素)`。
pub fn band_tidy(mask: &Mask, options: BandOptions) -> (Mask, Mask) {
    let (width, height) = (mask.width, mask.height);
    if options.strength == 0 || !mask.any() {
        return (Mask::new(width, height), Mask::new(width, height));
    }
    // 1. 前処理。
    let mut pre = spurs(mask);
    pre = pre.or(&specks(&mask.and_not(&pre), 2));
    // 線の中の小さな穴（2画素まで）は埋める。細線化で小さな輪ができるのを防ぐ。
    let base = fill_holes(&mask.and_not(&pre), 2);

    // 2. 中心線。
    let line_width = options.width();
    let skeleton = slim(prune(thin(&base), line_width.ceil() as usize + 2));
    let paths = trace(&skeleton);

    let strength = options.strength();
    let guard = (line_width.ceil() as i32) + 1;
    let mut protected = vec![false; width * height];
    let mut protect = |(cx, cy): P| {
        for dy in -guard..=guard {
            for dx in -guard..=guard {
                if dx * dx + dy * dy <= guard * guard {
                    if let Some(i) = index(mask, (cx + dx, cy + dy)) {
                        protected[i] = true;
                    }
                }
            }
        }
    };
    let mut pieces: Vec<Vec<P>> = Vec::new();
    for path in &paths {
        if !path.closed {
            // 端（入り抜き）と分岐。
            protect(path.points[0]);
            protect(*path.points.last().unwrap());
        }
        for piece in split_at_corners(&path.points, path.closed) {
            if piece.len() >= 2 {
                protect(piece[0]);
                protect(*piece.last().unwrap());
            }
            pieces.push(piece);
        }
    }

    // 3〜4. 区間ごとに、列の上端・下端を寄せる。
    let grid = Grid { mask: &base };
    let mut target: Vec<bool> = base.values.clone();
    let mut touched = vec![false; width * height];
    let mut want = vec![false; width * height];
    // 中心線からの距離（角をつなぐ側を選ぶのに使う）。
    let mut centre_distance: Vec<f32> = vec![f32::INFINITY; width * height];
    for piece in &pieces {
        if piece.len() < 3 {
            continue;
        }
        let smooth = smooth_points(piece);
        let columns = piece_columns(&smooth, &grid, line_width);
        for column in adjust_columns(columns, line_width, strength) {
            let (lo, hi) = (column.lo.min(column.orig_lo), column.hi.max(column.orig_hi));
            for t in lo..=hi {
                let p = column.at(t);
                let Some(i) = index(mask, p) else { continue };
                let d = (t as f32 - column.centre).abs();
                if d < centre_distance[i] {
                    centre_distance[i] = d;
                }
                if protected[i] {
                    continue;
                }
                touched[i] = true;
                want[i] |= (column.lo..=column.hi).contains(&t);
            }
        }
    }
    // 縦に数える所と横に数える所が重なる（45° 前後）ときは、どちらかが帯に入れた画素を残す。
    for i in 0..width * height {
        if touched[i] {
            target[i] = want[i];
        }
    }

    // 寄せたあとに残った、側面の1画素の出っぱり（向きの切り替わる所に出やすい）と、
    // 寄せたことで線から離れた小さな点も消す。
    let after = Mask::from_values(width, height, target.clone());
    let stray = spurs(&after).or(&specks(&after, 2));
    for (i, &stray) in stray.values.iter().enumerate() {
        if stray && !protected[i] {
            target[i] = false;
        }
    }

    // 5. 消すと途切れる画素は残す。
    for y in 0..height as i32 {
        for x in 0..width as i32 {
            let i = y as usize * width + x as usize;
            if base.values[i] && !target[i] && breaks_connection(&target, mask, (x, y)) {
                target[i] = true;
            }
        }
    }
    join_corners(&mut target, mask, &centre_distance);

    let target = Mask::from_values(width, height, target);
    (target.and_not(mask), mask.and_not(&target))
}

/// 8 近傍でつながった `limit` 画素以下のかたまり（離れた点）。
fn specks(mask: &Mask, limit: usize) -> Mask {
    let (width, height) = (mask.width, mask.height);
    let mut seen = vec![false; width * height];
    let mut out = Mask::new(width, height);
    for start in 0..width * height {
        if seen[start] || !mask.values[start] {
            continue;
        }
        let mut stack = vec![start];
        let mut members = Vec::new();
        seen[start] = true;
        while let Some(i) = stack.pop() {
            members.push(i);
            let (x, y) = ((i % width) as i32, (i / width) as i32);
            for (dx, dy) in RING {
                if let Some(n) = index(mask, (x + dx, y + dy)) {
                    if mask.values[n] && !seen[n] {
                        seen[n] = true;
                        stack.push(n);
                    }
                }
            }
        }
        if members.len() <= limit {
            for i in members {
                out.values[i] = true;
            }
        }
    }
    out
}

/// 線に囲まれた、上下左右でつながった `limit` 画素以下の穴を埋める。
fn fill_holes(mask: &Mask, limit: usize) -> Mask {
    let (width, height) = (mask.width, mask.height);
    let mut out = mask.clone();
    let mut seen = vec![false; width * height];
    for start in 0..width * height {
        if seen[start] || mask.values[start] {
            continue;
        }
        let mut stack = vec![start];
        let mut members = Vec::new();
        let mut open = false;
        seen[start] = true;
        while let Some(i) = stack.pop() {
            members.push(i);
            let (x, y) = ((i % width) as i32, (i / width) as i32);
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                match index(mask, (x + dx, y + dy)) {
                    None => open = true,
                    Some(n) => {
                        if !mask.values[n] && !seen[n] {
                            seen[n] = true;
                            stack.push(n);
                        }
                    }
                }
            }
            if members.len() > limit {
                open = true;
            }
        }
        if !open {
            for i in members {
                out.values[i] = true;
            }
        }
    }
    out
}

/// Zhang–Suen の細線化のあと、L 字の角の 1 画素を落として 8 近傍で1本にする。
fn thin(mask: &Mask) -> Mask {
    let mut m = mask.clone();
    let (width, height) = (m.width as i32, m.height as i32);
    let ring = |m: &Mask, x: i32, y: i32| -> [bool; 8] {
        let mut r = [false; 8];
        for (k, (dx, dy)) in RING.iter().enumerate() {
            r[k] = m.at((y + dy) as isize, (x + dx) as isize);
        }
        r
    };
    loop {
        let mut changed = false;
        for step in 0..2 {
            let mut remove = Vec::new();
            for y in 0..height {
                for x in 0..width {
                    if !m.at(y as isize, x as isize) {
                        continue;
                    }
                    // P2..P9 = 北, 北東, 東, 南東, 南, 南西, 西, 北西。
                    let r = ring(&m, x, y);
                    let b = r.iter().filter(|&&v| v).count();
                    if !(2..=6).contains(&b) {
                        continue;
                    }
                    let a = (0..8).filter(|&k| !r[k] && r[(k + 1) % 8]).count();
                    if a != 1 {
                        continue;
                    }
                    let (n, e, s, w) = (r[0], r[2], r[4], r[6]);
                    let ok = if step == 0 {
                        !(e && s && (n || w))
                    } else {
                        !(n && w && (e || s))
                    };
                    if ok {
                        remove.push((x, y));
                    }
                }
            }
            for &(x, y) in &remove {
                m.values[y as usize * m.width + x as usize] = false;
            }
            changed |= !remove.is_empty();
        }
        if !changed {
            break;
        }
    }
    slim(m)
}

/// 2つ以上の隣を持ち、消しても隣どうしがつながったままの画素（L 字の角・3画素の三角）を
/// 落とす。8 近傍で1本の線にする。
fn slim(mut m: Mask) -> Mask {
    let (width, height) = (m.width as i32, m.height as i32);
    let ring = |m: &Mask, x: i32, y: i32| -> [bool; 8] {
        let mut r = [false; 8];
        for (k, (dx, dy)) in RING.iter().enumerate() {
            r[k] = m.at((y + dy) as isize, (x + dx) as isize);
        }
        r
    };
    loop {
        let mut changed = false;
        for y in 0..height {
            for x in 0..width {
                if !m.at(y as isize, x as isize) {
                    continue;
                }
                let r = ring(&m, x, y);
                if r.iter().filter(|&&v| v).count() < 2 {
                    continue;
                }
                if ring_groups(&r) == 1 {
                    m.values[y as usize * m.width + x as usize] = false;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    m
}

/// 分岐から出た `limit` 画素以下の短い枝（ふちのでこぼこから出たもの）を落とす。
fn prune(mut skeleton: Mask, limit: usize) -> Mask {
    let degree = |m: &Mask, (x, y): P| {
        RING.iter()
            .filter(|(dx, dy)| m.at((y + dy) as isize, (x + dx) as isize))
            .count()
    };
    for _ in 0..2 {
        let (width, height) = (skeleton.width as i32, skeleton.height as i32);
        let mut cut: Vec<P> = Vec::new();
        for y in 0..height {
            for x in 0..width {
                if !skeleton.at(y as isize, x as isize) || degree(&skeleton, (x, y)) != 1 {
                    continue;
                }
                // 端から分岐までたどる。
                let mut branch = vec![(x, y)];
                let (mut prev, mut cur) = ((x, y), (x, y));
                let reached = loop {
                    let next = RING
                        .iter()
                        .map(|(dx, dy)| (cur.0 + dx, cur.1 + dy))
                        .find(|&q| {
                            q != prev
                                && !branch.contains(&q)
                                && skeleton.at(q.1 as isize, q.0 as isize)
                        });
                    let Some(next) = next else { break false };
                    if degree(&skeleton, next) >= 3 {
                        break true;
                    }
                    branch.push(next);
                    if branch.len() > limit {
                        break false;
                    }
                    prev = cur;
                    cur = next;
                };
                if reached && branch.len() <= limit {
                    cut.extend(branch);
                }
            }
        }
        if cut.is_empty() {
            break;
        }
        for (x, y) in cut {
            skeleton.values[y as usize * skeleton.width + x as usize] = false;
        }
    }
    skeleton
}

struct Path {
    points: Vec<P>,
    closed: bool,
}

/// 中心線を、端・分岐で区切った道にたどる。
fn trace(skeleton: &Mask) -> Vec<Path> {
    let grid = Grid { mask: skeleton };
    let neighbours = |p: P| -> Vec<P> {
        RING.iter()
            .map(|(dx, dy)| (p.0 + dx, p.1 + dy))
            .filter(|&q| grid.on(q))
            .collect()
    };
    let (width, height) = (skeleton.width as i32, skeleton.height as i32);
    let is_node = |p: P| neighbours(p).len() != 2;
    let mut used = vec![false; skeleton.width * skeleton.height];
    let mut paths = Vec::new();
    let walk = |start: P, first: P, used: &mut Vec<bool>| -> Path {
        let mut points = vec![start, first];
        let (mut prev, mut cur) = (start, first);
        loop {
            if is_node(cur) || cur == start {
                break;
            }
            used[index(skeleton, cur).unwrap()] = true;
            let next = neighbours(cur).into_iter().find(|&q| {
                q != prev
                    && !points[..points.len() - 1].contains(&q)
                    && (is_node(q) || q == start || !used[index(skeleton, q).unwrap()])
            });
            let Some(next) = next else { break };
            points.push(next);
            prev = cur;
            cur = next;
        }
        let closed = points.len() > 2 && points.first() == points.last();
        if closed {
            points.pop();
        }
        Path { points, closed }
    };
    // 端・分岐から。
    for y in 0..height {
        for x in 0..width {
            let p = (x, y);
            if !grid.on(p) || !is_node(p) {
                continue;
            }
            for q in neighbours(p) {
                let qi = index(skeleton, q).unwrap();
                if used[qi] {
                    continue;
                }
                if is_node(q) {
                    // 分岐どうしが隣り合う所は、一方向だけ数える。
                    if (q.1, q.0) > (p.1, p.0) {
                        paths.push(Path {
                            points: vec![p, q],
                            closed: false,
                        });
                    }
                    continue;
                }
                paths.push(walk(p, q, &mut used));
            }
            if neighbours(p).is_empty() {
                paths.push(Path {
                    points: vec![p],
                    closed: false,
                });
            }
        }
    }
    // 端の無い輪。
    for y in 0..height {
        for x in 0..width {
            let p = (x, y);
            let i = index(skeleton, p).unwrap();
            if !grid.on(p) || used[i] || is_node(p) {
                continue;
            }
            used[i] = true;
            let first = neighbours(p)[0];
            paths.push(walk(p, first, &mut used));
        }
    }
    paths
}

/// 鋭い角（前後 3 画素の向きが 55° 以上曲がる所）で区切る。
fn split_at_corners(points: &[P], closed: bool) -> Vec<Vec<P>> {
    const K: usize = 3;
    let n = points.len();
    if n < 2 * K + 1 {
        return vec![points.to_vec()];
    }
    let angle = |i: usize| -> f32 {
        let a = points[i - K];
        let b = points[i];
        let c = points[i + K];
        let (ux, uy) = ((b.0 - a.0) as f32, (b.1 - a.1) as f32);
        let (vx, vy) = ((c.0 - b.0) as f32, (c.1 - b.1) as f32);
        let dot = ux * vx + uy * vy;
        let len = (ux.hypot(uy) * vx.hypot(vy)).max(1e-6);
        (dot / len).clamp(-1.0, 1.0).acos()
    };
    let limit = 55f32.to_radians();
    let turns: Vec<f32> = (0..n)
        .map(|i| if i >= K && i + K < n { angle(i) } else { 0.0 })
        .collect();
    let mut cuts = Vec::new();
    for i in K..n.saturating_sub(K) {
        let local_max = turns[i] >= turns[i - 1] && turns[i] > turns[i + 1];
        if turns[i] >= limit && local_max {
            cuts.push(i);
        }
    }
    let _ = closed;
    let mut pieces = Vec::new();
    let mut start = 0;
    for cut in cuts {
        pieces.push(points[start..=cut].to_vec());
        start = cut;
    }
    pieces.push(points[start..].to_vec());
    pieces
}

/// 移動平均（前後 2 点）を 2 回。両端は動かさない。
fn smooth_points(points: &[P]) -> Vec<(f32, f32)> {
    let mut out: Vec<(f32, f32)> = points.iter().map(|&(x, y)| (x as f32, y as f32)).collect();
    let n = out.len();
    for _ in 0..2 {
        let prev = out.clone();
        for (i, point) in out.iter_mut().enumerate().take(n - 1).skip(1) {
            let r = 2.min(i).min(n - 1 - i);
            let (mut sx, mut sy) = (0.0, 0.0);
            for p in &prev[i - r..=i + r] {
                sx += p.0;
                sy += p.1;
            }
            let count = (2 * r + 1) as f32;
            *point = (sx / count, sy / count);
        }
    }
    out
}

/// 列（`vertical`＝縦に数える）か行の1本。
#[derive(Clone, Copy, Debug)]
struct Column {
    vertical: bool,
    /// 列なら x、行なら y。
    at: i32,
    /// 理想の中心（列なら y、行なら x）。
    centre: f32,
    /// 今の線の範囲（両端を含む）。
    orig_lo: i32,
    orig_hi: i32,
    /// 寄せたあとの範囲。
    lo: i32,
    hi: i32,
}

impl Column {
    fn at(&self, t: i32) -> P {
        if self.vertical {
            (self.at, t)
        } else {
            (t, self.at)
        }
    }
}

/// なめらかにした中心線の区間の、列（ゆるい所）・行（急な所）。今の線の範囲を添える。
fn piece_columns(smooth: &[(f32, f32)], grid: &Grid<'_>, line_width: f32) -> Vec<Column> {
    let n = smooth.len();
    // 向き：前後 3 点の差。45° をまたぐときは少しの余裕をもって切り替える。
    let mut vertical = {
        let (a, b) = (smooth[0], smooth[n - 1]);
        (b.0 - a.0).abs() >= (b.1 - a.1).abs()
    };
    let mut seen: HashMap<(bool, i32), usize> = HashMap::new();
    let mut columns: Vec<Column> = Vec::new();
    for i in 0..n - 1 {
        let (a, b) = (smooth[i], smooth[i + 1]);
        let (lo, hi) = (i.saturating_sub(3), (i + 4).min(n - 1));
        let (tx, ty) = (smooth[hi].0 - smooth[lo].0, smooth[hi].1 - smooth[lo].1);
        if vertical && ty.abs() > tx.abs() * 1.15 {
            vertical = false;
        } else if !vertical && tx.abs() > ty.abs() * 1.15 {
            vertical = true;
        }
        // 列なら x の整数の中心を、行なら y の整数の中心をなめる。
        let (u0, u1, v0, v1) = if vertical {
            (a.0, b.0, a.1, b.1)
        } else {
            (a.1, b.1, a.0, b.0)
        };
        let (start, end) = (u0.min(u1).ceil() as i32, u0.max(u1).floor() as i32);
        for u in start..=end {
            if seen.contains_key(&(vertical, u)) {
                continue;
            }
            let t = if (u1 - u0).abs() < 1e-6 {
                0.5
            } else {
                (u as f32 - u0) / (u1 - u0)
            };
            let centre = v0 + (v1 - v0) * t;
            let Some((orig_lo, orig_hi)) = run_near(grid, vertical, u, centre, line_width) else {
                continue;
            };
            seen.insert((vertical, u), columns.len());
            columns.push(Column {
                vertical,
                at: u,
                centre,
                orig_lo,
                orig_hi,
                lo: orig_lo,
                hi: orig_hi,
            });
        }
    }
    columns
}

/// 列（行）`u` で、中心 `centre` にいちばん近い線の画素を含む続きの範囲。
fn run_near(
    grid: &Grid<'_>,
    vertical: bool,
    u: i32,
    centre: f32,
    line_width: f32,
) -> Option<(i32, i32)> {
    let at = |t: i32| if vertical { (u, t) } else { (t, u) };
    let reach = (line_width / 2.0).ceil() as i32 + 2;
    let c = centre.round() as i32;
    let start = (0..=reach)
        .flat_map(|d| [c - d, c + d])
        .find(|&t| grid.on(at(t)))?;
    let (mut lo, mut hi) = (start, start);
    while grid.on(at(lo - 1)) {
        lo -= 1;
    }
    while grid.on(at(hi + 1)) {
        hi += 1;
    }
    // 1画素あけて斜めにくっついた1画素（ふちの出っぱり）も含める。並んだ別の線は含めない。
    if !grid.on(at(hi + 1)) && grid.on(at(hi + 2)) && !grid.on(at(hi + 3)) {
        hi += 2;
    }
    if !grid.on(at(lo - 1)) && grid.on(at(lo - 2)) && !grid.on(at(lo - 3)) {
        lo -= 2;
    }
    Some((lo, hi))
}

/// 列ごとの上端・下端を、整えの強さで理想の帯へ寄せる。
fn adjust_columns(mut columns: Vec<Column>, line_width: f32, strength: f32) -> Vec<Column> {
    let n = columns.len();
    // その所の太さ（前後 2 本の平均）。
    let local: Vec<f32> = (0..n)
        .map(|i| {
            let (lo, hi) = (i.saturating_sub(2), (i + 2).min(n.saturating_sub(1)));
            let sum: f32 = columns[lo..=hi]
                .iter()
                .map(|c| (c.orig_hi - c.orig_lo + 1) as f32)
                .sum();
            sum / (hi - lo + 1) as f32
        })
        .collect();
    // 位置の寄せ方：強さ 50 で理想どおり。
    let reach = (strength * 2.0).min(1.0);
    for (column, local) in columns.iter_mut().zip(local) {
        // 太すぎる所（塗りつぶした塊など）は線ではないので触らない。
        if (column.orig_hi - column.orig_lo + 1) as f32 > line_width * 2.0 + 2.0 {
            continue;
        }
        let width = local + (line_width - local) * strength;
        let half = width / 2.0;
        // (centre - half, centre + half] に中心がある画素。
        let mut ideal_lo = (column.centre - half).floor() as i32 + 1;
        let mut ideal_hi = (column.centre + half).floor() as i32;
        if ideal_lo > ideal_hi {
            ideal_lo = column.centre.round() as i32;
            ideal_hi = ideal_lo;
        }
        let toward = |orig: i32, ideal: i32| orig + ((ideal - orig) as f32 * reach).round() as i32;
        let mut lo = toward(column.orig_lo, ideal_lo);
        let mut hi = toward(column.orig_hi, ideal_hi);
        if lo > hi {
            let mid = (lo + hi) / 2;
            lo = mid;
            hi = mid;
        }
        column.lo = lo;
        column.hi = hi;
    }
    columns
}

/// 画素 `p` を消すと、まわり 3×3 の線が途切れるか（8 近傍で数える）。
fn breaks_connection(target: &[bool], mask: &Mask, (x, y): P) -> bool {
    let on = |dx: i32, dy: i32| index(mask, (x + dx, y + dy)).is_some_and(|i| target[i]);
    let mut ring = [false; 8];
    for (k, &(dx, dy)) in RING.iter().enumerate() {
        ring[k] = on(dx, dy);
    }
    if ring.iter().filter(|&&v| v).count() < 2 {
        return false;
    }
    ring_groups(&ring) > 1
}

/// 3×3 のまわり 8 画素のうち、真のものが 8 近傍でいくつのかたまりになるか。
fn ring_groups(ring: &[bool; 8]) -> usize {
    // 輪の上でつながったかたまりを数える（斜めの隣は、間の上下左右を経てつながる）。
    let mut groups = 0;
    let mut seen = [false; 8];
    for start in 0..8 {
        if !ring[start] || seen[start] {
            continue;
        }
        groups += 1;
        let mut stack = vec![start];
        seen[start] = true;
        while let Some(k) = stack.pop() {
            for step in [1, 7] {
                let next = (k + step) % 8;
                if ring[next] && !seen[next] {
                    seen[next] = true;
                    stack.push(next);
                }
            }
            // 上下左右の隣どうしは、斜めの角が無くても 8 近傍で直接つながる。
            if k % 2 == 0 {
                for step in [2, 6] {
                    let next = (k + step) % 8;
                    if ring[next] && !seen[next] {
                        seen[next] = true;
                        stack.push(next);
                    }
                }
            }
        }
    }
    groups
}

/// 角だけで接する所へ1画素足し、上下左右でつなぐ。足すのは中心線に近い方。
fn join_corners(target: &mut [bool], mask: &Mask, centre_distance: &[f32]) {
    let (width, height) = (mask.width as i32, mask.height as i32);
    let on = |t: &[bool], p: P| index(mask, p).is_some_and(|i| t[i]);
    let mut add = Vec::new();
    for y in 0..height {
        for x in 0..width {
            if !on(target, (x, y)) {
                continue;
            }
            for (dx, dy) in [(1, 1), (-1, 1)] {
                let d = (x + dx, y + dy);
                let (a, b) = ((x + dx, y), (x, y + dy));
                if on(target, d) && !on(target, a) && !on(target, b) {
                    let da = index(mask, a).map_or(f32::INFINITY, |i| centre_distance[i]);
                    let db = index(mask, b).map_or(f32::INFINITY, |i| centre_distance[i]);
                    add.push(if db < da { b } else { a });
                }
            }
        }
    }
    for p in add {
        if let Some(i) = index(mask, p) {
            target[i] = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(m: &Mask, (add, remove): &(Mask, Mask)) -> Mask {
        m.or(add).and_not(remove)
    }

    fn rows(m: &Mask) -> Vec<String> {
        m.values
            .chunks(m.width)
            .map(|r| r.iter().map(|&v| if v { '#' } else { '.' }).collect())
            .collect()
    }

    /// 上下左右でつながったかたまりの数。
    fn components4(m: &Mask) -> usize {
        let mut seen = vec![false; m.values.len()];
        let mut count = 0;
        for s in 0..m.values.len() {
            if !m.values[s] || seen[s] {
                continue;
            }
            count += 1;
            let mut stack = vec![s];
            seen[s] = true;
            while let Some(i) = stack.pop() {
                let (x, y) = ((i % m.width) as i32, (i / m.width) as i32);
                for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    if let Some(n) = index(m, (x + dx, y + dy)) {
                        if m.values[n] && !seen[n] {
                            seen[n] = true;
                            stack.push(n);
                        }
                    }
                }
            }
        }
        count
    }

    /// ゆるい傾きの線を、太さ `thickness` の帯で描く（ふちにでこぼこを足せる）。
    fn sloped(
        width: usize,
        height: usize,
        slope: f32,
        thickness: f32,
        bumps: &[(usize, i32)],
    ) -> Mask {
        let mut m = Mask::new(width, height);
        for x in 0..width {
            let centre = 8.0 + slope * x as f32;
            let bump = bumps.iter().find(|(bx, _)| *bx == x).map_or(0, |b| b.1);
            for y in 0..height {
                let d = y as f32 - centre;
                let inside = d > -thickness / 2.0 && d <= thickness / 2.0 + bump as f32;
                if inside {
                    m.values[y * width + x] = true;
                }
            }
        }
        m
    }

    #[test]
    fn zero_strength_changes_nothing() {
        let m = sloped(40, 24, 0.2, 2.0, &[(20, 1)]);
        let (add, remove) = band_tidy(
            &m,
            BandOptions {
                width: 1.5,
                strength: 0,
            },
        );
        assert_eq!(add.count() + remove.count(), 0);
    }

    #[test]
    fn a_bump_on_the_edge_is_removed_and_the_line_stays_connected() {
        let m = sloped(48, 24, 0.25, 1.5, &[(24, 2)]);
        let before = components4(&m);
        for strength in [30, 50, 100] {
            let out = apply(
                &m,
                &band_tidy(
                    &m,
                    BandOptions {
                        width: 1.5,
                        strength,
                    },
                ),
            );
            // 出っぱりの列は2画素以下に戻る。
            let column: usize = (0..24).filter(|&y| out.values[y * 48 + 24]).count();
            assert!(
                column <= 2,
                "strength {strength}: {column}\n{}",
                rows(&out).join("\n")
            );
            assert_eq!(components4(&out), before, "{}", rows(&out).join("\n"));
        }
    }

    #[test]
    fn strong_tidy_makes_regular_steps_of_the_given_width() {
        // 太さがばらつく線（1〜3px）を、強さ 100・幅 1.5 で整える。
        let mut m = sloped(60, 30, 0.3, 2.0, &[]);
        for x in (5..55).step_by(7) {
            let y = (8.0 + 0.3 * x as f32).round() as usize + 2;
            m.values[y * 60 + x] = true;
        }
        let out = apply(
            &m,
            &band_tidy(
                &m,
                BandOptions {
                    width: 1.5,
                    strength: 100,
                },
            ),
        );
        // 端の近く（守る所）を除き、列の太さは 1 か 2。
        for x in 8..52 {
            let column = (0..30).filter(|&y| out.values[y * 60 + x]).count();
            assert!(
                (1..=2).contains(&column),
                "x {x}: {column}\n{}",
                rows(&out).join("\n")
            );
        }
        assert_eq!(components4(&out), 1);
    }

    #[test]
    fn isolated_dots_are_removed_and_ends_are_kept() {
        let mut m = sloped(40, 24, 0.0, 1.0, &[]);
        m.values[20 * 40 + 5] = true; // 離れた点
        let (add, remove) = band_tidy(&m, BandOptions::default());
        assert!(remove.values[20 * 40 + 5]);
        // 線の両端は変わらない。
        assert!(!remove.values[8 * 40] && !remove.values[8 * 40 + 39]);
        assert_eq!(add.count(), 0);
    }

    #[test]
    fn a_diagonal_one_pixel_line_is_joined_on_one_side() {
        // 斜め 45° の 1px の線：上下左右でつながるよう、同じ側へ足す。
        let mut m = Mask::new(20, 20);
        for i in 2..18 {
            m.values[i * 20 + i] = true;
        }
        let out = apply(
            &m,
            &band_tidy(
                &m,
                BandOptions {
                    width: 1.0,
                    strength: 50,
                },
            ),
        );
        assert_eq!(components4(&out), 1, "{}", rows(&out).join("\n"));
    }

    #[test]
    fn a_sharp_corner_is_kept() {
        // 直角の角。
        let mut m = Mask::new(30, 30);
        for i in 5..25 {
            m.values[5 * 30 + i] = true;
            m.values[i * 30 + 24] = true;
        }
        let out = apply(&m, &band_tidy(&m, BandOptions::default()));
        assert!(out.values[5 * 30 + 24], "{}", rows(&out).join("\n"));
        assert_eq!(components4(&out), 1);
    }
}
