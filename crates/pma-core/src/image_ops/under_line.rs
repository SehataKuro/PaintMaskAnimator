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

    // 画素ごとの、いま分かっているいちばん近い種の位置と距離の2乗。
    const NONE: usize = usize::MAX;
    let mut nearest = vec![NONE; width * height];
    let mut best = vec![u64::MAX; width * height];
    let mut heap: BinaryHeap<Reverse<(u64, usize, usize)>> = BinaryHeap::new();
    let dist = |a: usize, b: usize| {
        let (ax, ay) = ((a % width) as i64, (a / width) as i64);
        let (bx, by) = ((b % width) as i64, (b / width) as i64);
        ((ax - bx).pow(2) + (ay - by).pow(2)) as u64
    };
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
    // 種：埋める画素に接する、実線でない画素。
    for i in 0..width * height {
        if !fill[i] {
            continue;
        }
        for n in neighbours(i) {
            if is_line(n) {
                continue;
            }
            let d = dist(i, n);
            if d < best[i] {
                best[i] = d;
                nearest[i] = n;
                heap.push(Reverse((d, i, n)));
            }
        }
    }
    while let Some(Reverse((d, i, seed))) = heap.pop() {
        if d != best[i] || nearest[i] != seed {
            continue;
        }
        for n in neighbours(i) {
            if !fill[n] {
                continue;
            }
            let nd = dist(n, seed);
            if nd < best[n] {
                best[n] = nd;
                nearest[n] = seed;
                heap.push(Reverse((nd, n, seed)));
            }
        }
    }

    let mut pixels = source.to_vec();
    for i in 0..width * height {
        if !fill[i] {
            continue;
        }
        let value = match nearest[i] {
            NONE => [0, 0, 0, 0],
            seed => {
                let px = &source[seed * 4..seed * 4 + 4];
                [px[0], px[1], px[2], px[3]]
            }
        };
        pixels[i * 4..i * 4 + 4].copy_from_slice(&value);
    }
    finish(image, pixels, count).map(Some)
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
    fn transparent_paper_is_paint_and_enclosed_lines_become_transparent() {
        let img = image(&[&[T, K, R]]);
        let out = fill_under(&img, &[[0, 0, 0]], &[[0, 0, 0]], None)
            .unwrap()
            .unwrap();
        // 透明と赤から等しく1画素。どちらかをもらう（白抜けにはならない）。
        let middle = pixels(&out.image)[1];
        assert!(middle == T || middle == R);
        // 線だけの絵：元が無いので透明。
        let img = image(&[&[K, K]]);
        let out = fill_under(&img, &[[0, 0, 0]], &[[0, 0, 0]], None)
            .unwrap()
            .unwrap();
        assert_eq!(pixels(&out.image), vec![T, T]);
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
