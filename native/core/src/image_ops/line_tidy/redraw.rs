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
//! 3. 交差・分岐のまわりは中心線が曲がり、墨溜まりで太さも測れないので、交点の手前で
//!    切り、外の線から当てはめた直線で交点まで描く（[`straighten_junctions`]）。
//! 4. 写した先で、中心線を帯として描く（帯の数え方は #111 の理想の帯と同じ）。最後に、
//!    角だけで接する所へ1画素足して上下左右でつなぐ（塗りが漏れない）。
//!
//! 塗りつぶした塊のように中心線で表せない線のかたまりは、[`Strokes::rest`] として画素の
//! まま残す（呼び出し側がこれまでどおり画素で変形する）。

use super::band::{
    fill_holes, fit_line, prune, slim_keeping_ends, smooth_points, split_at_corners,
    thin_keeping_ends, trace, P,
};
use super::Mask;
use std::collections::{HashMap, HashSet};

/// 中心線の1本（なめらかにした点と、点ごとの線の太さ）。
#[derive(Clone, Debug)]
struct Stroke {
    points: Vec<(f32, f32)>,
    widths: Vec<f32>,
    /// 点ごとの線の色（呼び出し側が決めた番号）。中心線が決まってから付ける。
    colours: Vec<u16>,
    /// 交点の外から別の線に当たるまで延ばした線。当たった線と重なる画素は取らない
    /// （色トレス線の先が、黒い線の画素を取って黒い線を細くしない）。
    minor: bool,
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
        self.draw_by_colour(map, width, height).0
    }

    /// [`Strokes::draw`] と同じに描き、描いた画素ごとに線の色（[`strokes_by_colour`] に
    /// 渡した番号）も返す。色の違う線が接する所は、中心線に近い方の色にする。
    pub fn draw_by_colour(
        &self,
        map: impl Fn(f64, f64) -> Option<(f64, f64)>,
        width: usize,
        height: usize,
    ) -> (Mask, Vec<u16>) {
        let mut out = Mask::new(width, height);
        let mut centre_distance = vec![f32::INFINITY; width * height];
        let mut owner = vec![0u16; width * height];
        let mut by_minor = vec![false; width * height];
        let mut stroke_at = vec![u32::MAX; width * height];
        let mut ends = vec![[(f32::NAN, f32::NAN); 2]; self.strokes.len()];
        let mut paths: Vec<Vec<(f32, f32)>> = vec![Vec::new(); self.strokes.len()];
        for (id, stroke) in self.strokes.iter().enumerate() {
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
                if let (Some(&a), Some(&b)) = (points.first(), points.last()) {
                    ends[id] = [a, b];
                }
                let widths = shrunk_widths(stroke, &points, &map);
                paths[id] = points.clone();
                draw_band(
                    &points,
                    &widths,
                    &stroke.colours,
                    &mut out,
                    &mut centre_distance,
                    &mut owner,
                    (stroke.minor, id as u32, &mut by_minor, &mut stroke_at),
                );
            }
        }
        join_corners(
            &mut out,
            &centre_distance,
            &mut owner,
            (&stroke_at, &ends, &paths),
        );
        (out, owner)
    }
}

/// 縮める変形では、線の幅も線を横切る向きの縮み方に合わせて細くする（瞳のような
/// 太い点が、元の太さのまま白目を潰さないように）。1 画素を超える分だけを縮める。
/// 広げる変形では元の太さのままにする。
fn shrunk_widths(
    stroke: &Stroke,
    mapped: &[(f32, f32)],
    map: &impl Fn(f64, f64) -> Option<(f64, f64)>,
) -> Vec<f32> {
    let n = stroke.points.len();
    (0..n)
        .map(|i| {
            let w = stroke.widths[i];
            let (a, b) = (
                stroke.points[i.saturating_sub(1)],
                stroke.points[(i + 1).min(n - 1)],
            );
            let (tx, ty) = (b.0 - a.0, b.1 - a.1);
            let length = tx.hypot(ty);
            // 点だけの線は、横と縦の縮み方の小さい方に合わせる。
            let normals: Vec<(f32, f32)> = if length > 0.0 {
                vec![(-ty / length, tx / length)]
            } else {
                vec![(1.0, 0.0), (0.0, 1.0)]
            };
            let p = stroke.points[i];
            let scale = normals
                .iter()
                .filter_map(|&(nx, ny)| {
                    let q = map(f64::from(p.0 + nx), f64::from(p.1 + ny))?;
                    let d = (q.0 as f32 - mapped[i].0).hypot(q.1 as f32 - mapped[i].1);
                    d.is_finite().then_some(d)
                })
                .fold(f32::INFINITY, f32::min);
            // 1 画素を超える分だけを縮める。細い線は 1 画素より細くできないので、そのまま
            // 掛けると太い線との差が消える（太・中・細の線がみな 1 画素になる）。
            if scale < 1.0 && w > 1.0 {
                1.0 + (w - 1.0) * scale
            } else {
                w
            }
        })
        .collect()
}

/// 線のマスクを中心線に分ける（1色の線）。
pub fn strokes(mask: &Mask) -> Strokes {
    strokes_by_colour(mask, &vec![0; mask.width * mask.height])
}

/// 色の違う線をまとめて中心線に分ける。`colour` は画素ごとの線の色の番号（線の画素の所だけ
/// 見る）。色ごとに分けて取ると、色の違う線が接する所（黒い線の上に引いた色トレス線など）で
/// どちらの線も途切れて見え、短い区間が消えてしまう。そこで、線の形はすべての色をまとめて
/// 取り、点ごとに、いちばん近い元の線の画素の色を付ける。
pub fn strokes_by_colour(mask: &Mask, colour: &[u16]) -> Strokes {
    let (width, height) = (mask.width, mask.height);
    let full = fill_holes(mask, 2);
    // ベタ（線より太い塊）：縦横 7px の正方形が収まる所を広げ戻したもの。画素のまま変形し、
    // 中心線は残りの線の部分だけで取る（ベタにつながった線も描き直せる）。
    let blob = square(&square(&full, BLOB_RADIUS, false), BLOB_RADIUS, true);
    let base = full.zip(&blob, |line, blob| line && !blob);
    let near_blob = |(x, y): P| {
        (-1..=1).any(|dy| (-1..=1).any(|dx| blob.at((y + dy) as isize, (x + dx) as isize)))
    };
    let skeleton = slim_keeping_ends(prune(thin_keeping_ends(&base), 4));
    let paths = trace(&skeleton);
    let degree = |(x, y): P| {
        (-1..=1)
            .flat_map(|dy| (-1..=1).map(move |dx| (dx, dy)))
            .filter(|&(dx, dy)| {
                (dx, dy) != (0, 0) && skeleton.at((y + dy) as isize, (x + dx) as isize)
            })
            .count()
    };
    let mut pieces: Vec<Piece> = Vec::new();
    for path in &paths {
        for piece in split_at_corners(&path.points, path.closed) {
            if piece.len() < 2 {
                continue;
            }
            let (first, last) = (piece[0], *piece.last().unwrap());
            let kind = |p: P, at_path_end: bool| {
                if path.closed || !at_path_end {
                    return End::Plain;
                }
                match degree(p) {
                    // ベタにつながる端は、ベタの中まで少し延ばして、変形したあとも離れない。
                    0 | 1 if near_blob(p) => End::Free(1.5),
                    0 | 1 => End::Free(0.0),
                    2 => End::Plain,
                    _ => End::Node(p),
                }
            };
            let ends = [
                kind(first, first == path.points[0]),
                kind(last, last == *path.points.last().unwrap()),
            ];
            let points = smooth_points(&piece);
            let colours = colours_along(&points, mask, colour);
            let widths = measure(&base, &points, colour, &colours);
            pieces.push(Piece {
                anchor: first,
                stroke: Stroke {
                    points,
                    widths,
                    colours,
                    minor: false,
                },
                ends,
            });
        }
    }
    let remeasure = |points: &[(f32, f32)], colours: &[u16]| {
        let points = recentre(&base, points, colour, colours);
        let widths = measure(&base, &points, colour, colours);
        (points, widths)
    };
    let (candidates, crowded) = straighten_junctions(pieces, &skeleton, &degree, &remeasure);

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
    // 線の集まりすぎた分岐を含むかたまりは、画素のまま変形する。
    let mut tangled = vec![false; sizes.len()];
    for (x, y) in crowded {
        if let Some(c) = component[y as usize * width + x as usize] {
            tangled[c] = true;
        }
    }
    for (c, strokes) in own.iter().enumerate() {
        if strokes.is_empty() || tangled[c] {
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
        // 階段の角を、元と反対の側に足した画素（上下のどちらかと左右のどちらかが元の線）。
        // 45° の線では角の側が決まらないので、はみ出しとは数えない。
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

/// 中心線の点ごとに、いちばん近い元の線の画素（3px まで）の色。見つからない点は前の点の色。
fn colours_along(points: &[(f32, f32)], mask: &Mask, colour: &[u16]) -> Vec<u16> {
    const REACH: i32 = 3;
    let mut last = None;
    let mut out: Vec<Option<u16>> = points
        .iter()
        .map(|&(x, y)| {
            let (cx, cy) = (x.round() as i32, y.round() as i32);
            let mut best: Option<(f32, u16)> = None;
            for dy in -REACH..=REACH {
                for dx in -REACH..=REACH {
                    let (px, py) = (cx + dx, cy + dy);
                    if !mask.at(py as isize, px as isize) {
                        continue;
                    }
                    let d = (px as f32 - x).hypot(py as f32 - y);
                    if best.is_none_or(|(b, _)| d < b) {
                        best = Some((d, colour[py as usize * mask.width + px as usize]));
                    }
                }
            }
            let found = best.map(|(_, c)| c);
            if found.is_some() {
                last = found;
            }
            found.or(last)
        })
        .collect();
    // 始めの方で見つからなかった点は、最初に見つかった色。
    let first = out.iter().flatten().next().copied().unwrap_or(0);
    let nearest: Vec<u16> = out.iter_mut().map(|c| c.unwrap_or(first)).collect();
    // 前後 3 点でいちばん多い色にする。色の違う線が交わる所では、交わる画素が上に引いた線の
    // 色になっているので、そこを通る線の点だけ別の色になり、変形すると線の先から飛び出して
    // 見える。
    const WINDOW: usize = 3;
    (0..nearest.len())
        .map(|i| {
            let around = &nearest[i.saturating_sub(WINDOW)..(i + WINDOW + 1).min(nearest.len())];
            let mut best = (nearest[i], 0usize);
            for &c in around {
                let n = around.iter().filter(|&&d| d == c).count();
                if n > best.1 || (n == best.1 && c == nearest[i]) {
                    best = (c, n);
                }
            }
            best.0
        })
        .collect()
}

/// 中心線の区間の端の種類。
#[derive(Clone, Copy, Debug)]
enum End {
    /// 線の端（入り抜き）。値は、さらに延ばす長さ（ベタにつながる端）。
    Free(f32),
    /// 分岐・交差の点（中心線の画素）。
    Node(P),
    /// 鋭い角で区切った所・閉じた線。
    Plain,
}

/// なめらかにした中心線の区間。
struct Piece {
    /// かたまりを見分けるための、中心線の画素。
    anchor: P,
    stroke: Stroke,
    /// 始めと終わりの端。
    ends: [End; 2],
}

/// 分岐から出ていく線（交点の手前で切った所）。
struct Arm {
    piece: usize,
    /// 区間の始め（偽なら終わり）の端か。
    at_start: bool,
    /// 切った所の点。
    point: (f32, f32),
    /// 切った所から外の数点（直線の当てはめに使う）。
    near: Vec<(f32, f32)>,
    /// 分岐から外へ向かう向き。
    dir: (f32, f32),
    /// 切った所の線の色。交点まで描き足す線もこの色にする。
    colour: u16,
    width: f32,
    /// 切り取った中心線の点と、そこで測った太さ（交点まで続く線の太さを保つのに使う）。
    cut: Vec<((f32, f32), f32)>,
    /// 切らずに残した短い線（2 つの分岐をつなぐ首の線など）の端か。
    short: bool,
}

/// 点の列。
type Line = Vec<(f32, f32)>;

/// 点の列と点ごとの色から、置き直した点と太さを返す（[`straighten_junctions`] が使う）。
type Remeasure<'a> = dyn Fn(&[(f32, f32)], &[u16]) -> (Line, Vec<f32>) + 'a;

/// 交差・分岐のまわりを直線で描き直す。
///
/// 細線化した中心線は、交点のまわりで曲がったりずれたりし、交点の墨溜まりで太さも
/// 測れない。そこで、近い分岐点をひとまとめにして、そのまわり（線の太さ＋4px）の中心線を
/// 切り、外の線から当てはめた直線で交点まで描く（線整え #111 の分岐と同じ考え方）。
/// 向かい合う線（交点の両側の同じ線）は 1 本のゆるい曲線（まっすぐなら直線）として
/// 当てはめ、交点の手前と先で線がずれず、円のように曲がった線は曲がったままつなぐ。向かいの無い線は、ほかの直線との交点（無ければ、出ていく線が
/// いちばん集まる点）まで延ばす。
fn straighten_junctions(
    mut pieces: Vec<Piece>,
    skeleton: &Mask,
    degree: &dyn Fn(P) -> usize,
    remeasure: &Remeasure<'_>,
) -> (Vec<(P, Stroke)>, Vec<P>) {
    const GATHER: i32 = 6;
    const NEAR: usize = 12;
    const CROWDED: usize = 6;
    let mut crowded: Vec<P> = Vec::new();
    // 分岐点を、近いものどうしひとまとめにする（升目で近くだけを見る）。
    let mut nodes: Vec<P> = Vec::new();
    for y in 0..skeleton.height as i32 {
        for x in 0..skeleton.width as i32 {
            if skeleton.at(y as isize, x as isize) && degree((x, y)) >= 3 {
                nodes.push((x, y));
            }
        }
    }
    let mut group: Vec<usize> = (0..nodes.len()).collect();
    fn root(group: &mut [usize], mut i: usize) -> usize {
        while group[i] != i {
            group[i] = group[group[i]];
            i = group[i];
        }
        i
    }
    // 中心線をたどって GATHER 画素以内にある分岐点どうしをまとめる。まっすぐな距離で
    // まとめると、細いすき間（指のあいだなど）をはさんだ別の線の分岐までひとつになり、
    // すき間をまたいで線がつながってしまう。
    let index_of: HashMap<P, usize> = nodes.iter().enumerate().map(|(i, &p)| (p, i)).collect();
    for (i, &start) in nodes.iter().enumerate() {
        let mut seen: HashMap<P, i32> = HashMap::from([(start, 0)]);
        let mut queue = std::collections::VecDeque::from([start]);
        while let Some((x, y)) = queue.pop_front() {
            let depth = seen[&(x, y)];
            if depth >= GATHER {
                continue;
            }
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let q = (x + dx, y + dy);
                    if (dx, dy) == (0, 0)
                        || !skeleton.at(q.1 as isize, q.0 as isize)
                        || seen.contains_key(&q)
                    {
                        continue;
                    }
                    seen.insert(q, depth + 1);
                    queue.push_back(q);
                    if let Some(&j) = index_of.get(&q) {
                        let (a, b) = (root(&mut group, i), root(&mut group, j));
                        group[a] = b;
                    }
                }
            }
        }
    }
    let mut cluster_of: HashMap<P, usize> = HashMap::new();
    let mut members: HashMap<usize, Vec<P>> = HashMap::new();
    for (i, &p) in nodes.iter().enumerate() {
        let r = root(&mut group, i);
        cluster_of.insert(p, r);
        members.entry(r).or_default().push(p);
    }
    let centre_of = |c: usize| {
        let list = &members[&c];
        let n = list.len() as f32;
        (
            list.iter().map(|p| p.0 as f32).sum::<f32>() / n,
            list.iter().map(|p| p.1 as f32).sum::<f32>() / n,
        )
    };

    // 分岐のまわりの中心線を切る。
    let mut arms: HashMap<usize, Vec<Arm>> = HashMap::new();
    let mut keep = vec![true; pieces.len()];
    // 2 つの分岐をつなぐ線のうち、色が混じったもの（分岐の番号の組）。
    let mut mixed: Vec<(usize, [usize; 2])> = Vec::new();
    for (index, piece) in pieces.iter_mut().enumerate() {
        let mut sorted = piece.stroke.widths.clone();
        sorted.sort_by(f32::total_cmp);
        let radius = 4.0 + sorted[sorted.len() / 2];
        let cut: [Option<usize>; 2] = piece.ends.map(|end| match end {
            End::Node(p) => cluster_of.get(&p).copied(),
            _ => None,
        });
        let inside = |q: (f32, f32), c: usize| {
            let m = centre_of(c);
            (q.0 - m.0).hypot(q.1 - m.1) < radius
        };
        let n = piece.stroke.points.len();
        let mut lo = 0;
        if let Some(c) = cut[0] {
            while lo < n && inside(piece.stroke.points[lo], c) {
                lo += 1;
            }
        }
        let mut hi = n;
        if let Some(c) = cut[1] {
            while hi > lo && inside(piece.stroke.points[hi - 1], c) {
                hi -= 1;
            }
        }
        let removed: [Vec<((f32, f32), f32)>; 2] = [
            (0..lo)
                .map(|k| (piece.stroke.points[k], piece.stroke.widths[k]))
                .collect(),
            (hi..n)
                .map(|k| (piece.stroke.points[k], piece.stroke.widths[k]))
                .collect(),
        ];
        if hi < lo + 2 {
            // 切ると残らない短い区間。同じかたまりの分岐のあいだ（X 字の交差の真ん中など）
            // なら捨てる。別々の分岐をつなぐ線（あごと襟をつなぐ首の線など）や、分岐から
            // 出る短い線は、切らずにそのまま残す（捨てると線が消える）。
            if cut[0].is_some() && cut[0] == cut[1] {
                keep[index] = false;
                continue;
            }
            // 残す短い線も、分岐に集まる線に加える（切らずに、端から向きを測る）。加えないと、
            // 分岐の向こう側の同じ線と組にならず、ほかの線（輪郭に当たる色トレス線など）が
            // この線をまたいで描かれる。
            let n = piece.stroke.points.len();
            if let [Some(a), Some(b)] = cut {
                if piece
                    .stroke
                    .colours
                    .iter()
                    .any(|&c| c != piece.stroke.colours[0])
                {
                    mixed.push((index, [a, b]));
                }
            }
            for (side, c) in cut.iter().enumerate() {
                let Some(c) = *c else { continue };
                let at_start = side == 0;
                let near: Vec<(f32, f32)> = if at_start {
                    piece.stroke.points.clone()
                } else {
                    piece.stroke.points.iter().rev().copied().collect()
                };
                let point = near[0];
                let (_, mut dir) = fit_line(&near);
                let far = near[near.len() - 1];
                if (far.0 - point.0) * dir.0 + (far.1 - point.1) * dir.1 < 0.0 {
                    dir = (-dir.0, -dir.1);
                }
                let width = piece.stroke.widths.iter().sum::<f32>() / n as f32;
                let colour = if at_start {
                    piece.stroke.colours[0]
                } else {
                    piece.stroke.colours[n - 1]
                };
                arms.entry(c).or_default().push(Arm {
                    cut: Vec::new(),
                    short: true,
                    colour,
                    piece: index,
                    at_start,
                    point,
                    near,
                    dir,
                    width,
                });
            }
            continue;
        }
        piece.stroke.points = piece.stroke.points[lo..hi].to_vec();
        piece.stroke.widths = piece.stroke.widths[lo..hi].to_vec();
        piece.stroke.colours = piece.stroke.colours[lo..hi].to_vec();
        let n = hi - lo;
        if let [Some(a), Some(b)] = cut {
            if piece
                .stroke
                .colours
                .iter()
                .any(|&c| c != piece.stroke.colours[0])
            {
                mixed.push((index, [a, b]));
            }
        }
        for (side, c) in cut.iter().enumerate() {
            let Some(c) = *c else { continue };
            let at_start = side == 0;
            let near: Vec<(f32, f32)> = if at_start {
                piece.stroke.points[..n.min(NEAR)].to_vec()
            } else {
                piece.stroke.points[n.saturating_sub(NEAR)..]
                    .iter()
                    .rev()
                    .copied()
                    .collect()
            };
            let point = near[0];
            // 切り取った中心線のうち、交点の中心から少し離れていて、墨溜まりで太く測れて
            // いない点も、向きを測るのに使う。交点のすぐ先で曲がる短い線（指の関節と指の股の
            // あいだの輪郭など）は、切ったあとに曲がった先しか残らず、向きを測り違える。
            let near: Vec<(f32, f32)> = {
                let own = piece.stroke.widths.clone();
                let mut sorted = own;
                sorted.sort_by(f32::total_cmp);
                let typical = sorted[sorted.len() / 2];
                let centre = centre_of(c);
                let mut cut: Vec<(f32, f32)> = removed[side]
                    .iter()
                    .filter(|&&(q, w)| {
                        w <= typical * 1.5 + 0.5 && (q.0 - centre.0).hypot(q.1 - centre.1) > 1.5
                    })
                    .map(|&(q, _)| q)
                    .collect();
                if !at_start {
                    cut.reverse();
                }
                cut.extend(near);
                cut
            };
            let (_, mut dir) = fit_line(&near);
            let far = near[near.len() - 1];
            if (far.0 - point.0) * dir.0 + (far.1 - point.1) * dir.1 < 0.0 {
                dir = (-dir.0, -dir.1);
            }
            let widths = if at_start {
                &piece.stroke.widths[..n.min(NEAR)]
            } else {
                &piece.stroke.widths[n.saturating_sub(NEAR)..]
            };
            let width = widths.iter().sum::<f32>() / widths.len() as f32;
            let colour = if at_start {
                piece.stroke.colours[0]
            } else {
                piece.stroke.colours[n - 1]
            };
            arms.entry(c).or_default().push(Arm {
                cut: removed[side].clone(),
                short: false,
                colour,
                piece: index,
                at_start,
                point,
                near,
                dir,
                width,
            });
        }
    }

    // 2 つの分岐をつなぐ線の色が混じっていたら、両端の分岐の両方に集まる色（この線のほかの
    // 線で）のうち、この線にある色がひとつなら、その色にする（両端の分岐を通る線の色）。
    // 輪郭に沿って色トレス線の先が重なった所（もみあげ）で、輪郭のその区間が色トレス線の
    // 色にならない。
    for (index, ends) in mixed {
        let around = |c: usize| -> Vec<u16> {
            arms.get(&c)
                .map(|list| {
                    list.iter()
                        .filter(|a| a.piece != index)
                        .map(|a| a.colour)
                        .collect()
                })
                .unwrap_or_default()
        };
        let (first, second) = (around(ends[0]), around(ends[1]));
        let mut shared: Vec<u16> = pieces[index]
            .stroke
            .colours
            .iter()
            .copied()
            .filter(|c| first.contains(c) && second.contains(c))
            .collect();
        shared.sort_unstable();
        shared.dedup();
        if let [only] = shared[..] {
            pieces[index].stroke.colours.fill(only);
            for c in ends {
                for arm in arms.get_mut(&c).into_iter().flatten() {
                    if arm.piece == index {
                        arm.colour = only;
                    }
                }
            }
        }
    }

    let mut out: Vec<(P, Stroke)> = Vec::new();
    let mut clusters: Vec<usize> = arms.keys().copied().collect();
    clusters.sort_unstable();
    for c in clusters {
        let list = &arms[&c];
        let anchor = members[&c][0];
        // 線が 7 本以上集まる分岐は、細かい縞（同心円を横切る線など）で近い分岐が鎖の
        // ようにつながったもの。どの線とどの線が続くかを決められないので描き直さない。
        if list.len() > CROWDED {
            crowded.push(anchor);
            continue;
        }
        // 交点をはさんで続く線を組にする。向きがおおよそ向かい合い（円のように曲がって
        // いれば、外で測った向きは開く）、両側を 1 本のゆるい曲線でなぞれるものを、
        // よく合うものから組にする。
        let mut pairs: Vec<(f32, usize, usize, Curve)> = Vec::new();
        for i in 0..list.len() {
            for j in i + 1..list.len() {
                let dot = list[i].dir.0 * list[j].dir.0 + list[i].dir.1 * list[j].dir.1;
                if dot >= -(70f32.to_radians().cos()) {
                    continue;
                }
                let mut both = list[i].near.clone();
                both.extend(&list[j].near);
                let curve = Curve::fit(&both);
                // 両側の点が、交点をはさんで曲線の別々の側にあること。
                let span = |near: &[(f32, f32)]| {
                    near.iter()
                        .map(|&q| curve.along(q))
                        .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), t| {
                            (lo.min(t), hi.max(t))
                        })
                };
                let (a, b) = (span(&list[i].near), span(&list[j].near));
                if !(a.1 < b.0 || b.1 < a.0) {
                    continue;
                }
                let error = curve.error(&both);
                if error <= PAIR_ERROR {
                    pairs.push((error, i, j, curve));
                }
            }
        }
        // 同じ色の線どうしを先に組にする。輪郭に沿って重なって終わる色トレス線が、輪郭の
        // 向こう側と組になって、輪郭の代わりに描かれないように。
        pairs.sort_by(|a, b| {
            let differs = |p: &(f32, usize, usize, Curve)| list[p.1].colour != list[p.2].colour;
            differs(a).cmp(&differs(b)).then(a.0.total_cmp(&b.0))
        });
        let mut used = vec![false; list.len()];
        let mut lines: Vec<((f32, f32), (f32, f32))> = Vec::new();
        // 組にした線（点の列と、点ごとの線の太さの半分）。
        let mut bridges: Vec<(Line, Vec<f32>)> = Vec::new();
        for (_, i, j, curve) in pairs {
            if used[i] || used[j] {
                continue;
            }
            used[i] = true;
            used[j] = true;
            // ほかの線がみな別の色なら（黒い線に色トレス線が触れているだけなど）、同じ色の
            // 墨溜まりは無いので、切り取った元の中心線と太さのまま通す（眉のように真ん中が
            // 太い線を、交点で細くしない）。切らずに残した短い線（首の線など）は数えない。
            // 短い線は分岐のまわりも元の中心線のままなので、墨溜まりを作らない。数えると、
            // あごや襟の線を当てはめた曲線で描き直し、元の線にない段やへこみが出る。
            let alone = list
                .iter()
                .enumerate()
                .all(|(k, a)| k == i || k == j || a.short || a.colour != list[i].colour)
                && list[i].colour == list[j].colour;
            if alone {
                let outward = |arm: &Arm| -> Vec<((f32, f32), f32)> {
                    let mut cut = arm.cut.clone();
                    if !arm.at_start {
                        cut.reverse();
                    }
                    cut
                };
                let mut path: Vec<((f32, f32), f32)> = vec![(list[i].point, list[i].width)];
                path.extend(outward(&list[i]).into_iter().rev());
                path.extend(outward(&list[j]));
                path.push((list[j].point, list[j].width));
                path.dedup_by(|a, b| (a.0 .0 - b.0 .0).hypot(a.0 .1 - b.0 .1) < 0.5);
                let mut points: Vec<(f32, f32)> = path.iter().map(|p| p.0).collect();
                let mut widths: Vec<f32> = path.iter().map(|p| p.1).collect();
                // 交点で分かれた両側の区間は、短いと端の細い所に引かれて太さを測り違える。
                // 両側の区間とつなぎをひと続きにして測り直す。つなぎの中心線は、触れた
                // 別の色の線に引かれてずれているので、同じ色の画素の真ん中へ置き直す。
                if list[i].piece != list[j].piece && points.len() >= 2 {
                    let oriented = |arm: &Arm, toward: bool| {
                        let stroke = &pieces[arm.piece].stroke;
                        let mut pts: Vec<((f32, f32), u16)> = stroke
                            .points
                            .iter()
                            .copied()
                            .zip(stroke.colours.iter().copied())
                            .collect();
                        // toward: 交点へ向かう順（切った端で終わる）。
                        if arm.at_start == toward {
                            pts.reverse();
                        }
                        pts
                    };
                    let (a, b) = (oriented(&list[i], true), oriented(&list[j], false));
                    let middle = &points[1..points.len() - 1];
                    let full: Vec<(f32, f32)> = a
                        .iter()
                        .map(|p| p.0)
                        .chain(middle.iter().copied())
                        .chain(b.iter().map(|p| p.0))
                        .collect();
                    let colours: Vec<u16> = a
                        .iter()
                        .map(|p| p.1)
                        .chain(middle.iter().map(|_| list[i].colour))
                        .chain(b.iter().map(|p| p.1))
                        .collect();
                    let (centred, measured) = remeasure(&full, &colours);
                    let start = a.len() - 1;
                    widths = measured[start..start + points.len()].to_vec();
                    let end = start + points.len() - 1;
                    let inner = points.len() - 1;
                    points[1..inner].copy_from_slice(&centred[start + 1..end]);
                    let mut wa = measured[..a.len()].to_vec();
                    if list[i].at_start {
                        wa.reverse();
                    }
                    let mut wb = measured[measured.len() - b.len()..].to_vec();
                    if !list[j].at_start {
                        wb.reverse();
                    }
                    pieces[list[i].piece].stroke.widths = wa;
                    pieces[list[j].piece].stroke.widths = wb;
                }
                lines.push((curve.mean, curve.dir));
                bridges.push((points.clone(), widths.iter().map(|w| w / 2.0).collect()));
                out.push((
                    anchor,
                    Stroke {
                        widths,
                        colours: vec![list[i].colour; points.len()],
                        points,
                        minor: false,
                    },
                ));
                continue;
            }
            let (ti, tj) = (curve.along(list[i].point), curve.along(list[j].point));
            // 切った所の点も線の上へ寄せ、つなぎ目で段ができないようにする。
            for (arm, t) in [(&list[i], ti), (&list[j], tj)] {
                let stroke = &mut pieces[arm.piece].stroke;
                let p = curve.at(t);
                if arm.at_start {
                    stroke.points[0] = p;
                } else {
                    *stroke.points.last_mut().unwrap() = p;
                }
            }
            // 交点のあいだは、両側の線から当てはめた曲線（まっすぐな線なら直線）でつなぐ。
            let steps = ((tj - ti).abs().ceil() as usize).max(1);
            let points: Vec<(f32, f32)> = (0..=steps)
                .map(|k| curve.at(ti + (tj - ti) * k as f32 / steps as f32))
                .collect();
            let widths: Vec<f32> = (0..=steps)
                .map(|k| {
                    let f = k as f32 / steps as f32;
                    list[i].width * (1.0 - f) + list[j].width * f
                })
                .collect();
            let colours: Vec<u16> = (0..=steps)
                .map(|k| {
                    if 2 * k <= steps {
                        list[i].colour
                    } else {
                        list[j].colour
                    }
                })
                .collect();
            lines.push((curve.mean, curve.dir));
            bridges.push((points.clone(), widths.iter().map(|w| w / 2.0).collect()));
            out.push((
                anchor,
                Stroke {
                    points,
                    widths,
                    colours,
                    minor: false,
                },
            ));
        }
        // 向かいの無い線は、組にした直線との交点か、出ていく線がいちばん集まる点まで。
        let single: Vec<usize> = (0..list.len()).filter(|&i| !used[i]).collect();
        let meeting = meeting_point(single.iter().map(|&i| (list[i].point, list[i].dir)))
            .unwrap_or_else(|| centre_of(c));
        for i in single {
            let arm = &list[i];
            let inward = (-arm.dir.0, -arm.dir.1);
            let nearest = |hits: &mut dyn Iterator<Item = (f32, f32)>| {
                hits.filter(|&(s, _)| s > 0.0)
                    .fold(None, |best: Option<(f32, f32)>, hit| {
                        Some(best.map_or(hit, |b| if hit.0 < b.0 { hit } else { b }))
                    })
            };
            // 組にした線（曲線）と交わる所。届かなければ、その線の当てはめ直線と交わる所。
            let hit = nearest(&mut bridges.iter().flat_map(|(b, half)| {
                b.windows(2)
                    .zip(half.windows(2))
                    .filter_map(move |(seg, h)| {
                        intersect_segment(arm.point, inward, seg[0], seg[1])
                            .map(|s| (s, h[0].max(h[1])))
                    })
            }))
            .or_else(|| {
                nearest(
                    &mut lines
                        .iter()
                        .zip(&bridges)
                        .filter_map(|(&(m, d), (_, half))| {
                            let half = half.iter().sum::<f32>() / half.len() as f32;
                            intersect(arm.point, inward, m, d).map(|s| (s, half))
                        }),
                )
            });
            // 交わる線の中心ではなく、ふちまで描く。中心まで描くと、交わる線の段の所で
            // その線の画素を取り、交わる線の先へ飛び出して見える（色の違う線で目立つ）。
            // 組にした線とほぼ平行な線（耳の付け根のように曲がって輪郭に入る線など）は、
            // まっすぐ延ばすと交点よりずっと先でしか交わらない。交点までの道のりより大きく
            // 遠いときは、元の分岐点の方へ向けて延ばし、組にした線のふちで止める。
            let centre = centre_of(c);
            let (tx, ty) = (centre.0 - arm.point.0, centre.1 - arm.point.1);
            let to_centre = tx.hypot(ty);
            let reach = to_centre * 1.5 + 2.0;
            let target = match hit {
                Some((s, half)) if s <= reach => {
                    let s = (s - half).max(0.0);
                    (arm.point.0 + inward.0 * s, arm.point.1 + inward.1 * s)
                }
                // 交わる線がない（尖った角で、組にした線がない）ときは、これまでどおり
                // 線どうしの交わる所まで描く。分岐点の中心は角の内側にあり、角が欠ける。
                Some(_) if to_centre > 1e-3 => {
                    let toward = (tx / to_centre, ty / to_centre);
                    let hit = nearest(&mut bridges.iter().flat_map(|(b, half)| {
                        b.windows(2)
                            .zip(half.windows(2))
                            .filter_map(move |(seg, h)| {
                                intersect_segment(arm.point, toward, seg[0], seg[1])
                                    .map(|s| (s, h[0].max(h[1])))
                            })
                    }));
                    let s = match hit {
                        Some((s, half)) if s <= reach => (s - half).max(0.0),
                        _ => to_centre,
                    };
                    (arm.point.0 + toward.0 * s, arm.point.1 + toward.1 * s)
                }
                _ => meeting,
            };
            out.push((
                anchor,
                Stroke {
                    points: vec![arm.point, target],
                    widths: vec![arm.width, arm.width],
                    colours: vec![arm.colour, arm.colour],
                    minor: true,
                },
            ));
        }
    }
    for (piece, keep) in pieces.into_iter().zip(keep) {
        if !keep {
            continue;
        }
        let more = |end: End| match end {
            End::Free(more) => Some(more),
            _ => None,
        };
        let mut stroke = piece.stroke;
        extend(&mut stroke, more(piece.ends[0]), more(piece.ends[1]));
        out.push((piece.anchor, stroke));
    }
    (out, crowded)
}

/// 点 `p` から向き `d` へ進んで、直線（点 `m`・向き `e`）と交わるまでの長さ。平行なら None。
fn intersect(p: (f32, f32), d: (f32, f32), m: (f32, f32), e: (f32, f32)) -> Option<f32> {
    let cross = d.0 * e.1 - d.1 * e.0;
    if cross.abs() < 0.2 {
        return None;
    }
    Some(((m.0 - p.0) * e.1 - (m.1 - p.1) * e.0) / cross)
}

/// 点 `p` から向き `d` へ進んで、線分 a–b と交わるまでの長さ。交わらなければ None。
fn intersect_segment(p: (f32, f32), d: (f32, f32), a: (f32, f32), b: (f32, f32)) -> Option<f32> {
    let e = (b.0 - a.0, b.1 - a.1);
    let cross = d.0 * e.1 - d.1 * e.0;
    if cross.abs() < 1e-6 {
        return None;
    }
    let (wx, wy) = (a.0 - p.0, a.1 - p.1);
    let s = (wx * e.1 - wy * e.0) / cross;
    let u = (wx * d.1 - wy * d.0) / cross;
    (-1e-4..=1.0 + 1e-4).contains(&u).then_some(s)
}

/// 交点の両側の線に当てはめた、ゆるい曲線。当てはめた直線の向きを `t`、それに垂直な
/// 向きを `v` として、`v = a + b·t + c·t²`。円のように曲がった線は交点のまわりでも
/// 曲がったまま、まっすぐな線は直線のままつなぐ。
struct Curve {
    mean: (f32, f32),
    dir: (f32, f32),
    coef: [f32; 3],
}

impl Curve {
    fn fit(points: &[(f32, f32)]) -> Self {
        let (mean, dir) = fit_line(points);
        let mut curve = Self {
            mean,
            dir,
            coef: [0.0; 3],
        };
        // 最小 2 乗（正規方程式）。t の広がりで割って桁をそろえる。
        let tv: Vec<(f32, f32)> = points.iter().map(|&q| curve.local(q)).collect();
        let scale = tv.iter().map(|&(t, _)| t.abs()).fold(1.0f32, f32::max);
        let mut m = [[0.0f64; 4]; 3];
        for &(t, v) in &tv {
            let u = f64::from(t / scale);
            let basis = [1.0, u, u * u];
            for r in 0..3 {
                for c in 0..3 {
                    m[r][c] += basis[r] * basis[c];
                }
                m[r][3] += basis[r] * f64::from(v);
            }
        }
        if let Some(x) = solve3(m) {
            let s = f64::from(scale);
            curve.coef = [x[0] as f32, (x[1] / s) as f32, (x[2] / (s * s)) as f32];
        }
        curve
    }

    /// 点を (t, v) に直す。
    fn local(&self, q: (f32, f32)) -> (f32, f32) {
        let (dx, dy) = (q.0 - self.mean.0, q.1 - self.mean.1);
        (
            dx * self.dir.0 + dy * self.dir.1,
            -dx * self.dir.1 + dy * self.dir.0,
        )
    }

    /// 点から曲線までの、v の向きのずれの 2 乗平均の平方根。
    fn error(&self, points: &[(f32, f32)]) -> f32 {
        let [a, b, c] = self.coef;
        let sum: f32 = points
            .iter()
            .map(|&q| {
                let (t, v) = self.local(q);
                (v - (a + b * t + c * t * t)).powi(2)
            })
            .sum();
        (sum / points.len().max(1) as f32).sqrt()
    }

    /// 点に近い所の t。
    fn along(&self, q: (f32, f32)) -> f32 {
        self.local(q).0
    }

    fn at(&self, t: f32) -> (f32, f32) {
        let [a, b, c] = self.coef;
        let v = a + b * t + c * t * t;
        (
            self.mean.0 + self.dir.0 * t - self.dir.1 * v,
            self.mean.1 + self.dir.1 * t + self.dir.0 * v,
        )
    }
}

/// 交点の両側を 1 本の線として組にしてよい、曲線からのずれ（px）。画素の段は
/// 0.3px ほどなので、それより大きく、角で折れた線（T 字・Y 字）よりは小さく。
const PAIR_ERROR: f32 = 0.6;

/// 3 元の連立 1 次方程式（拡大係数行列）を解く。解けなければ None。
#[allow(clippy::needless_range_loop)]
fn solve3(mut m: [[f64; 4]; 3]) -> Option<[f64; 3]> {
    for col in 0..3 {
        let pivot = (col..3).max_by(|&a, &b| m[a][col].abs().total_cmp(&m[b][col].abs()))?;
        if m[pivot][col].abs() < 1e-9 {
            return None;
        }
        m.swap(col, pivot);
        for row in 0..3 {
            if row != col {
                let f = m[row][col] / m[col][col];
                for k in col..4 {
                    m[row][k] -= f * m[col][k];
                }
            }
        }
    }
    Some([m[0][3] / m[0][0], m[1][3] / m[1][1], m[2][3] / m[2][2]])
}

/// いくつかの直線（点・向き）にいちばん近い点（距離の 2 乗の和が最小）。2 本未満か、
/// ほぼ平行なら None。
fn meeting_point(lines: impl Iterator<Item = ((f32, f32), (f32, f32))>) -> Option<(f32, f32)> {
    let (mut a, mut b, mut c, mut bx, mut by, mut count) = (0.0f32, 0.0, 0.0, 0.0, 0.0, 0);
    for (p, d) in lines {
        // 直線に垂直な成分だけを数える：I - d dᵀ。
        let (xx, xy, yy) = (1.0 - d.0 * d.0, -d.0 * d.1, 1.0 - d.1 * d.1);
        a += xx;
        b += xy;
        c += yy;
        bx += xx * p.0 + xy * p.1;
        by += xy * p.0 + yy * p.1;
        count += 1;
    }
    let det = a * c - b * b;
    (count >= 2 && det.abs() > 0.05).then(|| ((c * bx - b * by) / det, (a * by - b * bx) / det))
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

/// 中心線の点を、その点と同じ色の線の画素の並び（ゆるい所は縦、急な所は横）の真ん中へ
/// 置き直す。並びが見つからない点と、細い所は動かさない。
fn recentre(
    base: &Mask,
    points: &[(f32, f32)],
    colour: &[u16],
    colours: &[u16],
) -> Vec<(f32, f32)> {
    const LIMIT: i32 = 8;
    (0..points.len())
        .map(|i| {
            let vertical = counts_vertically(points, i);
            let (x, y) = (points[i].0.round() as i32, points[i].1.round() as i32);
            let same = |px: i32, py: i32| {
                base.at(py as isize, px as isize)
                    && colour[py as usize * base.width + px as usize] == colours[i]
            };
            let on = |t: i32| if vertical { same(x, t) } else { same(t, y) };
            let c = if vertical { y } else { x };
            // 別の色の線が重なっている所は、並びが切れて真ん中がずれるので動かさない。
            let other = if vertical {
                base.at(c as isize, x as isize) && !same(x, c)
            } else {
                base.at(y as isize, c as isize) && !same(c, y)
            };
            if other {
                return points[i];
            }
            let Some(start) = [c, c - 1, c + 1].into_iter().find(|&t| on(t)) else {
                return points[i];
            };
            let (mut lo, mut hi) = (start, start);
            while on(lo - 1) && start - lo < LIMIT {
                lo -= 1;
            }
            while on(hi + 1) && hi - start < LIMIT {
                hi += 1;
            }
            // 細い線（並びが 2 画素まで）は、段ごとに真ん中が半画素ずつ揺れるだけなので
            // 動かさない。
            if hi - lo + 1 < 3 {
                return points[i];
            }
            let now = if vertical { points[i].1 } else { points[i].0 };
            let middle = ((lo + hi) as f32 / 2.0).clamp(now - 1.0, now + 1.0);
            if vertical {
                (points[i].0, middle)
            } else {
                (middle, points[i].1)
            }
        })
        .collect()
}

/// 中心線の点ごとの線の太さ（ゆるい所は縦、急な所は横に数える）。分岐で他の線と重なる所など、
/// 測れない所は近くの値で埋め、前後でなめらかにする。
fn measure(base: &Mask, points: &[(f32, f32)], colour: &[u16], colours: &[u16]) -> Vec<f32> {
    const LIMIT: i32 = 8;
    let n = points.len();
    let raw: Vec<Option<f32>> = (0..n)
        .map(|i| {
            let vertical = counts_vertically(points, i);
            let (x, y) = (points[i].0.round() as i32, points[i].1.round() as i32);
            // 数えるのは、この点と同じ色の線の画素だけ（交わる色トレス線のぶん太く測らない）。
            let same = |px: i32, py: i32| {
                base.at(py as isize, px as isize)
                    && colour[py as usize * base.width + px as usize] == colours[i]
            };
            let on = |t: i32| if vertical { same(x, t) } else { same(t, y) };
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
            let c = stroke.colours.last().copied().unwrap_or(0);
            stroke.colours.push(c);
        }
    }
    if let Some(more) = first {
        let width = stroke.widths[0];
        if let Some(p) = ahead(stroke.points[back], stroke.points[0], width, more) {
            stroke.points.insert(0, p);
            stroke.widths.insert(0, width);
            let c = stroke.colours.first().copied().unwrap_or(0);
            stroke.colours.insert(0, c);
        }
    }
}

/// 写した中心線を帯として描く。ゆるい所は列ごと、急な所は行ごとに、中心から
/// (中心 − 太さ/2, 中心 + 太さ/2] に中心がある画素を塗る（1 つも無ければ中心の画素）。
fn draw_band(
    points: &[(f32, f32)],
    widths: &[f32],
    colours: &[u16],
    out: &mut Mask,
    centre_distance: &mut [f32],
    owner: &mut [u16],
    (minor, id, by_minor, stroke_at): (bool, u32, &mut [bool], &mut [u32]),
) {
    let n = points.len();
    if n == 0 {
        return;
    }
    let colour_at = |i: usize| colours.get(i).copied().unwrap_or(0);
    let (width, height) = (out.width as i32, out.height as i32);
    // この線が塗った画素。
    let mut mine: HashSet<P> = HashSet::new();
    let mut paint = |(x, y): P, d: f32, c: u16, out: &mut Mask, mine: &mut HashSet<P>| {
        if x >= 0 && y >= 0 && x < width && y < height {
            mine.insert((x, y));
            let i = y as usize * width as usize + x as usize;
            out.values[i] = true;
            // ほかの線に当たる所まで延ばした線は、ほかの線の画素を取らない。
            let take = if minor {
                (by_minor[i] || centre_distance[i].is_infinite()) && d < centre_distance[i]
            } else {
                by_minor[i] || d < centre_distance[i]
            };
            if take {
                centre_distance[i] = d;
                owner[i] = c;
                by_minor[i] = minor;
                stroke_at[i] = id;
            }
        }
    };
    if n == 1 {
        paint(
            (points[0].0.round() as i32, points[0].1.round() as i32),
            0.0,
            colour_at(0),
            out,
            &mut mine,
        );
        return;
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
            let c = colour_at(if t < 0.5 { i } else { i + 1 });
            for v in lo..=hi {
                let p = if vertical { (u, v) } else { (v, u) };
                paint(p, (v as f32 - centre).abs(), c, out, &mut mine);
            }
        }
    }
    // 中心線の上の画素で、列（行）の数え方が切り替わる所などの途切れを埋める。中心線を
    // たどり、この線の画素が前の画素と 8 近傍でつながらなくなる所だけ、そのあいだの
    // 中心線の画素を塗る。すべての中心線の画素を塗ると、階段の角が線のどちら側にも
    // 決まって埋まり、縮めて間の詰まった平行線（波線など）が隣の線に接して格子状になる
    // （角は [`join_corners`] が隣の線から離れた側に足す）。
    let mut prev: Option<P> = None;
    let mut skipped: Vec<(P, u16)> = Vec::new();
    let touching = |a: P, b: P| (a.0 - b.0).abs() <= 1 && (a.1 - b.1).abs() <= 1;
    for (i, pair) in points.windows(2).enumerate() {
        let (a, b) = (pair[0], pair[1]);
        let steps = ((b.0 - a.0).abs().max((b.1 - a.1).abs()) * 2.0)
            .ceil()
            .max(1.0) as i32;
        for k in 0..=steps {
            let t = k as f32 / steps as f32;
            let p = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
            let q = (p.0.round() as i32, p.1.round() as i32);
            let c = colour_at(if t < 0.5 { i } else { i + 1 });
            if prev == Some(q) || skipped.last().is_some_and(|s| s.0 == q) {
                continue;
            }
            if mine.contains(&q) {
                if prev.is_some_and(|r| !touching(r, q)) {
                    for (s, c) in skipped.drain(..) {
                        paint(s, 0.0, c, out, &mut mine);
                    }
                }
                skipped.clear();
                prev = Some(q);
            } else if prev.is_none() {
                paint(q, 0.0, c, out, &mut mine);
                prev = Some(q);
            } else {
                skipped.push((q, c));
            }
        }
    }
    // 終わりまで線の画素に戻らなかった中心線の画素（線の先）は塗る。
    for (s, c) in skipped {
        paint(s, 0.0, c, out, &mut mine);
    }
}

/// 写した先の線の両端。
type Ends = [(f32, f32); 2];

/// 角だけで接する所へ1画素足し、上下左右でつなぐ。足すのは中心線に近い方。ただし
/// そちらがほかの線に上下左右で接し、もう一方は接しないなら、もう一方に足す（縮めて
/// 間の詰まった斜めの平行線が、隙間を残したままつながるように）。別の線どうしが線の途中で
/// 角だけ接する所（交わる所ではない）は、つながない（つなぐと平行線の隙間が塞がる）。
fn join_corners(
    out: &mut Mask,
    centre_distance: &[f32],
    owner: &mut [u16],
    (stroke_at, ends, paths): (&[u32], &[Ends], &[Line]),
) {
    const END: f32 = 2.5;
    let near_end = |x: isize, y: isize, s: u32| {
        ends.get(s as usize).is_some_and(|e| {
            e.iter()
                .any(|p| (p.0 - x as f32).hypot(p.1 - y as f32) <= END)
        })
    };
    // 2 つの線の中心線が、この画素の近くで交わるか（X 字の交差。平行線は交わらない）。
    let crossing = |x: isize, y: isize, (a, b): (u32, u32)| {
        let near = |s: u32| -> Vec<((f32, f32), (f32, f32))> {
            paths
                .get(s as usize)
                .map(|p| {
                    p.windows(2)
                        .filter(|w| {
                            w.iter().any(|q| {
                                (q.0 - x as f32).abs() <= 4.0 && (q.1 - y as f32).abs() <= 4.0
                            })
                        })
                        .map(|w| (w[0], w[1]))
                        .collect()
                })
                .unwrap_or_default()
        };
        let cross = |o: (f32, f32), p: (f32, f32), q: (f32, f32)| {
            (p.0 - o.0) * (q.1 - o.1) - (p.1 - o.1) * (q.0 - o.0)
        };
        let (first, second) = (near(a), near(b));
        first.iter().any(|&(p, q)| {
            second.iter().any(|&(r, t)| {
                cross(p, q, r) * cross(p, q, t) <= 0.0 && cross(r, t, p) * cross(r, t, q) <= 0.0
            })
        })
    };
    let (width, height) = (out.width as isize, out.height as isize);
    let distance = |x: isize, y: isize| {
        if x >= 0 && y >= 0 && x < width && y < height {
            centre_distance[y as usize * width as usize + x as usize]
        } else {
            f32::INFINITY
        }
    };
    let stroke_of = |x: isize, y: isize| {
        if x >= 0 && y >= 0 && x < width && y < height {
            stroke_at[y as usize * width as usize + x as usize]
        } else {
            u32::MAX
        }
    };
    // `p` の上下左右に、角でつなぐ2つの画素の線（`mine`）でない線の画素があるか。
    let touches_other = |(x, y): (isize, isize), mine: (u32, u32)| {
        [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().any(|&(dx, dy)| {
            let (qx, qy) = (x + dx, y + dy);
            out.at(qy, qx) && {
                let s = stroke_of(qx, qy);
                s != mine.0 && s != mine.1
            }
        })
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
                    let from = owner[y as usize * width as usize + x as usize];
                    let mine = (stroke_of(x, y), stroke_of(nx, ny));
                    if mine.0 != mine.1 {
                        let (a_end, b_end) = (near_end(x, y, mine.0), near_end(nx, ny, mine.1));
                        // 別の線どうしは、線の途中では角でつながない。片方の端がもう片方に
                        // 当たる所と、X 字に交わる所はつなぐ。両方とも端なら、端どうしがほぼ同じ所（角で
                        // 分けた 1 本の線）のときだけつなぐ。縮めて間の詰まった平行線の
                        // 端どうし（波線の端など）をつなぐと、端が塊になる。
                        let shared = a_end
                            && b_end
                            && ends
                                .get(mine.0 as usize)
                                .zip(ends.get(mine.1 as usize))
                                .is_some_and(|(e, f)| {
                                    e.iter().any(|p| {
                                        f.iter().any(|q| (p.0 - q.0).hypot(p.1 - q.1) <= 1.0)
                                    })
                                });
                        if !(a_end ^ b_end || shared || crossing(x, y, mine)) {
                            continue;
                        }
                    }
                    let (a, b) = if distance(x, ny) < distance(nx, y) {
                        ((x, ny), (nx, y))
                    } else {
                        ((nx, y), (x, ny))
                    };
                    let near = |(px, py): (isize, isize)| {
                        (-1..=1).any(|dy| {
                            (-1..=1).any(|dx| {
                                out.at(py + dy, px + dx) && {
                                    let s = stroke_of(px + dx, py + dy);
                                    s != mine.0 && s != mine.1
                                }
                            })
                        })
                    };
                    // 両側とも別の線に接するなら足さない（平行線の隙間を塞ぐ）。ただし
                    // その線と X 字に交わる所では足す（交差で線が途切れない）。
                    let others = |(px, py): (isize, isize)| {
                        (-1..=1)
                            .flat_map(move |dy| (-1..=1).map(move |dx| (px + dx, py + dy)))
                            .filter(|&(qx, qy)| out.at(qy, qx))
                            .map(|(qx, qy)| stroke_of(qx, qy))
                            .filter(|&s| s != mine.0 && s != mine.1)
                            .collect::<Vec<u32>>()
                    };
                    if near(a)
                        && near(b)
                        && !others(a)
                            .into_iter()
                            .chain(others(b))
                            .any(|s| crossing(x, y, (mine.0, s)) || crossing(x, y, (mine.1, s)))
                    {
                        continue;
                    }
                    let pick = if touches_other(a, mine) && !touches_other(b, mine) {
                        b
                    } else {
                        a
                    };
                    add.push((pick.0, pick.1, from));
                }
            }
        }
    }
    for (x, y, from) in add {
        if !out.at(y, x) {
            owner[y as usize * width as usize + x as usize] = from;
        }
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
    fn a_thick_line_gets_thinner_when_shrunk_but_a_thin_line_stays() {
        // 4px の太い横線と 1px の横線を半分に縮めて描き直す。太い線は 2px ほどになり
        // （瞳のような太い点が元の太さで残らない）、1px の線は途切れずに残る。
        let mut m = Mask::new(60, 60);
        for x in 10..50 {
            for y in 14..18 {
                m.values[y * 60 + x] = true;
            }
            m.values[40 * 60 + x] = true;
        }
        let s = strokes(&m);
        let half = |x: f64, y: f64| Some((30.0 + (x - 30.0) * 0.5, 30.0 + (y - 30.0) * 0.5));
        let out = s.draw(half, 60, 60);
        for x in 22..38 {
            let thick = (0..30).filter(|&y| out.values[y * 60 + x]).count();
            assert!((1..=2).contains(&thick), "x {x}: {thick}\n{}", rows(&out));
            let thin = (30..60).filter(|&y| out.values[y * 60 + x]).count();
            assert_eq!(thin, 1, "x {x}\n{}", rows(&out));
        }
    }

    #[test]
    fn a_three_pixel_line_stays_thicker_than_a_thin_line_when_shrunk() {
        // 3px と 1px の横線を 0.45 倍に縮める。1px の線はそれ以上細くできないので、太い線も
        // 縮め方をそのまま掛けると 1px ほどになり、太さの差が消える。太い線は 2px 残す。
        let mut m = Mask::new(60, 60);
        for x in 6..54 {
            for y in 14..17 {
                m.values[y * 60 + x] = true;
            }
            m.values[40 * 60 + x] = true;
        }
        let s = strokes(&m);
        let shrink = |x: f64, y: f64| Some((30.0 + (x - 30.0) * 0.45, 30.0 + (y - 30.0) * 0.45));
        let out = s.draw(shrink, 60, 60);
        for x in 22..38 {
            let thick = (0..30).filter(|&y| out.values[y * 60 + x]).count();
            assert_eq!(thick, 2, "x {x}\n{}", rows(&out));
            let thin = (30..60).filter(|&y| out.values[y * 60 + x]).count();
            assert_eq!(thin, 1, "x {x}\n{}", rows(&out));
        }
    }

    #[test]
    fn close_diagonal_lines_keep_a_gap_when_squashed() {
        // 縦に 5px 間隔の 45° の線（上下左右でつないだ階段）を 0.45 倍に縮めて描き直す。
        // 間隔は 2.25px ほどになるが、列ごとに線の間に隙間が残る。
        let a = line(60, 60, (8.0, 6.0), (50.0, 48.0), 0.75);
        let b = line(60, 60, (8.0, 11.0), (50.0, 53.0), 0.75);
        let m = a.zip(&b, |p, q| p || q);
        let s = strokes(&m);
        assert_eq!(s.rest.count(), 0, "{}", rows(&m));
        let shrink = |x: f64, y: f64| Some((30.0 + (x - 30.0) * 0.45, 30.0 + (y - 30.0) * 0.45));
        let out = s.draw(shrink, 60, 60);
        let mut merged = 0;
        for x in 24..36 {
            let on: Vec<usize> = (0..60).filter(|&y| out.values[y * 60 + x]).collect();
            assert!(!on.is_empty(), "x {x}\n{}", rows(&out));
            if on[on.len() - 1] - on[0] + 1 == on.len() {
                merged += 1;
            }
        }
        // 直す前は 12 列のうち 9 列で隙間が無かった。
        assert!(merged <= 3, "{merged}\n{}", rows(&out));
    }

    #[test]
    fn joint_lines_on_either_side_of_a_narrow_gap_stay_apart() {
        // 指の間のように 3px あけて並ぶ 2 本の縦線に、外側から関節の横線が少しずれた高さで
        // 当たる。2 つの交点は近いが線の上ではつながっていないので、別々の交点として描き、
        // 横線が間の隙間へ引っぱられたり、隙間を横切ったりしない。
        let mut m = Mask::new(60, 50);
        for y in 4..46 {
            m.values[y * 60 + 26] = true;
            m.values[y * 60 + 30] = true;
            m.values[y * 60 + 8] = true;
            m.values[y * 60 + 50] = true;
        }
        for x in 8..=26 {
            m.values[22 * 60 + x] = true;
        }
        for x in 30..=50 {
            m.values[24 * 60 + x] = true;
        }
        let s = strokes(&m);
        let (c, sn) = (33f64.to_radians().cos(), 33f64.to_radians().sin());
        let rotate = |x: f64, y: f64| {
            let (dx, dy) = (x - 28.0, y - 24.0);
            Some((30.0 + dx * c - dy * sn, 25.0 + dx * sn + dy * c))
        };
        let out = s.draw(rotate, 60, 50);
        // 左の2本と横線、右の2本と横線は、元どおり別々のかたまり（8 近傍）のまま。
        let mut seen = vec![false; 60 * 50];
        let mut parts = 0;
        for start in 0..60 * 50 {
            if !out.values[start] || seen[start] {
                continue;
            }
            parts += 1;
            let mut stack = vec![start];
            seen[start] = true;
            while let Some(i) = stack.pop() {
                let (x, y) = ((i % 60) as isize, (i / 60) as isize);
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        if out.at(y + dy, x + dx) {
                            let j = (y + dy) as usize * 60 + (x + dx) as usize;
                            if !seen[j] {
                                seen[j] = true;
                                stack.push(j);
                            }
                        }
                    }
                }
            }
        }
        assert_eq!(parts, 2, "{}", rows(&out));
    }

    #[test]
    fn a_colour_line_ending_on_an_outline_does_not_cut_it() {
        // 顔の左のもみあげ（元の絵から切り取り）。前髪の影の赤い線の端が顔の輪郭の黒い線に
        // 重なっていて、元の絵では輪郭がそこで切れている（黒い線は上下の 2 つに分かれる）。
        // 輪郭のその上の区間は、髪の下の端との交点と耳の付け根の交点にはさまれた短い線。
        // 写した後は、黒い線（髪の下の端・輪郭・耳）がひと続きになる（赤い線は輪郭で止まり、
        // 輪郭を切らない）。
        let art = [
            "...........#...............",
            "..........##...............",
            "..........#................",
            "..........#................",
            ".........##...............#",
            ".........#................#",
            ".........#................#",
            ".........#...............##",
            "........##..............##.",
            "........#...............#..",
            "........#..............##..",
            "........#.............##...",
            "........#.............#....",
            "........#............##....",
            "........#...........##....r",
            "........#...........#....rr",
            "........#..........##...rr.",
            "........#.........##....r..",
            "........#.......###....rr..",
            "........#...#####.....rr...",
            "........#####..#......r....",
            "..............##.....rr....",
            "..............#.....rr.....",
            "..............#.....r......",
            "..............#....rr......",
            "..............#...rr.......",
            "..............#.rrr........",
            "..............rrr..........",
            "..............#............",
            "..............#............",
            "..............#............",
            "............###............",
            "..........###.#............",
            ".........##...#............",
            "........##....#............",
            ".......##.....##...........",
            "......##.......#...........",
            "......#........#...........",
            "......#........#...........",
            "......#........#...........",
            "......#........#...........",
            "......##.......##..........",
            ".......##.......#..........",
            "........##......#..........",
        ];
        let (w, h) = (art[0].len(), art.len());
        let m = Mask::from_values(
            w,
            h,
            art.iter()
                .flat_map(|r| r.chars().map(|c| c != '.'))
                .collect(),
        );
        let colour: Vec<u16> = art
            .iter()
            .flat_map(|r| r.chars().map(|c| u16::from(c == 'r')))
            .collect();
        let s = strokes_by_colour(&m, &colour);
        let black_parts = |on: &dyn Fn(usize) -> bool, w: usize, h: usize| {
            let mut seen = vec![false; w * h];
            let mut parts = 0;
            for start in 0..w * h {
                if !on(start) || seen[start] {
                    continue;
                }
                parts += 1;
                let mut stack = vec![start];
                seen[start] = true;
                while let Some(i) = stack.pop() {
                    let (x, y) = ((i % w) as isize, (i / w) as isize);
                    for dy in -1..=1 {
                        for dx in -1..=1 {
                            let (nx, ny) = (x + dx, y + dy);
                            if nx < 0 || ny < 0 || nx >= w as isize || ny >= h as isize {
                                continue;
                            }
                            let j = ny as usize * w + nx as usize;
                            if on(j) && !seen[j] {
                                seen[j] = true;
                                stack.push(j);
                            }
                        }
                    }
                }
            }
            parts
        };
        assert_eq!(black_parts(&|i| m.values[i] && colour[i] == 0, w, h), 2);
        for k in [1.0f64, 1.25] {
            let (ow, oh) = ((w as f64 * k) as usize + 2, (h as f64 * k) as usize + 2);
            let (out, owner) = s.draw_by_colour(|x, y| Some((x * k + 1.0, y * k + 1.0)), ow, oh);
            let after = black_parts(&|i| out.values[i] && owner[i] == 0, ow, oh);
            let picture: String = (0..oh)
                .map(|y| {
                    (0..ow)
                        .map(|x| {
                            let i = y * ow + x;
                            if !out.values[i] {
                                '.'
                            } else if owner[i] == 0 {
                                '#'
                            } else {
                                'r'
                            }
                        })
                        .collect::<String>()
                        + "\n"
                })
                .collect();
            assert_eq!(after, 1, "scale {k}\n{picture}");
        }
    }

    #[test]
    fn a_colour_line_running_into_an_outline_does_not_colour_the_outline() {
        // 顔の右のもみあげ（元の絵から切り取り）。前髪の影の赤い線が、顔の輪郭の黒い線に
        // 沿って数画素下りてから止まり、先の 2 画素は輪郭の上に重なっている。輪郭は髪の下の
        // 端との交点から耳の付け根の交点まで続く。写しても、輪郭のその区間は黒いまま
        // （赤い線の色にならない）。
        let art = [
            ".......##..........##...........",
            "........#...........#...........",
            "........#...........##..........",
            "........##...........#..........",
            ".........#...........#..........",
            ".........##..........##.........",
            "..........#...........#.........",
            "..........##..........#.........",
            "...........#..........##........",
            "...........##..........#........",
            "...........##..........#........",
            "..........####.........#........",
            ".........##..##........##.......",
            "........##....#.........#.......",
            "......###.....##........#.......",
            "#....##........#........#.......",
            "##..##.........##.......#.......",
            ".####...........##......#.......",
            "..##.......rr...##......#.......",
            "..........rrrr..###.....#.......",
            ".........rr..rr..###....#.......",
            "........rr....r..#.##...#.......",
            "......rrr.....rr.#..##..#.......",
            "r....rr........r.#...##.#.......",
            "rr..rr.........rr#....###.......",
            ".rrrr...........rr#.............",
            "..rr.............r#.............",
            ".................rr.............",
            "..................r.............",
            "..................#.............",
            "###...............#.............",
            "#####.............#.............",
            "...###............#.............",
            "..................#.............",
            "..................#.............",
            "..................###...........",
            "..................#.###.........",
            "##................#...##........",
            ".###..............#....##.......",
            "...#.............##.....##......",
            "...##............#.......##.....",
            "....#............#........#.....",
            "....#............#........#.....",
            "....#............#........#.....",
            "...##............#........#.....",
            "..##............##.......##.....",
            ".##.............#.......##......",
            "##..............#......##.......",
        ];
        let (w, h) = (art[0].len(), art.len());
        let m = Mask::from_values(
            w,
            h,
            art.iter()
                .flat_map(|r| r.chars().map(|c| c != '.'))
                .collect(),
        );
        let colour: Vec<u16> = art
            .iter()
            .flat_map(|r| r.chars().map(|c| u16::from(c == 'r')))
            .collect();
        let s = strokes_by_colour(&m, &colour);
        for k in [1.0f64, 1.25] {
            let (ow, oh) = ((w as f64 * k) as usize + 2, (h as f64 * k) as usize + 2);
            let (out, owner) = s.draw_by_colour(|x, y| Some((x * k + 1.0, y * k + 1.0)), ow, oh);
            let picture: String = (0..oh)
                .map(|y| {
                    (0..ow)
                        .map(|x| {
                            let i = y * ow + x;
                            if !out.values[i] {
                                '.'
                            } else if owner[i] == 0 {
                                '#'
                            } else {
                                'r'
                            }
                        })
                        .collect::<String>()
                        + "\n"
                })
                .collect();
            // 赤い線は輪郭に届く所（元の絵で y = 25 より上）で止まる。その下の輪郭は黒。
            let below = (0..oh)
                .flat_map(|y| (0..ow).map(move |x| (x, y)))
                .filter(|&(x, y)| {
                    out.values[y * ow + x]
                        && owner[y * ow + x] == 1
                        && x as f64 >= 14.0 * k
                        && y as f64 >= 26.0 * k + 1.0
                })
                .count();
            assert_eq!(below, 0, "scale {k}\n{picture}");
        }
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

    /// 線分 a–b からの距離。
    fn segment_distance(p: (f32, f32), (a, b): ((f32, f32), (f32, f32))) -> f32 {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let t = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        (p.0 - a.0 - dx * t).hypot(p.1 - a.1 - dy * t)
    }

    #[test]
    fn crossing_lines_stay_straight_and_the_pool_is_removed_after_rotation() {
        // 墨溜まりのある X 字・T 字を 20° 回して描き直すと、どの画素も回した元の直線から
        // 1.1px 以内にあり（墨溜まりが残らない）、交点の手前と先で線がずれない。
        type Seg = ((f32, f32), (f32, f32));
        let cases: [Vec<Seg>; 2] = [
            vec![((6.0, 16.0), (54.0, 40.0)), ((14.0, 52.0), (44.0, 6.0))],
            vec![((6.0, 20.0), (54.0, 20.0)), ((30.0, 20.0), (30.0, 54.0))],
        ];
        for lines in cases {
            let mut m = Mask::new(60, 60);
            for y in 0..60 {
                for x in 0..60 {
                    let q = (x as f32, y as f32);
                    let close: Vec<f32> = lines.iter().map(|&l| segment_distance(q, l)).collect();
                    let on_line = close.iter().any(|&d| d <= 0.6);
                    let pooled = close.iter().filter(|&&d| d <= 2.6).count() >= 2;
                    if on_line || pooled {
                        m.values[y * 60 + x] = true;
                    }
                }
            }
            let s = strokes(&m);
            assert_eq!(s.rest.count(), 0, "{}", rows(&m));
            let (c, sn) = (20f32.to_radians().cos(), 20f32.to_radians().sin());
            let turn = |x: f32, y: f32| {
                let (dx, dy) = (x - 30.0, y - 30.0);
                (30.0 + dx * c - dy * sn, 30.0 + dx * sn + dy * c)
            };
            let out = s.draw(
                |x, y| {
                    let p = turn(x as f32, y as f32);
                    Some((f64::from(p.0), f64::from(p.1)))
                },
                60,
                60,
            );
            let turned: Vec<Seg> = lines
                .iter()
                .map(|&(a, b)| (turn(a.0, a.1), turn(b.0, b.1)))
                .collect();
            for y in 0..60 {
                for x in 0..60 {
                    if !out.values[y * 60 + x] {
                        continue;
                    }
                    let q = (x as f32, y as f32);
                    let off = turned
                        .iter()
                        .map(|&l| segment_distance(q, l))
                        .fold(f32::INFINITY, f32::min);
                    assert!(off <= 1.1, "({x},{y}) {off}\n{}", rows(&out));
                }
            }
            assert_eq!(components4(&out), 1, "{}", rows(&out));
        }
    }

    #[test]
    fn a_curve_keeps_its_shape_where_a_line_crosses_it() {
        // 墨溜まりのある「円と、それを横切る直線」を 20° 回して描き直すと、どの画素も
        // 回した元の円か直線から 1.1px 以内にある（交点のまわりだけ円がまっすぐにならない）。
        let (size, centre, radius) = (80usize, (40.0f32, 40.0f32), 22.0f32);
        let cases: [((f32, f32), (f32, f32)); 3] = [
            ((4.0, 30.0), (76.0, 46.0)),
            ((10.0, 70.0), (70.0, 12.0)),
            ((4.0, 27.0), (76.0, 27.0)),
        ];
        for line_seg in cases {
            let ring = |q: (f32, f32)| ((q.0 - centre.0).hypot(q.1 - centre.1) - radius).abs();
            let mut m = Mask::new(size, size);
            for y in 0..size {
                for x in 0..size {
                    let q = (x as f32, y as f32);
                    let (a, b) = (ring(q), segment_distance(q, line_seg));
                    if a <= 0.6 || b <= 0.6 || (a <= 2.6 && b <= 2.6) {
                        m.values[y * size + x] = true;
                    }
                }
            }
            let s = strokes(&m);
            assert_eq!(s.rest.count(), 0, "{}", rows(&m));
            let (c, sn) = (20f32.to_radians().cos(), 20f32.to_radians().sin());
            let turn = |x: f32, y: f32| {
                let (dx, dy) = (x - 40.0, y - 40.0);
                (40.0 + dx * c - dy * sn, 40.0 + dx * sn + dy * c)
            };
            let out = s.draw(
                |x, y| {
                    let p = turn(x as f32, y as f32);
                    Some((f64::from(p.0), f64::from(p.1)))
                },
                size,
                size,
            );
            let turned_centre = turn(centre.0, centre.1);
            let turned_line = (
                turn(line_seg.0 .0, line_seg.0 .1),
                turn(line_seg.1 .0, line_seg.1 .1),
            );
            for y in 0..size {
                for x in 0..size {
                    if !out.values[y * size + x] {
                        continue;
                    }
                    let q = (x as f32, y as f32);
                    let on_ring =
                        ((q.0 - turned_centre.0).hypot(q.1 - turned_centre.1) - radius).abs();
                    let off = on_ring.min(segment_distance(q, turned_line));
                    assert!(off <= 1.1, "({x},{y}) {off}\n{}", rows(&out));
                }
            }
        }
    }

    #[test]
    fn a_short_line_between_a_colour_line_and_a_junction_is_kept() {
        // 黒い横線の上に青い影線が引かれ（交わる画素は青）、その 6px 先で黒い線が T 字に
        // 分かれる（袖の上の線と、手のひらの線）。色ごとに分けて取ると、青と T 字のあいだの
        // 黒い短い線が「はみ出し」とみなされて消えていた。
        let (w, h) = (60usize, 40usize);
        let mut m = Mask::new(w, h);
        let mut colour = vec![0u16; w * h];
        for x in 4..56 {
            m.values[20 * w + x] = true;
        }
        for y in 4..20 {
            m.values[y * w + 36] = true;
        }
        for y in 20..36 {
            let x = 30 + (y - 20) / 6;
            m.values[y * w + x] = true;
            colour[y * w + x] = 1;
        }
        let s = strokes_by_colour(&m, &colour);
        assert_eq!(s.rest.count(), 0);
        // 拡大して回しても、交わる所で黒い線の画素が青にならない（青が黒い線の上へ飛び出して
        // 見えない）。青は黒い線（元の絵で y = 20）に下から接するだけ。
        for angle in [7.0f64, -7.0, 20.0, -33.0] {
            let (c, sn) = (angle.to_radians().cos(), angle.to_radians().sin());
            let (k, (o_x, o_y)) = (1.25, (30.0, 20.0));
            let (out, owner) = s.draw_by_colour(
                |x, y| {
                    let (dx, dy) = (x - o_x, y - o_y);
                    Some((o_x + k * (dx * c - dy * sn), o_y + k * (dx * sn + dy * c)))
                },
                w,
                h,
            );
            let mut highest = f64::INFINITY;
            for (i, (&on, &o)) in out.values.iter().zip(&owner).enumerate() {
                if on && o == 1 {
                    let (dx, dy) = ((i % w) as f64 - o_x, (i / w) as f64 - o_y);
                    let y = o_y + (-dx * sn + dy * c) / k;
                    highest = highest.min(y);
                }
            }
            assert!(highest >= 20.4, "angle {angle}: {highest}\n{}", rows(&out));
        }
        let (out, owner) = s.draw_by_colour(|x, y| Some((x, y)), w, h);
        let row = |y: usize| {
            (0..w)
                .map(|x| if out.values[y * w + x] { '#' } else { '.' })
                .collect::<String>()
        };
        for x in 5..55 {
            assert!(out.values[20 * w + x], "x={x}\n{}", rows(&out));
        }
        assert_eq!(owner[20 * w + 33], 0, "{}", row(20));
        assert_eq!(owner[20 * w + 26], 0, "{}", row(20));
        assert_eq!(owner[30 * w + 31], 1, "{}", rows(&out));
        assert_eq!(components4(&out), 1, "{}", rows(&out));
    }

    /// 1px のペン（斜めに進む所は角に1画素足して、上下左右でつなぐ）。
    fn pen(m: &mut Mask, f: impl Fn(f32) -> (f32, f32)) {
        let mut last: Option<(isize, isize)> = None;
        for i in 0..=2000 {
            let (x, y) = f(i as f32 / 2000.0);
            let p = (x.round() as isize, y.round() as isize);
            if let Some(q) = last {
                if q.0 != p.0 && q.1 != p.1 {
                    m.set(q.1, p.0);
                }
            }
            m.set(p.1, p.0);
            last = Some(p);
        }
    }

    #[test]
    fn a_colour_line_starting_on_another_colour_line_keeps_both_clean() {
        // 赤い線（傾き 1/2）から、青い曲線が浅い角度で出る（青の始めの画素は赤い線の上で、青）。
        // 写しても、赤い線は 1px のまま（2×2 の赤や、赤い隣が 3 つ以上の赤が無い。交点に
        // こぶができない）で、青は赤い線の画素を取らない（赤い線の向こうへ出ない）。
        let (w, h) = (70usize, 70usize);
        let mut red = Mask::new(w, h);
        pen(&mut red, |t| (5.0 + 60.0 * t, 55.0 - 30.0 * t));
        let mut blue = Mask::new(w, h);
        let bez = |t: f32| {
            let u = 1.0 - t;
            let (a, b, c) = ((25.0, 45.0), (49.0, 43.0), (59.0, 63.0));
            (
                u * u * a.0 + 2.0 * u * t * b.0 + t * t * c.0,
                u * u * a.1 + 2.0 * u * t * b.1 + t * t * c.1,
            )
        };
        pen(&mut blue, bez);
        let m = red.zip(&blue, |a, b| a || b);
        let colour: Vec<u16> = blue.values.iter().map(|&b| u16::from(b)).collect();
        let s = strokes_by_colour(&m, &colour);
        assert_eq!(s.rest.count(), 0, "{}\n\n{}", rows(&m), rows(&s.rest));
        for (angle, kx, ky) in [
            (33.0f32, 1.0f32, 1.0f32),
            (7.0, 1.25, 1.25),
            (15.0, 1.0, 0.7),
            (-12.0, 0.55, 0.55),
            (-20.0, 1.25, 1.25),
        ] {
            let (c, sn) = (angle.to_radians().cos(), angle.to_radians().sin());
            let o = (35.0f32, 35.0f32);
            let turn = |x: f32, y: f32| {
                let (dx, dy) = ((x - o.0) * kx, (y - o.1) * ky);
                (o.0 + dx * c - dy * sn, o.1 + dx * sn + dy * c)
            };
            let (out, owner) = s.draw_by_colour(
                |x, y| {
                    let p = turn(x as f32, y as f32);
                    Some((f64::from(p.0), f64::from(p.1)))
                },
                w,
                h,
            );
            let picture = || {
                (0..h)
                    .map(|y| {
                        (0..w)
                            .map(|x| match (out.values[y * w + x], owner[y * w + x]) {
                                (false, _) => '.',
                                (true, 0) => 'R',
                                _ => 'B',
                            })
                            .collect::<String>()
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            // 交点のまわりの赤は、同じ赤い線のほかの所と同じくらいの量（こぶが無い）。
            let red_near = |p: (f32, f32)| {
                (0..w * h)
                    .filter(|&i| out.values[i] && owner[i] == 0)
                    .filter(|&i| ((i % w) as f32 - p.0).hypot((i / w) as f32 - p.1) < 6.0)
                    .count()
            };
            let (joint, elsewhere) = (red_near(turn(25.0, 45.0)), red_near(turn(45.0, 35.0)));
            assert!(
                joint <= elsewhere + 1,
                "{angle}: red lump {joint} > {elsewhere}\n{}",
                picture()
            );
            // 青は、写した赤い線より青の側にある。
            let (r0, r1) = (turn(5.0, 55.0), turn(65.0, 25.0));
            let far = turn(59.0, 63.0);
            let side = |q: (f32, f32)| {
                let (dx, dy) = (r1.0 - r0.0, r1.1 - r0.1);
                let v = (q.0 - r0.0) * dy - (q.1 - r0.1) * dx;
                let e = (far.0 - r0.0) * dy - (far.1 - r0.1) * dx;
                v * e.signum() / dx.hypot(dy)
            };
            for i in (0..w * h).filter(|&i| out.values[i] && owner[i] == 1) {
                let q = ((i % w) as f32, (i / w) as f32);
                assert!(
                    side(q) > 0.3,
                    "{angle}: blue on red ({},{}) {}\n{}",
                    q.0,
                    q.1,
                    side(q),
                    picture()
                );
            }
            assert_eq!(components4(&out), 1, "{}", picture());
        }
    }

    #[test]
    fn a_line_across_tight_rings_is_left_as_pixels() {
        // 4px おきの同心円を横切る線では、交点が鎖のようにつながって 1 つの分岐になる。
        // どの線とどの線が続くか決められないので、描き直さず画素のまま写す（描き直すと、
        // 円が横切る線へ引き寄せられてつぶれる）。
        let (w, h) = (70usize, 70usize);
        let mut m = Mask::new(w, h);
        for r in [4.0f32, 8.0, 12.0, 16.0, 20.0, 24.0] {
            pen(&mut m, |t| {
                let a = t * std::f32::consts::TAU;
                (35.0 + r * a.cos(), 35.0 + r * a.sin())
            });
        }
        for x in 8..63 {
            m.set(35, x);
        }
        let colour = vec![0u16; w * h];
        let s = strokes_by_colour(&m, &colour);
        assert_eq!(s.rest.count(), m.count(), "{}", rows(&s.rest));
    }

    #[test]
    fn a_short_line_between_two_junctions_is_kept() {
        // あごと襟をつなぐ首の線のように、2 つの分岐のあいだの短い線（9px）は、交点の
        // まわりを切ると何も残らないが、別々の分岐をつなぐ線なので消さない。
        let mut m = Mask::new(60, 40);
        for x in 5..56 {
            m.set(10, x);
            m.set(19, x);
        }
        for y in 10..20 {
            m.set(y, 30);
        }
        let s = strokes(&m);
        assert_eq!(s.rest.count(), 0, "{}", rows(&m));
        let out = s.draw(|x, y| Some((x, y)), 60, 40);
        for y in 12..18 {
            assert!((29..=31).any(|x| out.at(y, x)), "y={y}\n{}", rows(&out));
        }
    }

    #[test]
    fn a_45_degree_stair_line_from_a_blob_is_kept() {
        // ベタから 45° の階段の線（上下左右でつないだ 1px の線）が出て、枠の線に当たる。
        // 細くするときに端から順に消えて、線が丸ごと無くならない。
        let mut m = Mask::new(70, 70);
        for y in 0..70 {
            for x in 0..70 {
                if (x as f32 - 15.0).hypot(y as f32 - 15.0) <= 9.0 {
                    m.set(y, x);
                }
            }
        }
        pen(&mut m, |t| (21.0 + 39.0 * t, 21.0 + 39.0 * t));
        for y in 5..68 {
            m.set(y, 61);
        }
        let s = strokes(&m);
        let out = s.draw(|x, y| Some((x, y)), 70, 70);
        for k in [30isize, 40, 50] {
            assert!(
                (-2..=2).any(|d| out.at(k + d, k)) || s.rest.at(k, k),
                "({k},{k})\n{}",
                rows(&out)
            );
        }
        assert!(
            (25..58).all(|k| out.at(k, k) || out.at(k, k + 1) || out.at(k + 1, k)),
            "{}",
            rows(&out)
        );
    }

    #[test]
    fn a_thick_middle_is_kept_where_a_colour_line_touches() {
        // 眉のように真ん中が太い黒い線（3px）の上に、赤い線の V 字の先が触れている。
        // 交点として切っても、黒い線の真ん中は細くならない。
        let mut m = Mask::new(40, 40);
        let mut red = Mask::new(40, 40);
        for x in 14..=20 {
            m.set(21, x);
        }
        for x in 11..=23 {
            m.set(22, x);
        }
        for x in 9..=25 {
            m.set(23, x);
        }
        for x in [8, 9, 10, 24, 25, 26] {
            m.set(24, x);
        }
        pen(&mut red, |t| (10.0 + 5.0 * t, 12.0 + 8.0 * t));
        pen(&mut red, |t| (20.0 - 5.0 * t, 12.0 + 8.0 * t));
        let all = m.zip(&red, |a, b| a || b);
        let colour: Vec<u16> = red.values.iter().map(|&b| u16::from(b)).collect();
        let s = strokes_by_colour(&all, &colour);
        assert_eq!(s.rest.count(), 0, "{}", rows(&all));
        let (out, owner) = s.draw_by_colour(|x, y| Some((x, y)), 40, 40);
        for x in 15..=19usize {
            let black = (19..27)
                .filter(|&y| out.values[y * 40 + x] && owner[y * 40 + x] == 0)
                .count();
            let picture = (0..40)
                .map(|y| {
                    (0..40)
                        .map(|x| {
                            match (
                                out.values[y * 40 + x],
                                owner[y * 40 + x],
                                all.values[y * 40 + x],
                            ) {
                                (true, 0, _) => '#',
                                (true, _, _) => 'R',
                                (false, _, true) => ',',
                                _ => '.',
                            }
                        })
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n");
            assert!(black >= 3, "x={x}: {black}\n{picture}");
        }
    }
}
