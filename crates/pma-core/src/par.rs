//! 多くのコマ・絵へ同じ計算をかけるときの並列化。
//!
//! 機能 `parallel`（アプリと pma-io で有効）のときは rayon で CPU の数だけ同時に計算し、
//! 無いとき（wasm など）は同じ順に1つずつ計算する。どちらでも結果は同じ並び・同じ値に
//! なる（計算は要素ごとに独立で、集めるときに元の順に並べる）。
//!
//! 進み具合と中止は [`batches`] の区切りごとに確かめる。区切りは CPU の数なので、
//! 同時に持つ途中の画像もその数までに収まる（1枚ずつ流していた書き出しのメモリを
//! 大きく増やさない）。

use std::ops::Range;

#[cfg(feature = "parallel")]
use rayon::prelude::*;

/// 同時に計算する数（並列でなければ 1）。
pub fn width() -> usize {
    #[cfg(feature = "parallel")]
    {
        rayon::current_num_threads().max(1)
    }
    #[cfg(not(feature = "parallel"))]
    {
        1
    }
}

/// `items` の各要素へ `f` をかけ、同じ順の結果を返す。
pub fn map<T, R, F>(items: &[T], f: F) -> Vec<R>
where
    T: Sync,
    R: Send,
    F: Fn(&T) -> R + Sync + Send,
{
    #[cfg(feature = "parallel")]
    {
        items.par_iter().map(f).collect()
    }
    #[cfg(not(feature = "parallel"))]
    {
        items.iter().map(f).collect()
    }
}

/// `0..n` の各番号へ `f` をかけ、同じ順の結果を返す。
pub fn map_range<R, F>(range: Range<usize>, f: F) -> Vec<R>
where
    R: Send,
    F: Fn(usize) -> R + Sync + Send,
{
    #[cfg(feature = "parallel")]
    {
        range.into_par_iter().map(f).collect()
    }
    #[cfg(not(feature = "parallel"))]
    {
        range.map(f).collect()
    }
}

/// `items` の各要素へ `f` をかけ、最初の（並びで先の）失敗か、同じ順の結果を返す。
pub fn try_map<T, R, E, F>(items: &[T], f: F) -> Result<Vec<R>, E>
where
    T: Sync,
    R: Send,
    E: Send,
    F: Fn(&T) -> Result<R, E> + Sync + Send,
{
    // rayon の collect::<Result<..>> は先に見つかった失敗を返し、並びで先とは限らない。
    // 1つずつ計算したときと同じ失敗を返すため、全部集めてから順に見る。
    map(items, f).into_iter().collect()
}

/// `data` を `chunk` 個ずつに分け、それぞれへ `f` をかける（区切りの位置は並列でも同じ）。
pub fn for_each_chunk_mut<T, F>(data: &mut [T], chunk: usize, f: F)
where
    T: Send,
    F: Fn(&mut [T]) + Sync + Send,
{
    let chunk = chunk.max(1);
    #[cfg(feature = "parallel")]
    {
        data.par_chunks_mut(chunk).for_each(f);
    }
    #[cfg(not(feature = "parallel"))]
    {
        data.chunks_mut(chunk).for_each(f);
    }
}

/// `0..total` を [`width`] 個ずつの区切りにする（進み具合・中止を確かめる単位）。
pub fn batches(total: usize) -> impl Iterator<Item = Range<usize>> {
    let step = width();
    (0..total)
        .step_by(step)
        .map(move |start| start..(start + step).min(total))
}

/// テスト用：`f` を1つずつ（1スレッド）と並列（4スレッド）で走らせた結果。
/// 機能 `parallel` が無ければ2回とも1つずつ。
#[doc(hidden)]
pub fn sequential_and_parallel<R: Send>(f: impl Fn() -> R + Sync + Send) -> (R, R) {
    #[cfg(feature = "parallel")]
    {
        let pool = |threads| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .expect("スレッドの池")
        };
        (pool(1).install(&f), pool(4).install(&f))
    }
    #[cfg(not(feature = "parallel"))]
    {
        (f(), f())
    }
}

/// 並列と1つずつの比べのテストに使う文書：1レイヤー・コマごとに違う絵。
/// `numbers[f]` がコマ f の絵の番号（同じ番号は同じ絵を共有する）。
#[cfg(test)]
pub(crate) fn test_document(
    width: usize,
    height: usize,
    numbers: &[i64],
) -> crate::document::model::Document {
    use serde_json::{json, Value};
    let count = numbers.iter().copied().max().unwrap_or(0) as usize;
    let images: Vec<crate::image::RgbaImage> = (0..count)
        .map(|seed| {
            let mut pixels = vec![0u8; width * height * 4];
            for (i, px) in pixels.chunks_exact_mut(4).enumerate() {
                let v = (i * 7 + seed * 13 + i / width * 3) % 11;
                let rgb = match v {
                    0..=3 => [200, 30, 30],
                    4..=6 => [20, 40, 220],
                    7 => [0, 0, 0],
                    8 => [255, 255, 255],
                    _ => continue,
                };
                px.copy_from_slice(&[rgb[0], rgb[1], rgb[2], 200 + (v as u8) * 5]);
            }
            crate::image::RgbaImage::from_rgba(width, height, &pixels).unwrap()
        })
        .collect();
    let cells: Vec<Value> = (0..count)
        .map(|i| json!([i + 1, {"image": i, "initial_image": null, "cell_name": null}]))
        .collect();
    let frames: Vec<Value> = numbers
        .iter()
        .map(|n| {
            json!({"duration": 1, "positions": [{
                "has_content": true, "is_blank_key": false, "sequence_number": n,
                "sequence_only": false, "blank_start": false, "tween": null,
                "tween_member": null, "local": null, "content_origin": null,
                "v1_position": null, "dense_import": null, "length_imported": null,
                "resolve_source": null, "legacy_missing": false,
            }]})
        })
        .collect();
    let value = json!({
        "width": width, "height": height, "current_frame": 0, "active_layer": 0,
        "tracks": [{"settings": {
            "name": "A", "visible": true, "opacity": 1.0, "alpha_locked": false,
            "is_paper": false, "is_draft": false, "color_filter_enabled": false,
            "color_filter_rgb": null,
        }, "hints": [], "cells": cells}],
        "frames": frames,
    });
    crate::document::model::Document::from_graph(&value, &images).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_keep_the_order() {
        let items: Vec<usize> = (0..1000).collect();
        assert_eq!(
            map(&items, |&i| i * 3),
            (0..1000).map(|i| i * 3).collect::<Vec<_>>()
        );
        assert_eq!(map_range(5..9, |i| i + 1), [6, 7, 8, 9]);
    }

    #[test]
    fn first_failure_in_order_wins() {
        let items: Vec<usize> = (0..200).collect();
        let result = try_map(&items, |&i| if i % 50 == 49 { Err(i) } else { Ok(i) });
        assert_eq!(result, Err(49));
        assert_eq!(
            try_map(&items[..10], |&i| Ok::<_, ()>(i)).unwrap().len(),
            10
        );
    }

    #[test]
    fn pools_set_the_width() {
        let (one, four) = sequential_and_parallel(width);
        assert_eq!(one, 1);
        assert_eq!(four, if cfg!(feature = "parallel") { 4 } else { 1 });
    }

    #[test]
    fn batches_cover_everything_once() {
        let covered: Vec<usize> = batches(23).flatten().collect();
        assert_eq!(covered, (0..23).collect::<Vec<_>>());
        assert!(batches(23).all(|b| !b.is_empty() && b.len() <= width()));
        assert_eq!(batches(0).count(), 0);
    }
}
