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
//! 5. 交差・分岐（近い分岐点はひとまとめ）のまわりは、出ていく線を分岐の外の線の中心から
//!    まっすぐ延ばし（X 字の交差で向かい合う線は1本の直線として当てはめ、交点の手前と先で
//!    ずれないようにする）、その帯へ描き直して墨溜まりを減らす。帯の太さと位置の寄せ方は
//!    4. と同じく強さで決める。近くを通る別の線は触らない。描き直すと分岐のまわりの
//!    つながりが変わる（曲がった線と浅く交わる所で線が切れるなど）分岐は、描き直さない。
//! 6. 守ること：鋭い角のまわりは変えない。分岐のまわりも 5. のほかは変えない。
//!    線の端（入り抜き）は、中心線を先へ延ばして端まで整えるが、細くするだけで太くせず、
//!    線が短くならないよう各列に1画素は残す。
//!    消すと線が途切れる画素は残す。最後に、角だけで接する所へ1画素足して上下左右でつなぐ
//!    （足す側は中心線に近い方で、1本の線の中でそろう）。

use super::{spurs, Mask};
use std::collections::{HashMap, HashSet};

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

pub(super) type P = (i32, i32);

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
    let disk = |marks: &mut [bool], (cx, cy): P, r: i32| {
        for dy in -r..=r {
            for dx in -r..=r {
                if dx * dx + dy * dy <= r * r {
                    if let Some(i) = index(mask, (cx + dx, cy + dy)) {
                        marks[i] = true;
                    }
                }
            }
        }
    };
    // 線の端（入り抜き）：中心線の端で、ほかの中心線につながらない所。
    let free_end = |(x, y): P| {
        let around = (-1..=1)
            .flat_map(|dy| (-1..=1).map(move |dx| (dx, dy)))
            .filter(|&(dx, dy)| {
                (dx, dy) != (0, 0) && skeleton.at((y + dy) as isize, (x + dx) as isize)
            })
            .count();
        around <= 1
    };
    // 分岐・鋭い角のまわりは変えない。
    let mut protected = vec![false; width * height];
    // 線の端のまわりは、細くするだけで、太くしない（入り抜きの細さを保つ）。
    let mut at_end = vec![false; width * height];
    let mut pieces: Vec<(Vec<P>, bool, bool)> = Vec::new();
    for path in &paths {
        for piece in split_at_corners(&path.points, path.closed) {
            let (first, last) = (piece[0], *piece.last().unwrap());
            let free_first = !path.closed && first == path.points[0] && free_end(first);
            let free_last = !path.closed && last == *path.points.last().unwrap() && free_end(last);
            if piece.len() >= 2 || !path.closed {
                for (point, free) in [(first, free_first), (last, free_last)] {
                    if free {
                        // 中心線を先へ延ばす分（[`extend_ends`]）も含める。
                        disk(&mut at_end, point, 2 * guard);
                    } else {
                        disk(&mut protected, point, guard);
                    }
                }
            }
            pieces.push((piece, free_first, free_last));
        }
    }

    let junctions = junctions(&skeleton, &base, &paths, guard, line_width);

    // 3〜4. 区間ごとに、列の上端・下端を寄せる。
    let grid = Grid { mask: &base };
    let mut target: Vec<bool> = base.values.clone();
    let mut touched = vec![false; width * height];
    let mut want = vec![false; width * height];
    // 中心線からの距離（角をつなぐ側を選ぶのに使う）。
    let mut centre_distance: Vec<f32> = vec![f32::INFINITY; width * height];
    for (piece, free_first, free_last) in &pieces {
        if piece.len() < 3 {
            continue;
        }
        let smooth = extend_ends(smooth_points(piece), *free_first, *free_last, guard);
        let columns = piece_columns(&smooth, &grid, line_width);
        for mut column in adjust_columns(columns, line_width, strength) {
            // 太すぎる所は触らない（中心線からの距離だけ数える）。分岐の近くでは、列が隣の線に
            // 沿って長く伸びることがあり、そこを「残す」に数えると、隣の線が太いまま残る。
            let thick = too_thick(&column, line_width);
            let near_end =
                index(mask, column.at(column.centre.round() as i32)).is_some_and(|i| at_end[i]);
            if near_end {
                // 線の端では、中心から離れた別の線を拾わない。
                let c = column.centre.round() as i32;
                if column.orig_lo > c + 1 || column.orig_hi < c - 1 {
                    continue;
                }
                // 帯が今の線から外れても、今の線を1画素は残す（線が短くならない）。
                if column.hi < column.orig_lo || column.lo > column.orig_hi {
                    let keep = c.clamp(column.orig_lo, column.orig_hi);
                    (column.lo, column.hi) = (keep, keep);
                }
            }
            let (lo, hi) = (column.lo.min(column.orig_lo), column.hi.max(column.orig_hi));
            for t in lo..=hi {
                let p = column.at(t);
                let Some(i) = index(mask, p) else { continue };
                let d = (t as f32 - column.centre).abs();
                if d < centre_distance[i] {
                    centre_distance[i] = d;
                }
                if thick || protected[i] {
                    continue;
                }
                touched[i] = true;
                // 端のまわりでは足さない。
                want[i] |= (column.lo..=column.hi).contains(&t) && (base.values[i] || !at_end[i]);
            }
        }
    }
    // 縦に数える所と横に数える所が重なる（45° 前後）ときは、どちらかが帯に入れた画素を残す。
    for i in 0..width * height {
        if touched[i] {
            target[i] = want[i];
        }
    }
    // 交差・分岐のまわりの墨溜まりを減らす。
    // 分岐のまわりで帯に描き直した画素。帯どうしがつながっているので、途切れの見張りから外す。
    let mut redrawn = vec![false; width * height];
    for junction in &junctions {
        // 直線で描き直すと、曲がった線と交わる所などで線が切れることがある。分岐の
        // まわりのつながり（線のかたまりと、線で仕切られた所）が変わるなら描き直さない。
        let window = junction_window(junction, width, height);
        let saved: Vec<(usize, bool, bool)> = window_pixels(window, width)
            .map(|i| (i, target[i], redrawn[i]))
            .collect();
        let before = connectivity(&target, window, width);
        trim_junction(
            junction,
            &base,
            &skeleton,
            &mut target,
            &mut redrawn,
            line_width,
            strength,
        );
        if connectivity(&target, window, width) != before {
            for (i, t, r) in saved {
                target[i] = t;
                redrawn[i] = r;
            }
        }
    }

    // 寄せたあとに残った、側面の1画素の出っぱり（向きの切り替わる所に出やすい）と、
    // 寄せたことで線から離れた小さな点も消す。
    let after = Mask::from_values(width, height, target.clone());
    let stray = spurs(&after).or(&specks(&after, 2));
    for (i, &stray) in stray.values.iter().enumerate() {
        if stray && !protected[i] && !at_end[i] {
            target[i] = false;
        }
    }

    // 6. 消すと途切れる画素は残す。
    for y in 0..height as i32 {
        for x in 0..width as i32 {
            let i = y as usize * width + x as usize;
            if base.values[i]
                && !target[i]
                && !(redrawn[i] && strength >= 0.5)
                && breaks_connection(&target, mask, (x, y))
            {
                target[i] = true;
            }
        }
    }
    join_corners(&mut target, mask, &centre_distance, &at_end);

    let target = Mask::from_values(width, height, target);
    (target.and_not(mask), mask.and_not(&target))
}

/// 分岐を描き直す範囲を 2 画素広げた矩形（左, 上, 右, 下。両端を含む）。
type Window = (usize, usize, usize, usize);

fn junction_window(junction: &Junction, width: usize, height: usize) -> Window {
    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for &(x, y) in &junction.zone {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    (
        (x0 - 2).max(0) as usize,
        (y0 - 2).max(0) as usize,
        (x1 + 2).min(width as i32 - 1) as usize,
        (y1 + 2).min(height as i32 - 1) as usize,
    )
}

/// 矩形の画素（行優先の添字）。
fn window_pixels((x0, y0, x1, y1): Window, width: usize) -> impl Iterator<Item = usize> {
    (y0..=y1).flat_map(move |y| (x0..=x1).map(move |x| y * width + x))
}

/// 矩形の中の、線のかたまり（8 近傍）の数と、線で仕切られた所（上下左右）の数。
/// 矩形のふちに届くものだけ数える（中に浮いた点はあとで消える）。
fn connectivity(target: &[bool], (x0, y0, x1, y1): Window, width: usize) -> (usize, usize) {
    let (w, h) = (x1 - x0 + 1, y1 - y0 + 1);
    let at = |x: usize, y: usize| target[(y0 + y) * width + x0 + x];
    let mut seen = vec![false; w * h];
    let (mut lines, mut spaces) = (0, 0);
    let mut stack = Vec::new();
    for start in 0..w * h {
        if seen[start] {
            continue;
        }
        seen[start] = true;
        let on = at(start % w, start / w);
        let mut touches = false;
        stack.push(start);
        while let Some(k) = stack.pop() {
            let (x, y) = ((k % w) as i64, (k / w) as i64);
            touches |= x == 0 || y == 0 || x == w as i64 - 1 || y == h as i64 - 1;
            for dy in -1..=1i64 {
                for dx in -1..=1i64 {
                    if (dx, dy) == (0, 0) || (!on && dx != 0 && dy != 0) {
                        continue;
                    }
                    let (nx, ny) = (x + dx, y + dy);
                    if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                        continue;
                    }
                    let j = ny as usize * w + nx as usize;
                    if !seen[j] && at(nx as usize, ny as usize) == on {
                        seen[j] = true;
                        stack.push(j);
                    }
                }
            }
        }
        if touches {
            if on {
                lines += 1;
            } else {
                spaces += 1;
            }
        }
    }
    (lines, spaces)
}

/// 交差・分岐（近くの分岐点はひとまとめ）と、そこから出る線の向き。
struct Junction {
    /// 墨溜まりを減らす範囲（分岐点のまわり）。
    zone: Vec<P>,
    /// この分岐につながる中心線の画素。
    own: HashSet<P>,
    /// 出ていく線。
    arms: Vec<Arm>,
}

type Segment = ((f32, f32), (f32, f32));

/// 分岐から出ていく線。
struct Arm {
    /// 分岐の外の線の中心から、分岐の中心までまっすぐ延ばした線分。向かいの線と
    /// 1本の直線として通るときは、向かいの線の外の端まで。
    segment: Segment,
    /// 分岐の外の線の中心（直線を当てはめた点）。
    runs: Vec<(f32, f32)>,
    /// 分岐から外へ向かう向き。
    dir: (f32, f32),
    /// 分岐の外での線の太さ（列を寄せるときと同じ向きに数える）。
    thickness: f32,
}

fn junctions(
    skeleton: &Mask,
    base: &Mask,
    paths: &[Path],
    guard: i32,
    line_width: f32,
) -> Vec<Junction> {
    let lines = Grid { mask: base };
    let grid = Grid { mask: skeleton };
    let degree = |p: P| {
        RING.iter()
            .filter(|(dx, dy)| grid.on((p.0 + dx, p.1 + dy)))
            .count()
    };
    let mut nodes: Vec<P> = Vec::new();
    for y in 0..skeleton.height as i32 {
        for x in 0..skeleton.width as i32 {
            if grid.on((x, y)) && degree((x, y)) >= 3 {
                nodes.push((x, y));
            }
        }
    }
    // 近い分岐点（X 字の交差は、細線化で2つの Y 字に分かれる）をまとめる。
    let near = |a: P, b: P, r: i32| (a.0 - b.0).pow(2) + (a.1 - b.1).pow(2) <= r * r;
    let mut group: Vec<usize> = (0..nodes.len()).collect();
    fn root(group: &mut [usize], i: usize) -> usize {
        let mut i = i;
        while group[i] != i {
            group[i] = group[group[i]];
            i = group[i];
        }
        i
    }
    // 近さは中心線の上の道のりで測る。隣の指の関節の線のように、細い隙間をはさんで
    // 近くにある別の分岐をまとめると、別々の線を 1 本の直線として組にし、隙間を埋める。
    let node_set: HashSet<P> = nodes.iter().copied().collect();
    let position: HashMap<P, usize> = nodes.iter().enumerate().map(|(i, &p)| (p, i)).collect();
    for (a, &start) in nodes.iter().enumerate() {
        let mut seen: HashSet<P> = HashSet::from([start]);
        let mut frontier = vec![start];
        for _ in 0..2 * guard {
            let mut next = Vec::new();
            for p in frontier {
                for (dx, dy) in RING {
                    let q = (p.0 + dx, p.1 + dy);
                    if grid.on(q) && near(q, start, 2 * guard) && seen.insert(q) {
                        next.push(q);
                    }
                }
            }
            frontier = next;
        }
        for q in seen {
            if let Some(&b) = position.get(&q) {
                let (ra, rb) = (root(&mut group, a), root(&mut group, b));
                group[ra] = rb;
            }
        }
    }
    let mut clusters: HashMap<usize, Vec<P>> = HashMap::new();
    for (i, &node) in nodes.iter().enumerate() {
        let r = root(&mut group, i);
        clusters.entry(r).or_default().push(node);
    }

    let radius = guard + 2;
    let mut out = Vec::new();
    'cluster: for members in clusters.into_values() {
        let inside = |p: P, r: i32| members.iter().any(|&n| near(p, n, r));
        let count = members.len() as f32;
        let centre = (
            members.iter().map(|p| p.0 as f32).sum::<f32>() / count,
            members.iter().map(|p| p.1 as f32).sum::<f32>() / count,
        );
        let mut arms = Vec::new();
        let mut own = HashSet::new();
        for path in paths.iter().filter(|p| !p.closed && p.points.len() >= 2) {
            let ends = [path.points[0], *path.points.last().unwrap()];
            for (k, &end) in ends.iter().enumerate() {
                if !members.contains(&end) {
                    continue;
                }
                let walk: Vec<P> = if k == 0 {
                    path.points.clone()
                } else {
                    path.points.iter().rev().copied().collect()
                };
                own.extend(walk.iter().copied().filter(|&p| inside(p, radius + 3)));
                // 分岐から出た向きのまま続く所だけ取る（出だし 5 画素の向きから 15° より
                // 曲がったら止める）。指先や指の股のように線が折り返す所まで取ると、線の
                // 向きも、数える向き（縦・横）も測り違える。
                let ahead: Vec<P> = walk
                    .iter()
                    .copied()
                    .skip_while(|&p| inside(p, radius))
                    .take(24)
                    .collect();
                let outside = ahead;
                if outside.len() < 3 {
                    // 分岐のすぐ近くで終わる線（短い枝・入り抜き）。その分岐は変えない。
                    let other = walk[walk.len() - 1];
                    if !node_set.contains(&other) {
                        continue 'cluster;
                    }
                    continue;
                }
                // 列を寄せるときと同じ向き（ゆるい線は縦、急な線は横）に、線の画素の続きを数える。
                let (first, last) = (outside[0], outside[outside.len() - 1]);
                let vertical = (first.0 - last.0).abs() >= (first.1 - last.1).abs();
                let runs: Vec<((f32, f32), f32)> = outside
                    .iter()
                    .filter_map(|&p| {
                        let (u, c) = if vertical { (p.0, p.1) } else { (p.1, p.0) };
                        let (lo, hi) = run_near(&lines, vertical, u, c as f32, 1.0)?;
                        let mid = (lo + hi) as f32 / 2.0;
                        let centre = if vertical {
                            (u as f32, mid)
                        } else {
                            (mid, u as f32)
                        };
                        Some((centre, (hi - lo + 1) as f32))
                    })
                    .collect();
                if runs.len() < 3 {
                    continue;
                }
                let n = runs.len() as f32;
                // 太さは、先でほかの線に沿って長く伸びた所（短い線の先の分岐など）を数えずに
                // 測る。数えると太さが大きくなり、分岐のまわりに太い塊を描き足してしまう。
                // 線の向きと位置は、これまでどおりすべての列から測る。
                let thin: Vec<f32> = runs
                    .iter()
                    .map(|r| r.1)
                    .filter(|&run| run <= line_width * 2.0 + 2.0)
                    .collect();
                let thickness = if thin.is_empty() {
                    runs.iter().map(|r| r.1).sum::<f32>() / n
                } else {
                    thin.iter().sum::<f32>() / thin.len() as f32
                };
                let mean = (
                    runs.iter().map(|r| r.0 .0).sum::<f32>() / n,
                    runs.iter().map(|r| r.0 .1).sum::<f32>() / n,
                );
                // 線の中心の並びに、いちばん合う向き（主成分）。分岐から外へ向ける。
                let (mut sxx, mut sxy, mut syy) = (0.0f32, 0.0f32, 0.0f32);
                for ((x, y), _) in &runs {
                    let (dx, dy) = (x - mean.0, y - mean.1);
                    sxx += dx * dx;
                    sxy += dx * dy;
                    syy += dy * dy;
                }
                let angle = 0.5 * (2.0 * sxy).atan2(sxx - syy);
                let mut dir = (angle.cos(), angle.sin());
                let out_way = ((last.0 - first.0) as f32, (last.1 - first.1) as f32);
                if dir.0 * out_way.0 + dir.1 * out_way.1 < 0.0 {
                    dir = (-dir.0, -dir.1);
                }
                // 外の端から、分岐の中心を線へ落とした所まで。
                let to_centre = (centre.0 - mean.0) * dir.0 + (centre.1 - mean.1) * dir.1;
                let to_far = (last.0 as f32 - mean.0) * dir.0 + (last.1 as f32 - mean.1) * dir.1;
                let far = (mean.0 + dir.0 * to_far, mean.1 + dir.1 * to_far);
                let to = (mean.0 + dir.0 * to_centre, mean.1 + dir.1 * to_centre);
                arms.push(Arm {
                    segment: (far, to),
                    runs: runs.iter().map(|r| r.0).collect(),
                    dir,
                    thickness,
                });
            }
        }
        if arms.len() < 2 {
            continue;
        }
        let mut zone = Vec::new();
        let (x0, x1) = (
            members.iter().map(|p| p.0).min().unwrap() - radius,
            members.iter().map(|p| p.0).max().unwrap() + radius,
        );
        let (y0, y1) = (
            members.iter().map(|p| p.1).min().unwrap() - radius,
            members.iter().map(|p| p.1).max().unwrap() + radius,
        );
        for y in y0..=y1 {
            for x in x0..=x1 {
                if index(skeleton, (x, y)).is_some() && inside((x, y), radius) {
                    zone.push((x, y));
                }
            }
        }
        // 墨溜まりのない分岐（細い線どうしがきれいに交わる所。指の関節の線、V 字の先など）は
        // 描き直さない。分岐のまわりの線の画素が、中心線の長さと線の太さから見込むより
        // 1 割より多いときだけ描き直す（きれいな分岐は 0.5〜1.0 倍、墨溜まりは 1.15 倍から）。外の線から測った向きは、短い線や曲がる線では狂いやすく、
        // 墨溜まりのない所を描き直すと線を曲げたり隙間を埋めたりする。
        let thickness = arms.iter().map(|a| a.thickness).sum::<f32>() / arms.len() as f32;
        let (mut ink, mut centre_line) = (0usize, 0usize);
        for y in y0..=y1 {
            for x in x0..=x1 {
                if !inside((x, y), radius) {
                    continue;
                }
                if lines.on((x, y)) {
                    ink += 1;
                }
                if grid.on((x, y)) {
                    centre_line += 1;
                }
            }
        }
        if (ink as f32) <= centre_line as f32 * thickness.max(1.0) * 1.1 {
            continue;
        }
        pair_arms(&mut arms);
        out.push(Junction { zone, own, arms });
    }
    out
}

/// 点の並びに、いちばん合う直線（平均の点と向き）。
pub(super) fn fit_line(points: &[(f32, f32)]) -> ((f32, f32), (f32, f32)) {
    let n = points.len().max(1) as f32;
    let mean = (
        points.iter().map(|p| p.0).sum::<f32>() / n,
        points.iter().map(|p| p.1).sum::<f32>() / n,
    );
    let (mut sxx, mut sxy, mut syy) = (0.0f32, 0.0f32, 0.0f32);
    for (x, y) in points {
        let (dx, dy) = (x - mean.0, y - mean.1);
        sxx += dx * dx;
        sxy += dx * dy;
        syy += dy * dy;
    }
    let angle = 0.5 * (2.0 * sxy).atan2(sxx - syy);
    (mean, (angle.cos(), angle.sin()))
}

/// 向かい合う線（X 字の交差で、交点の両側にある同じ線）を、1本の直線として当てはめ直す。
/// 交点をはさんで線がずれないようにする。
fn pair_arms(arms: &mut [Arm]) {
    let limit = -(30f32.to_radians().cos());
    let mut pairs: Vec<(f32, usize, usize)> = Vec::new();
    for i in 0..arms.len() {
        for j in i + 1..arms.len() {
            let dot = arms[i].dir.0 * arms[j].dir.0 + arms[i].dir.1 * arms[j].dir.1;
            if dot < limit {
                pairs.push((dot, i, j));
            }
        }
    }
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut used = vec![false; arms.len()];
    for (_, i, j) in pairs {
        if used[i] || used[j] {
            continue;
        }
        used[i] = true;
        used[j] = true;
        let points: Vec<(f32, f32)> = arms[i].runs.iter().chain(&arms[j].runs).copied().collect();
        let (mean, dir) = fit_line(&points);
        let project = |p: (f32, f32)| {
            let t = (p.0 - mean.0) * dir.0 + (p.1 - mean.1) * dir.1;
            (mean.0 + dir.0 * t, mean.1 + dir.1 * t)
        };
        let (a, b) = (project(arms[i].segment.0), project(arms[j].segment.0));
        arms[i].segment = (a, b);
        arms[j].segment = (a, b);
    }
}

/// 線分の直線から、列を寄せるときと同じ向き（ゆるい線は縦、急な線は横）に数えた、
/// 符号つきのずれ。線分の両端より外（0.5 画素より先）は `None`。
fn axis_offset(p: (f32, f32), (a, b): Segment) -> Option<f32> {
    let (vx, vy) = (b.0 - a.0, b.1 - a.1);
    let length2 = vx * vx + vy * vy;
    if length2 < 1e-6 {
        return None;
    }
    let t = ((p.0 - a.0) * vx + (p.1 - a.1) * vy) / length2;
    let margin = 0.5 / length2.sqrt();
    if t < -margin || t > 1.0 + margin {
        return None;
    }
    Some(if vx.abs() >= vy.abs() {
        p.1 - (a.1 + (p.0 - a.0) * vy / vx)
    } else {
        p.0 - (a.0 + (p.1 - a.1) * vx / vy)
    })
}

/// 分岐のまわりで、出ていく線をまっすぐ延ばした帯から外れた画素（墨溜まり）を消す。
/// 足すことはしない。ほかの線の画素（いちばん近い中心線がこの分岐のものでない）は触らない。
fn trim_junction(
    junction: &Junction,
    base: &Mask,
    skeleton: &Mask,
    target: &mut [bool],
    redrawn: &mut [bool],
    line_width: f32,
    strength: f32,
) {
    // 残す帯の太さは、列を寄せるときと同じく、その線の太さと線の幅のあいだを強さで取る。
    // 強さ 50 からは帯ちょうどに描き直す（列を寄せるときと同じ）。弱いほど、帯から
    // はみ出した画素を残す。
    let slack = 1.0 - (strength * 2.0).min(1.0);
    let reach = (line_width.ceil() as i32) + 6;
    // 帯を描き足すのは、強さ 50 で帯いっぱいまで。弱いと中心の近くだけ（途切れを埋める）。
    let reach_band = (strength * 2.0).min(1.0);
    for &p in &junction.zone {
        let Some(i) = index(base, p) else { continue };
        let q = (p.0 as f32, p.1 as f32);
        // 帯の中心からの近さ：帯の中（足す）、少しはみ出し（今あれば残す）、外（消す）。
        let mut fill = false;
        let mut keep = false;
        for arm in &junction.arms {
            let Some(o) = axis_offset(q, arm.segment) else {
                continue;
            };
            let half = (arm.thickness + (line_width - arm.thickness) * strength) / 2.0;
            // 列と同じく (中心 - 半分, 中心 + 半分] に入る画素。
            fill |= -half * reach_band < o && o <= half * reach_band;
            keep |= -half - slack < o && o <= half + slack;
        }
        let on = base.values[i];
        if (on && keep) || (!on && !fill) {
            continue;
        }
        // いちばん近い中心線の画素が、この分岐のものか。
        let mut best = (i32::MAX, false);
        for dy in -reach..=reach {
            for dx in -reach..=reach {
                let s = (p.0 + dx, p.1 + dy);
                let d = dx * dx + dy * dy;
                if d >= best.0 {
                    continue;
                }
                let Some(si) = index(base, s) else { continue };
                if skeleton.values[si] {
                    best = (d, junction.own.contains(&s));
                }
            }
        }
        if best.1 {
            target[i] = on && keep || !on && fill;
            redrawn[i] = true;
        }
    }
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
pub(super) fn fill_holes(mask: &Mask, limit: usize) -> Mask {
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
pub(super) fn thin(mask: &Mask) -> Mask {
    thin_with(mask, false)
}

/// [`thin`] と同じだが、線の端（隣が 2 つで、その 2 つが隣り合う画素）を残す。45° の
/// 階段の 1px の線は、端の画素がこの形なので、ふつうの細線化では端から全部消えてしまう。
/// 変形の描き直し（ベタを除いた線だけを細線化する）で使う。線整えはベタも細線化するので、
/// ベタに穴が開かないよう、これまでどおり [`thin`] を使う。
pub(super) fn thin_keeping_ends(mask: &Mask) -> Mask {
    thin_with(mask, true)
}

fn thin_with(mask: &Mask, keep_ends: bool) -> Mask {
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
                    // 隣が 2 つで、その 2 つが隣り合う画素は線の端（45° の階段の線の端など）。
                    // 消すと次の画素がまた同じ形の端になり、線が端から全部消えてしまう。
                    if keep_ends && b == 2 && (0..8).any(|k| r[k] && r[(k + 1) % 8]) {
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
    slim_with(m, keep_ends)
}

/// 2つ以上の隣を持ち、消しても隣どうしがつながったままの画素（L 字の角・3画素の三角）を
/// 落とす。8 近傍で1本の線にする。
pub(super) fn slim(m: Mask) -> Mask {
    slim_with(m, false)
}

/// [`slim`] と同じだが、線の端（隣が 2 つだけの画素）を残す。1 画素ずつ順に落とすので、
/// 45° の階段の線は端の画素を落とすと次の画素がまた同じ形の端になり、線が端から全部
/// 消えてしまう。変形の描き直しで使う（線整えはこれまでどおり [`slim`]）。
pub(super) fn slim_keeping_ends(m: Mask) -> Mask {
    slim_with(m, true)
}

fn slim_with(mut m: Mask, keep_ends: bool) -> Mask {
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
                let count = r.iter().filter(|&&v| v).count();
                if count < 2 {
                    continue;
                }
                if ring_groups(&r) == 1 {
                    // 線の端（隣が 2 つ）を落とすと、隣がまた同じ形の端になって次々に落ち、
                    // 45° の階段の線は全部消える。そうなる端は残す（曲線の角の出っぱりは、
                    // 落としても隣が端にならないので落とす）。
                    if keep_ends && count == 2 {
                        m.values[y as usize * m.width + x as usize] = false;
                        let chain = RING.iter().zip(r).any(|(&(dx, dy), on)| {
                            if !on {
                                return false;
                            }
                            let n = ring(&m, x + dx, y + dy);
                            n.iter().filter(|&&v| v).count() == 2 && ring_groups(&n) == 1
                        });
                        m.values[y as usize * m.width + x as usize] = true;
                        if chain {
                            continue;
                        }
                    }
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
pub(super) fn prune(mut skeleton: Mask, limit: usize) -> Mask {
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

pub(super) struct Path {
    pub(super) points: Vec<P>,
    pub(super) closed: bool,
}

/// 中心線を、端・分岐で区切った道にたどる。
pub(super) fn trace(skeleton: &Mask) -> Vec<Path> {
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
pub(super) fn split_at_corners(points: &[P], closed: bool) -> Vec<Vec<P>> {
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
pub(super) fn smooth_points(points: &[P]) -> Vec<(f32, f32)> {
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

/// 線の端（`free_*`）の先へ、中心線をまっすぐ `steps` 点延ばす。中心線は細線化で
/// 線の先より短くなるので、先の丸みまで列が届くようにする。
fn extend_ends(
    mut points: Vec<(f32, f32)>,
    free_first: bool,
    free_last: bool,
    steps: i32,
) -> Vec<(f32, f32)> {
    let n = points.len();
    let back = 3.min(n - 1);
    let ahead = |from: (f32, f32), to: (f32, f32)| {
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let len = dx.hypot(dy);
        if len < 1e-6 {
            return Vec::new();
        }
        let (ux, uy) = (dx / len, dy / len);
        (1..=steps)
            .map(|k| (to.0 + ux * k as f32, to.1 + uy * k as f32))
            .collect::<Vec<_>>()
    };
    if free_last {
        let more = ahead(points[n - 1 - back], points[n - 1]);
        points.extend(more);
    }
    if free_first {
        let mut more = ahead(points[back], points[0]);
        more.reverse();
        more.extend(points);
        points = more;
    }
    points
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

/// 列（行）の今の線が、線の幅に比べて太すぎるか（塗りつぶした塊や、隣の線に沿った所）。
fn too_thick(column: &Column, line_width: f32) -> bool {
    (column.orig_hi - column.orig_lo + 1) as f32 > line_width * 2.0 + 2.0
}

/// 列ごとの上端・下端を、整えの強さで理想の帯へ寄せる。
fn adjust_columns(mut columns: Vec<Column>, line_width: f32, strength: f32) -> Vec<Column> {
    let n = columns.len();
    // その所の太さ（前後 2 本の平均）。太すぎる列（交わる線や角の先の線に沿って長く
    // 伸びた列）は数えない。数えると、強さ 50 では交わる所の隣の列が太い帯になる。
    let local: Vec<f32> = (0..n)
        .map(|i| {
            let (lo, hi) = (i.saturating_sub(2), (i + 2).min(n.saturating_sub(1)));
            let runs: Vec<f32> = columns[lo..=hi]
                .iter()
                .filter(|c| !too_thick(c, line_width))
                .map(|c| (c.orig_hi - c.orig_lo + 1) as f32)
                .collect();
            if runs.is_empty() {
                (columns[i].orig_hi - columns[i].orig_lo + 1) as f32
            } else {
                runs.iter().sum::<f32>() / runs.len() as f32
            }
        })
        .collect();
    // 位置の寄せ方：強さ 50 で理想どおり。
    let reach = (strength * 2.0).min(1.0);
    for (column, local) in columns.iter_mut().zip(local) {
        // 太すぎる所（塗りつぶした塊など）は線ではないので触らない。
        if too_thick(column, line_width) {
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
fn join_corners(target: &mut [bool], mask: &Mask, centre_distance: &[f32], at_end: &[bool]) {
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
                    // 線の端のまわりでは、新しく足すより、元からある画素を戻す。
                    let kept = |p: P| index(mask, p).is_some_and(|i| at_end[i] && mask.values[i]);
                    add.push(match (kept(a), kept(b)) {
                        (true, false) => a,
                        (false, true) => b,
                        _ if db < da => b,
                        _ => a,
                    });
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

    fn segment_distance(p: (f32, f32), (a, b): Segment) -> f32 {
        let (vx, vy) = (b.0 - a.0, b.1 - a.1);
        let (wx, wy) = (p.0 - a.0, p.1 - a.1);
        let t = ((wx * vx + wy * vy) / (vx * vx + vy * vy).max(1e-6)).clamp(0.0, 1.0);
        (wx - vx * t).hypot(wy - vy * t)
    }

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
    /// 線分 a–b からの距離が `half` 以内の画素を塗る。
    fn stroke(m: &mut Mask, a: (f32, f32), b: (f32, f32), half: f32) {
        for y in 0..m.height {
            for x in 0..m.width {
                if segment_distance((x as f32, y as f32), (a, b)) <= half {
                    m.values[y * m.width + x] = true;
                }
            }
        }
    }

    /// 2本の線の両方に `pool` 以内の画素（交わる所の墨溜まり）も塗る。
    fn pooled(lines: &[Segment], pool: f32) -> Mask {
        let mut m = Mask::new(48, 48);
        for &(a, b) in lines {
            stroke(&mut m, a, b, 0.8);
        }
        for y in 0..48 {
            for x in 0..48 {
                let q = (x as f32, y as f32);
                let close = lines
                    .iter()
                    .filter(|&&l| segment_distance(q, l) <= pool)
                    .count();
                if close >= 2 {
                    m.values[y * 48 + x] = true;
                }
            }
        }
        m
    }

    /// 交わる所のまわり（半径 `r`）の画素の数。
    fn around(m: &Mask, c: (i32, i32), r: i32) -> usize {
        let mut n = 0;
        for y in c.1 - r..=c.1 + r {
            for x in c.0 - r..=c.0 + r {
                if (x - c.0).pow(2) + (y - c.1).pow(2) <= r * r && m.at(y as isize, x as isize) {
                    n += 1;
                }
            }
        }
        n
    }

    #[test]
    fn ink_pooled_at_a_crossing_is_reduced() {
        let lines = [((4.0, 10.0), (44.0, 30.0)), ((10.0, 44.0), (34.0, 4.0))];
        let m = pooled(&lines, 2.6);
        let clean = pooled(&lines, 0.0);
        let out = apply(&m, &band_tidy(&m, BandOptions::default()));
        // 交点は (≈23.6, ≈19.8)。
        let (before, after, ideal) = (
            around(&m, (24, 20), 4),
            around(&out, (24, 20), 4),
            around(&clean, (24, 20), 4),
        );
        assert!(
            // 余分の半分以上が減る。
            (before - after) * 2 >= before - ideal,
            "before {before}, after {after}, ideal {ideal}\n{}",
            rows(&out).join("\n")
        );
        assert_eq!(components4(&out), 1, "{}", rows(&out).join("\n"));
    }

    #[test]
    fn ink_pooled_at_a_t_junction_is_reduced() {
        let lines = [((4.0, 12.0), (44.0, 12.0)), ((24.0, 12.0), (24.0, 44.0))];
        let m = pooled(&lines, 2.6);
        let clean = pooled(&lines, 0.0);
        let out = apply(&m, &band_tidy(&m, BandOptions::default()));
        let (before, after, ideal) = (
            around(&m, (24, 13), 4),
            around(&out, (24, 13), 4),
            around(&clean, (24, 13), 4),
        );
        assert!(
            // 余分の半分以上が減る。
            (before - after) * 2 >= before - ideal,
            "before {before}, after {after}, ideal {ideal}\n{}",
            rows(&out).join("\n")
        );
        assert_eq!(components4(&out), 1, "{}", rows(&out).join("\n"));
    }

    #[test]
    fn a_separate_line_next_to_a_junction_is_kept() {
        // T 字の墨溜まりのすぐ上を、1画素あけて通る別の線（つながっていない）は消さない。
        let lines = [((4.0, 12.0), (44.0, 12.0)), ((24.0, 12.0), (24.0, 44.0))];
        let mut m = pooled(&lines, 2.6);
        for y in 0..10 {
            for x in 0..48 {
                m.values[y * 48 + x] = false;
            }
        }
        for x in 4..44 {
            m.values[8 * 48 + x] = true;
        }
        let out = apply(&m, &band_tidy(&m, BandOptions::default()));
        let kept = (4..44).filter(|&x| out.values[8 * 48 + x]).count();
        assert_eq!(kept, 40, "{}", rows(&out).join("\n"));
    }

    #[test]
    fn lines_pass_straight_through_a_crossing_at_full_strength() {
        // 強さ 100 では、交点のまわりの画素がどれも元の2本の直線の帯の上にあり、
        // 交点の手前と先で線がずれない。
        for lines in [
            [((4.0, 30.0), (44.0, 10.0)), ((4.0, 4.0), (40.0, 40.0))],
            [((4.0, 10.0), (44.0, 30.0)), ((10.0, 44.0), (34.0, 4.0))],
        ] {
            let m = pooled(&lines, 2.6);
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
            for y in 0..48 {
                for x in 0..48 {
                    if !out.values[y * 48 + x] {
                        continue;
                    }
                    let q = (x as f32, y as f32);
                    // 縦（急な線は横）に数えた、直線からの距離。
                    let off = lines
                        .iter()
                        .map(|&(a, b)| {
                            let (dx, dy) = ((b.0 - a.0).abs(), (b.1 - a.1).abs());
                            let len = dx.hypot(dy);
                            segment_distance(q, (a, b)) * len / dx.max(dy)
                        })
                        .fold(f32::INFINITY, f32::min);
                    assert!(off <= 1.1, "({x},{y}) {off}\n{}", rows(&out).join("\n"));
                }
            }
            assert_eq!(components4(&out), 1, "{}", rows(&out).join("\n"));
        }
    }

    #[test]
    fn the_stem_of_a_y_junction_keeps_one_thickness() {
        // Y 字の縦の線の太さが、分岐の近くと先とで変わらない（斜めの線の列が縦の線に
        // 沿って伸びても、縦の線を太いまま残さない）。
        let lines = [
            ((6.0, 6.0), (24.0, 26.0)),
            ((42.0, 8.0), (24.0, 26.0)),
            ((24.0, 26.0), (24.0, 44.0)),
        ];
        // 元の線は 3px。
        let mut m = pooled(&lines, 2.6);
        for &(a, b) in &lines {
            stroke(&mut m, a, b, 1.0);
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
        let counts: Vec<usize> = (28..=38)
            .map(|y| (0..48).filter(|&x| out.values[y * 48 + x]).count())
            .collect();
        assert!(
            counts.iter().all(|&c| c == counts[0]),
            "{counts:?}\n{}",
            rows(&out).join("\n")
        );
        assert_eq!(components4(&out), 1, "{}", rows(&out).join("\n"));
    }

    #[test]
    fn line_ends_are_thinned_but_not_thickened() {
        // 3px の線（左端はまっすぐ切れ、右端は 1px へ細くなる入り抜き）を、強さ 100・幅 1.5 で
        // 整える。端まで線の幅にそろい、入り抜きは太くならず、線は短くならない。
        let mut m = Mask::new(60, 20);
        for x in 5..55 {
            let rows: &[usize] = if x < 46 { &[9, 10, 11] } else { &[10] };
            for &y in rows {
                m.values[y * 60 + x] = true;
            }
        }
        let (add, remove) = band_tidy(
            &m,
            BandOptions {
                width: 1.5,
                strength: 100,
            },
        );
        let out = apply(&m, &(add.clone(), remove));
        for x in 5..55 {
            let column = (0..20).filter(|&y| out.values[y * 60 + x]).count();
            assert!(
                (1..=2).contains(&column),
                "x {x}: {column}\n{}",
                rows(&out).join("\n")
            );
        }
        assert!((46..55).all(|x| !add.values[9 * 60 + x] && !add.values[11 * 60 + x]));
        assert_eq!(components4(&out), 1, "{}", rows(&out).join("\n"));
    }

    #[test]
    fn a_curve_crossed_at_a_shallow_angle_is_not_cut() {
        // 1px の楕円の輪郭を、まっすぐな線が浅い角度で横切る（変形で描き直した線など）。
        // 交点を直線で描き直しても、曲がった輪郭が切れない。
        let (w, h) = (90usize, 90usize);
        for (lean, a, b) in [
            (0.0f32, (8.0f32, 84.0f32), (40.0f32, 60.0f32)),
            (0.4, (10.0, 70.0), (44.0, 58.0)),
            (-0.3, (6.0, 60.0), (40.0, 74.0)),
        ] {
            let mut m = Mask::new(w, h);
            let mut put = |x: f32, y: f32, last: &mut Option<(i32, i32)>| {
                let p = (x.round() as i32, y.round() as i32);
                if let Some(q) = *last {
                    if q.0 != p.0 && q.1 != p.1 {
                        m.set(q.1 as isize, p.0 as isize);
                    }
                }
                m.set(p.1 as isize, p.0 as isize);
                *last = Some(p);
            };
            let mut last = None;
            for i in 0..=2000 {
                let t = i as f32 / 2000.0 * std::f32::consts::TAU;
                let (cx, cy) = (30.0 * t.cos(), 35.0 * t.sin());
                let (x, y) = (
                    cx * lean.cos() - cy * lean.sin(),
                    cx * lean.sin() + cy * lean.cos(),
                );
                put(45.0 + x, 45.0 + y, &mut last);
            }
            let mut last = None;
            for i in 0..=400 {
                let t = i as f32 / 400.0;
                put(a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t, &mut last);
            }
            for strength in [50u8, 100] {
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
                assert_eq!(
                    components4(&out),
                    1,
                    "{lean} {strength}\n{}",
                    rows(&out).join("\n")
                );
                // 輪郭の内と外は、上下左右でつながらない（塗りが漏れない）。
                let mut outside = vec![false; w * h];
                let mut stack = vec![0usize];
                outside[0] = true;
                while let Some(i) = stack.pop() {
                    let (x, y) = (i % w, i / w);
                    let mut next = Vec::new();
                    if x > 0 {
                        next.push(i - 1);
                    }
                    if x + 1 < w {
                        next.push(i + 1);
                    }
                    if y > 0 {
                        next.push(i - w);
                    }
                    if y + 1 < h {
                        next.push(i + w);
                    }
                    for j in next {
                        if !out.values[j] && !outside[j] {
                            outside[j] = true;
                            stack.push(j);
                        }
                    }
                }
                assert!(
                    !outside[45 * w + 45],
                    "{lean} {strength}\n{}",
                    rows(&out).join("\n")
                );
            }
        }
    }

    #[test]
    fn a_short_line_between_two_lines_gets_no_lump_at_half_strength() {
        // 指の関節の線（指の両側の輪郭のあいだの短い横線）。強さ 50 でも、T 字の所に
        // 太い塊を描き足さない（横線の先の輪郭に沿った長い列を、横線の太さに数えない）。
        let art = [
            "......................................",
            "......................................",
            "................#######...............",
            "...............##.....##..............",
            "..............##.......##.............",
            ".............##.........##............",
            "............##...........##.......####",
            "............#.............#......##...",
            "............#.............#.....##....",
            "............#.............#....##.....",
            "............#.............#...##......",
            "............#.............#...#.......",
            "#####.......#.............#...#.......",
            "....##......#.............#...#.......",
            ".....##.....#.............#...#.......",
            "......##....#.............#...#.......",
            ".......##...#.............#...#.......",
            "........#...#.............#...#.......",
            "........#...#.............#...#.......",
            "........#...#.............#...#.......",
            "........#...#.............#...#.......",
            "........#...#.............#...#.......",
            "........#...#.............#...#.......",
            "........#...#.............#...#.......",
            "........#...#.............#...#.......",
            "........#...#.............#...#.......",
            "........#...#.............#...#.......",
            "........#...#.............#...#.......",
            "........#...###############...#.......",
            "........#...#.............#...#.......",
            "........#...#.............#...#.......",
            "........#...#.............#...#.......",
            "........#...#.............#...########",
            "........#...#.............#...#.......",
            "........#...#.............#...#.......",
            "........#...#.............#...#.......",
            "........#...#.............#...#.......",
            "........#...#.............#...#.......",
            "#########...#.............#...#.......",
            "........#...#.............#...#.......",
            "........#...#.............#...#.......",
            "........#...#.............#...#.......",
            "........#...#.............#...#.......",
            "........#...#.............#...#.......",
            "........#...#.............#...#.......",
            "........##.##.............##.##.......",
            ".........###...............###........",
            "..........#.................#.........",
            "......................................",
            "......................................",
        ];
        let (w, h) = (art[0].len(), art.len());
        let m = Mask::from_values(
            w,
            h,
            art.iter()
                .flat_map(|r| r.chars().map(|c| c == '#'))
                .collect(),
        );
        let options = BandOptions {
            width: 1.5,
            strength: 50,
        };
        let (add, remove) = band_tidy(&m, options);
        // 横線（28 行目）の両端の T 字のまわり 4 画素に、足した画素が無い。
        let lumps = (0..w * h)
            .filter(|&i| add.values[i])
            .filter(|&i| {
                let (x, y) = ((i % w) as i32, (i / w) as i32);
                (y - 28).abs() <= 4 && ((x - 12).abs() <= 4 || (x - 26).abs() <= 4)
            })
            .count();
        assert_eq!(
            lumps,
            0,
            "{}",
            rows(&apply(&m, &(add.clone(), remove))).join("\n")
        );
    }

    #[test]
    fn nothing_is_added_outside_a_frame_at_half_strength() {
        // 1画素の枠の角で、角の先の線に沿った長い列を太さに数えると、強さ 50 で
        // 枠の外に線のかけらが出る。
        const S: usize = 100;
        let mut m = Mask::new(S, S);
        for k in 4..=95 {
            for (x, y) in [(k, 4), (k, 95), (4, k), (95, k)] {
                m.values[y * S + x] = true;
            }
        }
        let (add, _) = band_tidy(
            &m,
            BandOptions {
                width: 1.5,
                strength: 50,
            },
        );
        let outside: Vec<(usize, usize)> = (0..S * S)
            .filter(|&i| add.values[i])
            .map(|i| (i % S, i / S))
            .filter(|&(x, y)| !(4..=95).contains(&x) || !(4..=95).contains(&y))
            .collect();
        assert!(outside.is_empty(), "{outside:?}");
    }

    #[test]
    fn the_flat_top_of_a_curved_outline_is_not_cut_at_a_junction() {
        // 頭のてっぺん（曲がった輪郭の平らな所）に髪の筋が T 字で当たる。輪郭の両側は
        // 交点で向かい合って見えるが、1 本の直線ではない。交点のまわりで平らな所を
        // 斜めに削ったり、1 段下げたりしない（てっぺんの 4 行目より上に画素を足さず、
        // 4 行目の画素を消さない）。
        let art = [
            "..............................................................",
            "..............................................................",
            "..............................................................",
            "..............................................................",
            ".......................###############........................",
            "..................######.............######...................",
            "...............####....#.............#....####................",
            "............####.......#.............#.......####.............",
            "..........###..........#.............#..........###...........",
            "........###............#.............##...........###.........",
            "......###..............#..............#.............###.......",
            "....###.#..............#..............#..............####.....",
            "...##...#..............#..............#..............#..##....",
            "..##....#..............#..............#..............#...##...",
            "###.....#..............#..............#..............##...###.",
            "#......##..............#..............#...............#.....##",
            ".......#...............#..............##..............#......#",
            ".......#...............#...............#..............#.......",
            ".......#...............#...............#..............##......",
            ".......#...............#...............#...............#......",
            ".......#...............#...............#...............#......",
            ".......#...............#...............##..............##.....",
            ".......#...............#................#...............#.....",
            ".......#...............#................#...............#.....",
            ".......#...............#................#...............##....",
            "......##...............#................#................#....",
            "......#................#................##...............##...",
            "......#................#.................#................#...",
            "......#................#.................#................#...",
            "......#...............##.................#................##..",
            ".....##...............#..................##................#..",
            ".....#................#...................#................##.",
            ".....#................#...................#.................#.",
            ".....#................#..................###................##",
        ];
        let (w, h) = (art[0].len(), art.len());
        let m = Mask::from_values(
            w,
            h,
            art.iter()
                .flat_map(|r| r.chars().map(|c| c == '#'))
                .collect(),
        );
        for strength in [25u8, 50, 75, 100] {
            let (add, remove) = band_tidy(
                &m,
                BandOptions {
                    width: 1.5,
                    strength,
                },
            );
            let out = apply(&m, &(add.clone(), remove.clone()));
            for x in 23..38 {
                assert!(
                    out.values[4 * w + x],
                    "strength {strength} x {x}\n{}",
                    rows(&out).join("\n")
                );
                for y in 0..4 {
                    assert!(
                        !out.values[y * w + x],
                        "strength {strength} x {x} y {y}\n{}",
                        rows(&out).join("\n")
                    );
                }
            }
        }
    }

    #[test]
    fn finger_joints_beside_narrow_gaps_are_left_clean() {
        // 指の関節の線（元の絵をメッシュで変形したものから切り取り）。関節の線が指の
        // 輪郭に T 字で当たり、輪郭のすぐ隣には隣の指との 1〜2 画素の隙間がある。
        // 墨溜まりのない分岐なので、関節の線を Λ 字に曲げたり、隙間を埋めたりしない。
        let art = [
            "..................................................",
            "..................................................",
            "..................................................",
            "..................................................",
            "..................................................",
            "..................................................",
            "...............................#..................",
            "............................#######...............",
            "...........................##.....##..............",
            ".........................###.......##.........####",
            ".........................#..........#.......###..#",
            "........................##..........##....###.....",
            "........................#............#...##.......",
            "........................#...........##...#........",
            "........................#...........#...##........",
            ".......................##...........#...#.........",
            "..........#######......#............#..##.........",
            ".........##.....###....#............#..#..........",
            "........##........#....#............#..#..........",
            ".......##.........##...#...........##..#..........",
            ".......#...........#...#...........#...#..........",
            ".......#...........#...#...........#...#..........",
            "......##...........#..##...........#..##..........",
            "......#............#..#............#..#...........",
            "......#............#..#...........##..#...........",
            "......#...........##..#...........#...#...........",
            "......#...........#...#...........#...#...........",
            ".....##...........#...#...........#...#..........#",
            ".....#............#..##..##########..##..........#",
            ".....#...........##..#####.......##..#...........#",
            ".....#...........#...#...........#...#...........#",
            ".....#...........#...#...........#...#############",
            "....##..........##..##...........#..##...........#",
            "....#...........#...#...........##..#...........##",
            "....#...........#..##...........#...#...........#.",
            "...##..........##..#............#..##...........#.",
            "...#...........#...#...........##..#............#.",
            "...#........####..##...........#...#............#.",
            "..###########..#..#............#...#...........##.",
            ".##............#..#............#..##...........#..",
            ".#............##.##............#..#............##.",
            ".#............#..#............##.##.............#.",
            "##............#.##.............#.#..............##",
            "#.............#.#..............###...............#",
            "#.............###.................................",
            "..................................................",
        ];
        let (w, h) = (art[0].len(), art.len());
        let m = Mask::from_values(
            w,
            h,
            art.iter()
                .flat_map(|r| r.chars().map(|c| c == '#'))
                .collect(),
        );
        let background = |m: &Mask| {
            let empty = Mask::from_values(w, h, m.values.iter().map(|&v| !v).collect());
            components4(&empty)
        };
        for strength in [50u8, 100] {
            let (add, remove) = band_tidy(
                &m,
                BandOptions {
                    width: 1.5,
                    strength,
                },
            );
            let out = apply(&m, &(add.clone(), remove));
            assert_eq!(
                background(&out),
                background(&m),
                "strength {strength}\n{}",
                rows(&out).join("\n")
            );
            // 関節の線（28 行目）の上、指の輪郭から離れた所に画素を足さない（Λ 字にしない）。
            for y in 24..28 {
                for x in 25..34 {
                    assert!(
                        !add.values[y * w + x],
                        "strength {strength} x {x} y {y}\n{}",
                        rows(&out).join("\n")
                    );
                }
            }
        }
    }
}
