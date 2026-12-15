//! 実線の下の塗り（#114）。
//!
//! 画像は1画素1色なので、実線の下に塗りの色は残っていない。実線の画素を、いちばん近い
//! 「実線でない画素」の色で埋めた形を、その場で求める（線の両側で色が違えば、線の中心で
//! 分かれる）。描き足すたびに作り直す必要が無く、いつも今の絵と合う。
//!
//! 近さはユークリッド距離。種（実線に接する、実線でない画素）から、実線の画素だけを
//! 8 近傍で伝って広げ、各画素はいちばん近い種の色をもらう（種の位置を引き継ぐ伝播）。
//! 別の実線の色は越えない（越えた先の色をもらわない）。どの種にも届かない画素は透明。

use super::{finish, pack, MaskRef, PixelEdit};
use crate::image::RgbaImage;
use crate::Error;
use rustc_hash::FxHashSet;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// `targets` の色の画素を、実線の下の塗りで埋める。`lines` は登録した実線の色すべて
/// （`targets` を含んでよい）で、これらの色は塗りの元にしない。
///
/// `selection` が画像と同じ大きさなら、その中の画素だけを埋める。埋める画素が無ければ `None`。
pub fn fill_under(
    image: &RgbaImage,
    targets: &[[u8; 3]],
    lines: &[[u8; 3]],
    selection: Option<MaskRef<'_>>,
) -> Result<Option<PixelEdit>, Error> {
    let (width, height) = (image.width(), image.height());
    if targets.is_empty() || width == 0 || height == 0 {
        return Ok(None);
    }
    let targets: FxHashSet<u32> = targets.iter().map(|c| pack(c)).collect();
    let mut lines: FxHashSet<u32> = lines.iter().map(|c| pack(c)).collect();
    lines.extend(targets.iter().copied());
    let selection = selection.filter(|mask| mask.same_size(width, height));
    let source = image.rgba();
    let opaque_in = |set: &FxHashSet<u32>, index: usize| {
        let px = &source[index * 4..index * 4 + 4];
        px[3] > 0 && set.contains(&pack(px))
    };
    let fill: Vec<bool> = (0..width * height)
        .map(|i| opaque_in(&targets, i) && selection.is_none_or(|m| m.data[i] != 0))
        .collect();
    let count = fill.iter().filter(|&&f| f).count();
    if count == 0 {
        return Ok(None);
    }
    // 実線（どの実線の色でも）は塗りの元にしない。
    let is_line = |i: usize| opaque_in(&lines, i);

    let neighbours = |i: usize| {
        let (x, y) = ((i % width) as i64, (i / width) as i64);
        (-1i64..=1)
            .flat_map(move |dy| (-1i64..=1).map(move |dx| (dx, dy)))
            .filter(|&d| d != (0, 0))
            .filter_map(move |(dx, dy)| {
                let (nx, ny) = (x + dx, y + dy);
                (nx >= 0 && ny >= 0 && (nx as usize) < width && (ny as usize) < height)
                    .then(|| ny as usize * width + nx as usize)
            })
    };
    let transparent = |i: usize| source[i * 4 + 3] == 0;
    // 太い塗り：同じ色の 3×3 の塊に入る画素。入らない画素（色トレスなどの細い線や 1 画素の点）
    // は紙と同じく、太い塗りに負けやすくする（線の下へとげのように伸びない）。
    let mut thick = vec![false; width * height];
    if width >= 3 && height >= 3 {
        for y in 0..height - 2 {
            for x in 0..width - 2 {
                let first = &source[(y * width + x) * 4..(y * width + x) * 4 + 4];
                if first[3] == 0 || is_line(y * width + x) {
                    continue;
                }
                let same = (0..3).all(|dy| {
                    (0..3).all(|dx| {
                        let j = ((y + dy) * width + x + dx) * 4;
                        &source[j..j + 4] == first
                    })
                });
                if same {
                    for dy in 0..3 {
                        for dx in 0..3 {
                            thick[(y + dy) * width + x + dx] = true;
                        }
                    }
                }
            }
        }
    }
    let weak = |i: usize| transparent(i) || !thick[i];
    let distance = |a: usize, b: usize| {
        let (ax, ay) = ((a % width) as f64, (a / width) as f64);
        let (bx, by) = ((b % width) as f64, (b / width) as f64);
        ((ax - bx).powi(2) + (ay - by).powi(2)).sqrt()
    };
    // 種（埋める画素に接する、実線でない画素）から、埋める画素だけを伝って広げ、各画素に
    // いちばん近い種を決める。`penalty` は透明な種と細い塗りの種に足す距離。
    let propagate = |penalty: f64| -> Vec<usize> {
        const NONE: usize = usize::MAX;
        let mut nearest = vec![NONE; width * height];
        let mut best = vec![f64::INFINITY; width * height];
        let mut heap: BinaryHeap<Reverse<(u64, usize, usize)>> = BinaryHeap::new();
        let cost =
            |i: usize, seed: usize| distance(i, seed) + if weak(seed) { penalty } else { 0.0 };
        // 浮動小数の距離を順序の付く整数にする（1/1024 画素の細かさ）。
        let key = |c: f64| (c * 1024.0) as u64;
        for i in 0..width * height {
            if !fill[i] {
                continue;
            }
            for n in neighbours(i) {
                if is_line(n) {
                    continue;
                }
                let c = cost(i, n);
                if c < best[i] {
                    best[i] = c;
                    nearest[i] = n;
                    heap.push(Reverse((key(c), i, n)));
                }
            }
        }
        while let Some(Reverse((k, i, seed))) = heap.pop() {
            if k != key(best[i]) || nearest[i] != seed {
                continue;
            }
            for n in neighbours(i) {
                if !fill[n] {
                    continue;
                }
                let c = cost(n, seed);
                if c < best[n] {
                    best[n] = c;
                    nearest[n] = seed;
                    heap.push(Reverse((key(c), n, seed)));
                }
            }
        }
        nearest
    };

    // 線の太さの見当：埋める画素から、いちばん近い実線でない画素までの距離の 4 分の 3 の所の
    // 2 倍。紙（透明）に面した輪郭の線でも、塗りが線の外側の縁まで届くように、透明な種には
    // この分だけ距離を足す（塗りから線の太さより遠く外へはみ出した線だけが透明になる）。
    let first = propagate(0.0);
    let mut reach: Vec<f64> = (0..width * height)
        .filter(|&i| fill[i] && first[i] != usize::MAX)
        .map(|i| distance(i, first[i]))
        .collect();
    let penalty = if reach.is_empty() {
        0.0
    } else {
        let at = (reach.len() * 3 / 4).min(reach.len() - 1);
        let (_, value, _) = reach.select_nth_unstable_by(at, f64::total_cmp);
        (*value * 2.0).clamp(1.0, 8.0)
    };
    let nearest = if reach.is_empty() {
        first
    } else {
        propagate(penalty)
    };

    let mut pixels = source.to_vec();
    for i in 0..width * height {
        if !fill[i] {
            continue;
        }
        let value = match nearest[i] {
            usize::MAX => [0, 0, 0, 0],
            seed => {
                let px = &source[seed * 4..seed * 4 + 4];
                [px[0], px[1], px[2], px[3]]
            }
        };
        pixels[i * 4..i * 4 + 4].copy_from_slice(&value);
    }
    smooth_filled(&mut pixels, &fill, width, height);
    finish(image, pixels, count).map(Some)
}

/// 埋めた画素の、まわり 8 画素の半分より多くが別の 1 色なら、その色にそろえる（2 回）。
/// 細い色の線や角から 1 画素ほど飛び出したとげを消し、境目をなめらかにする。
fn smooth_filled(pixels: &mut [u8], fill: &[bool], width: usize, height: usize) {
    let colour = |data: &[u8], i: usize| {
        u32::from_le_bytes([
            data[i * 4],
            data[i * 4 + 1],
            data[i * 4 + 2],
            data[i * 4 + 3],
        ])
    };
    for _ in 0..2 {
        let before = pixels.to_vec();
        let mut changed = false;
        for y in 0..height {
            for x in 0..width {
                let i = y * width + x;
                if !fill[i] {
                    continue;
                }
                let mut seen: [(u32, u8); 8] = [(0, 0); 8];
                let mut kinds = 0;
                for dy in -1i64..=1 {
                    for dx in -1i64..=1 {
                        if (dx, dy) == (0, 0) {
                            continue;
                        }
                        let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                        if nx < 0 || ny < 0 || nx as usize >= width || ny as usize >= height {
                            continue;
                        }
                        let c = colour(&before, ny as usize * width + nx as usize);
                        match seen[..kinds].iter_mut().find(|(k, _)| *k == c) {
                            Some((_, n)) => *n += 1,
                            None => {
                                seen[kinds] = (c, 1);
                                kinds += 1;
                            }
                        }
                    }
                }
                if let Some(&(c, n)) = seen[..kinds].iter().max_by_key(|(_, n)| *n) {
                    if n >= 5 && c != colour(&before, i) {
                        pixels[i * 4..i * 4 + 4].copy_from_slice(&c.to_le_bytes());
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const K: [u8; 4] = [0, 0, 0, 255];
    const R: [u8; 4] = [255, 0, 0, 255];
    const B: [u8; 4] = [0, 0, 255, 255];
    const G: [u8; 4] = [0, 255, 0, 255];
    const T: [u8; 4] = [0, 0, 0, 0];

    fn image(rows: &[&[[u8; 4]]]) -> RgbaImage {
        let width = rows[0].len();
        let data: Vec<u8> = rows
            .iter()
            .flat_map(|r| r.iter().flatten())
            .copied()
            .collect();
        RgbaImage::from_rgba(width, rows.len(), &data).unwrap()
    }

    fn pixels(image: &RgbaImage) -> Vec<[u8; 4]> {
        image
            .rgba()
            .chunks_exact(4)
            .map(|p| [p[0], p[1], p[2], p[3]])
            .collect()
    }

    #[test]
    fn a_thick_line_is_split_at_its_centre() {
        // 4 画素の太い線の両側で色が違う。
        let row: &[[u8; 4]] = &[R, K, K, K, K, B];
        let img = image(&[row, row, row]);
        let out = fill_under(&img, &[[0, 0, 0]], &[[0, 0, 0]], None)
            .unwrap()
            .unwrap();
        assert_eq!(out.pixels, 12);
        assert_eq!(&pixels(&out.image)[..6], &[R, R, R, B, B, B]);
    }

    #[test]
    fn other_line_colours_are_not_used_as_paint() {
        // 黒の線を消す。隣の緑も実線なので、緑ではなく赤をもらう。
        let row: &[[u8; 4]] = &[R, K, K, G];
        let img = image(&[row]);
        let out = fill_under(&img, &[[0, 0, 0]], &[[0, 0, 0], [0, 255, 0]], None)
            .unwrap()
            .unwrap();
        assert_eq!(pixels(&out.image), vec![R, R, R, G]);
    }

    #[test]
    fn outlines_are_painted_to_their_outer_edge_and_lone_lines_become_transparent() {
        // 紙（透明）に面した輪郭の線も、線の外側の縁まで塗りで埋める（線の中央で分けない）。
        let row: &[[u8; 4]] = &[T, K, K, K, R, R, R];
        let img = image(&[row, row, row]);
        let out = fill_under(&img, &[[0, 0, 0]], &[[0, 0, 0]], None)
            .unwrap()
            .unwrap();
        assert_eq!(&pixels(&out.image)[..7], &[T, R, R, R, R, R, R]);
        // 塗りから線の太さよりずっと遠く、紙へはみ出した線の先は透明。
        let mut row = vec![R, R, R, K];
        row.extend([K; 14]);
        row.push(T);
        let w = row.len();
        let paper: Vec<[u8; 4]> = vec![T; w];
        let img = image(&[&paper, &row, &row, &row, &paper]);
        let out = fill_under(&img, &[[0, 0, 0]], &[[0, 0, 0]], None)
            .unwrap()
            .unwrap();
        let filled = pixels(&out.image);
        let middle = 2 * w;
        assert_eq!(filled[middle + 3], R);
        assert_eq!(filled[middle + w - 2], T);
        // 線だけの絵：元が無いので透明。
        let img = image(&[&[K, K]]);
        let out = fill_under(&img, &[[0, 0, 0]], &[[0, 0, 0]], None)
            .unwrap()
            .unwrap();
        assert_eq!(pixels(&out.image), vec![T, T]);
    }

    #[test]
    fn thin_colour_lines_do_not_spike_under_the_line() {
        // 太い塗り（赤）と細い色トレス（緑・1 画素）に挟まれた黒い線は、赤で埋める。
        let row: &[[u8; 4]] = &[R, R, R, K, K, G, B, B, B];
        let img = image(&[row, row, row]);
        let out = fill_under(&img, &[[0, 0, 0]], &[[0, 0, 0]], None)
            .unwrap()
            .unwrap();
        assert_eq!(&pixels(&out.image)[9..18], &[R, R, R, R, R, G, B, B, B]);
    }

    #[test]
    fn selection_limits_the_fill_and_nothing_to_fill_is_none() {
        let img = image(&[&[R, K, K, R]]);
        let mask = [0u8, 1, 0, 0];
        let out = fill_under(
            &img,
            &[[0, 0, 0]],
            &[[0, 0, 0]],
            Some(MaskRef {
                data: &mask,
                width: 4,
                height: 1,
            }),
        )
        .unwrap()
        .unwrap();
        assert_eq!(pixels(&out.image), vec![R, R, K, R]);
        let img = image(&[&[R, R]]);
        assert!(fill_under(&img, &[[0, 0, 0]], &[[0, 0, 0]], None)
            .unwrap()
            .is_none());
    }
}
