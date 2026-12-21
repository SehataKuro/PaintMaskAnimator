//! 合成の単体テスト。Qt との画素の突き合わせは tests/test_core_compose_compare.py。

use serde_json::{json, Value};

use super::*;
use crate::document::model::Document;
use crate::image::RgbaImage;

fn settings(name: &str, opacity: f64) -> Value {
    json!({
        "name": name, "visible": true, "opacity": opacity, "alpha_locked": false,
        "is_paper": false, "is_draft": false, "color_filter_enabled": false,
        "color_filter_rgb": null,
    })
}

fn position(number: Option<i64>) -> Value {
    json!({
        "has_content": number.is_some(), "is_blank_key": false, "sequence_number": number,
        "sequence_only": false, "blank_start": false, "tween": null, "tween_member": null,
        "local": null, "content_origin": null, "v1_position": null, "dense_import": null,
        "length_imported": null, "resolve_source": null, "legacy_missing": false,
    })
}

fn solid(width: usize, height: usize, pixel: [u8; 4]) -> RgbaImage {
    RgbaImage::from_rgba(width, height, &pixel.repeat(width * height)).unwrap()
}

/// 2列・3コマ。下の列は番号1を3コマ保持、上の列は 1, 未使用, 2。
fn document(lower: [u8; 4], upper: [u8; 4], upper_opacity: f64) -> Document {
    let images = vec![
        solid(3, 2, lower),
        solid(3, 2, upper),
        solid(3, 2, [0, 0, 255, 255]),
    ];
    let cell = |image: usize| json!({"image": image, "initial_image": null, "cell_name": null});
    let value = json!({
        "width": 3, "height": 2, "current_frame": 0, "active_layer": 1,
        "tracks": [
            {"settings": settings("A", 1.0), "hints": [], "cells": [[1, cell(0)]]},
            {"settings": settings("B", upper_opacity), "hints": [],
             "cells": [[1, cell(1)], [2, cell(2)]]},
        ],
        "frames": [
            {"duration": 1, "positions": [position(Some(1)), position(Some(1))]},
            {"duration": 1, "positions": [position(Some(1)), position(None)]},
            {"duration": 1, "positions": [position(Some(1)), position(Some(2))]},
        ],
    });
    Document::from_graph(&value, &images).unwrap()
}

#[test]
fn frame_layers_follow_held_and_empty_cells() {
    let doc = document([255, 0, 0, 255], [0, 255, 0, 128], 1.0);
    let layers = frame_layers(&doc, 1).unwrap();
    assert_eq!(layers[0].unwrap().key_frame, 0);
    assert!(layers[1].is_none());
    let layers = frame_layers(&doc, 2).unwrap();
    assert_eq!(layers[1].unwrap().key_frame, 2);
    // 範囲外のコマは最後のコマへ寄せる。
    assert_eq!(frame_layers(&doc, 99).unwrap()[1].unwrap().key_frame, 2);
}

#[test]
fn composite_matches_qt_source_over() {
    let doc = document([255, 0, 0, 255], [0, 255, 0, 128], 0.5);
    let image = composite(&doc, 0, &DisplayOptions::default(), Background::White).unwrap();
    // 緑 (0,128,0,128) に定数アルファ 127 → (0,64,0,64)、赤の上へ重ねる。
    let expected = {
        let mut dst = [255, 0, 0, 255];
        pixel::blend(&mut dst, [0, 128, 0, 128], 127);
        dst
    };
    assert_eq!(&image.pixels()[..4], &expected);
    assert_eq!(expected, [191, 64, 0, 255]);
    let empty = composite(&doc, 1, &DisplayOptions::default(), Background::Transparent).unwrap();
    assert_eq!(&empty.pixels()[..4], &[255, 0, 0, 255]);
}

#[test]
fn composite_rect_is_a_crop_of_the_full_composite() {
    let doc = document([255, 0, 0, 200], [0, 255, 0, 128], 0.7);
    let options = DisplayOptions {
        visible_colors: Some(vec![(0, 255, 0)]),
        ..DisplayOptions::default()
    };
    let full = composite(&doc, 0, &options, Background::White).unwrap();
    let rect = Rect {
        x: 1,
        y: 1,
        width: 2,
        height: 1,
    };
    let part = composite_rect(&doc, 0, &options, Background::White, rect).unwrap();
    assert_eq!(part, full.crop(rect).unwrap());
    let outside = Rect {
        x: 2,
        y: 0,
        width: 2,
        height: 1,
    };
    assert!(composite_rect(&doc, 0, &options, Background::White, outside).is_err());
}

#[test]
fn palette_filter_applies_only_to_the_active_layer() {
    let doc = document([255, 0, 0, 255], [0, 255, 0, 255], 1.0);
    let options = DisplayOptions {
        visible_colors: Some(vec![(255, 0, 0)]),
        ..DisplayOptions::default()
    };
    // アクティブは上の列。緑は見えず、下の赤が見える。
    let image = composite(&doc, 0, &options, Background::Transparent).unwrap();
    assert_eq!(&image.pixels()[..4], &[255, 0, 0, 255]);
    let lower = layer_image(&doc, 0, 0, &options).unwrap().unwrap();
    assert_eq!(&lower.image.pixels()[..4], &[255, 0, 0, 255]);
    let remap = DisplayOptions {
        color_remap: vec![((0, 255, 0), (1, 2, 3))],
        ..DisplayOptions::default()
    };
    let image = composite(&doc, 0, &remap, Background::Transparent).unwrap();
    assert_eq!(&image.pixels()[..4], &[1, 2, 3, 255]);
}

#[test]
fn silhouette_blackens_all_but_paper() {
    let doc = document([255, 0, 0, 255], [0, 255, 0, 128], 1.0);
    let options = DisplayOptions {
        silhouette: true,
        ..DisplayOptions::default()
    };
    let upper = layer_image(&doc, 0, 1, &options).unwrap().unwrap();
    assert_eq!(&upper.image.pixels()[..4], &[0, 0, 0, 128]);
}

#[test]
fn view_preview_changes_only_the_view() {
    let doc = document([100, 0, 0, 255], [0, 0, 0, 0], 1.0);
    let view = ViewOptions {
        preview: ViewPreview {
            exposure: 1.0,
            ..ViewPreview::default()
        },
        ..ViewOptions::default()
    };
    let mut mapping = MapColorMapping::new();
    let options = DisplayOptions::default();
    let shown = view_composite(
        &doc,
        0,
        &options,
        &view,
        &mut mapping,
        Background::White,
        None,
    )
    .unwrap();
    assert_eq!(&shown.pixels()[..4], &[200, 0, 0, 255]);
    let exported = composite(&doc, 0, &options, Background::White).unwrap();
    assert_eq!(&exported.pixels()[..4], &[100, 0, 0, 255]);
}

#[test]
fn display_frame_shrinks_each_layer() {
    let doc = document([255, 0, 0, 255], [0, 255, 0, 255], 1.0);
    let mut mapping = MapColorMapping::new();
    let target = DisplayTarget {
        width: 1,
        height: 1,
        mode: ShrinkMode::KeepLines,
        flip_horizontal: true,
        flip_vertical: false,
    };
    let image = display_frame(
        &doc,
        0,
        &DisplayOptions::default(),
        &ViewOptions::default(),
        &mut mapping,
        Background::White,
        target,
        None,
    )
    .unwrap();
    assert_eq!((image.width(), image.height()), (1, 1));
    assert_eq!(image.pixels(), &[0, 255, 0, 255]);
}

#[test]
fn onion_skips_held_frames_and_fades_by_distance() {
    let doc = document([255, 0, 0, 255], [0, 255, 0, 255], 1.0);
    // 上の列（アクティブ）だけ。コマ1は未使用なので飛ばす。
    assert_eq!(
        onion_frame_indices(&doc, 0, 1, false, 1, 3).unwrap(),
        vec![2]
    );
    // 全レイヤーなら、コマ1は下の列だけが見える別の絵。
    assert_eq!(
        onion_frame_indices(&doc, 0, 1, true, 1, 3).unwrap(),
        vec![1, 2]
    );
    let mut settings = OnionSettings::default();
    settings.next.count = 2;
    settings.next.levels = vec![100.0];
    let draws = onion_draws(&doc, 0, &DisplayOptions::default(), &settings).unwrap();
    assert_eq!(draws.len(), 2);
    // 遠い絵から描く。2枚目は 1 - (1/2)*0.55 の濃さ。
    assert_eq!((draws[0].frame, draws[0].distance), (2, 2));
    assert!((draws[0].opacity - 0.22 * 0.725).abs() < 1e-12);
    assert_eq!((draws[1].frame, draws[1].opacity), (1, 0.22));
}

#[test]
fn tinted_onion_colors_by_luminance() {
    let doc = document([255, 255, 255, 255], [0, 0, 0, 0], 1.0);
    let onion = tinted_onion_image(
        &doc,
        0,
        &DisplayOptions::default(),
        (10, 20, 30),
        true,
        None,
        true,
        None,
    )
    .unwrap();
    // 白は輝度1で白のまま。
    assert_eq!(&onion.pixels()[..4], &[255, 255, 255, 255]);
    let small = tinted_onion_image(
        &doc,
        0,
        &DisplayOptions::default(),
        (10, 20, 30),
        false,
        Some(&[]),
        false,
        Some((2, 1)),
    )
    .unwrap();
    assert_eq!(small.pixels(), &[0; 8]);
}

#[test]
fn banded_tinted_onion_matches_the_whole_image() {
    // 半透明や色の混ざった絵を2枚重ねる（帯の数より高い絵）。
    let (w, h) = (37, 41);
    let image = |seed: usize| {
        let bytes: Vec<u8> = (0..w * h)
            .flat_map(|i| {
                let v = i * 7 + seed * 13;
                [
                    (v % 251) as u8,
                    (v * 3 % 253) as u8,
                    (v * 5 % 255) as u8,
                    (v * 11 % 256) as u8,
                ]
            })
            .collect();
        RgbaImage::from_rgba(w, h, &bytes).unwrap()
    };
    let cell = |image: usize| json!({"image": image, "initial_image": null, "cell_name": null});
    let value = json!({
        "width": w, "height": h, "current_frame": 0, "active_layer": 1,
        "tracks": [
            {"settings": settings("A", 1.0), "hints": [], "cells": [[1, cell(0)]]},
            {"settings": settings("B", 0.6), "hints": [], "cells": [[1, cell(1)]]},
        ],
        "frames": [{"duration": 1, "positions": [position(Some(1)), position(Some(1))]}],
    });
    let doc = Document::from_graph(&value, &[image(1), image(2)]).unwrap();
    let sources = layers::Sources::new(&doc).unwrap();
    let options = DisplayOptions::default();
    let selected = [(7u8, 21u8, 35u8)];
    for (color_enabled, selected, all_layers) in [
        (true, None, true),
        (false, None, false),
        (true, Some(&selected[..]), true),
    ] {
        let args = (
            &doc,
            &sources,
            0,
            &options,
            (200, 40, 90),
            color_enabled,
            selected,
            all_layers,
        );
        let banded = onion::tinted_banded(
            args.0,
            args.1,
            args.2,
            args.3,
            args.4,
            args.5,
            args.6,
            args.7,
            Some((w, h)),
        )
        .unwrap()
        .expect("帯に分けて作れる");
        let whole = onion::tinted_whole(
            args.0,
            args.1,
            args.2,
            args.3,
            args.4,
            args.5,
            args.6,
            args.7,
            Some((w, h)),
        )
        .unwrap();
        assert_eq!(
            banded.pixels(),
            whole.pixels(),
            "{color_enabled} {all_layers}"
        );
    }
}

/// 大半が透明な絵（透明な画素の RGB にも値が入っている）の2列・3コマ。
fn sparse_document() -> Document {
    let sparse = |painted: &[(usize, usize, [u8; 4])]| {
        let (w, h) = (6, 5);
        let mut bytes = [9, 200, 30, 0].repeat(w * h);
        for &(x, y, pixel) in painted {
            bytes[(y * w + x) * 4..][..4].copy_from_slice(&pixel);
        }
        RgbaImage::from_rgba(w, h, &bytes).unwrap()
    };
    let images = vec![
        sparse(&[(1, 1, [255, 0, 0, 255]), (2, 3, [0, 0, 255, 90])]),
        sparse(&[(4, 0, [0, 255, 0, 200]), (5, 4, [0, 255, 0, 255])]),
        sparse(&[]),
    ];
    let cell = |image: usize| json!({"image": image, "initial_image": null, "cell_name": null});
    let value = json!({
        "width": 6, "height": 5, "current_frame": 0, "active_layer": 1,
        "tracks": [
            {"settings": settings("A", 1.0), "hints": [], "cells": [[1, cell(0)]]},
            {"settings": settings("B", 0.6), "hints": [],
             "cells": [[1, cell(1)], [2, cell(2)]]},
        ],
        "frames": [
            {"duration": 1, "positions": [position(Some(1)), position(Some(1))]},
            {"duration": 1, "positions": [position(Some(1)), position(None)]},
            {"duration": 1, "positions": [position(Some(1)), position(Some(2))]},
        ],
    });
    Document::from_graph(&value, &images).unwrap()
}

#[test]
fn painted_bounds_cover_only_the_painted_pixels() {
    let doc = sparse_document();
    let image = |layer: usize, frame: usize| {
        frame_layers(&doc, frame).unwrap()[layer]
            .unwrap()
            .image
            .unwrap()
            .clone()
    };
    let rect = |x, y, width, height| Rect {
        x,
        y,
        width,
        height,
    };
    assert_eq!(image(0, 0).painted_bounds(), Some(rect(1, 1, 2, 3)));
    assert_eq!(image(1, 0).painted_bounds(), Some(rect(4, 0, 2, 5)));
    assert_eq!(image(1, 2).painted_bounds(), None);
    // 2回目は控えから（同じ値）。
    assert_eq!(image(0, 0).painted_bounds(), Some(rect(1, 1, 2, 3)));
}

/// 透明な所を飛ばした合成が、レイヤーの全体を重ねたものと同じ。
#[test]
fn skipping_transparent_areas_does_not_change_the_composite() {
    let doc = sparse_document();
    let all = |frame: usize, options: &DisplayOptions, background: Background| {
        let mut result = PremulImage::filled(6, 5, background.pixel()).unwrap();
        for layer in 0..2 {
            if let Some(image) = layer_image(&doc, frame, layer, options).unwrap() {
                result.draw(&image.image, image.x as i64, image.y as i64, image.opacity);
            }
        }
        result
    };
    let cases = [
        DisplayOptions::default(),
        DisplayOptions {
            silhouette: true,
            ..DisplayOptions::default()
        },
        DisplayOptions {
            color_remap: vec![((9, 200, 30), (1, 2, 3)), ((0, 255, 0), (7, 7, 7))],
            ..DisplayOptions::default()
        },
        DisplayOptions {
            visible_colors: Some(vec![(9, 200, 30)]),
            ..DisplayOptions::default()
        },
    ];
    for options in &cases {
        for background in [Background::White, Background::Transparent] {
            for frame in 0..3 {
                let shown = composite(&doc, frame, options, background).unwrap();
                assert_eq!(shown, all(frame, options, background), "コマ {frame}");
                let rect = Rect {
                    x: 2,
                    y: 1,
                    width: 3,
                    height: 4,
                };
                let part = composite_rect(&doc, frame, options, background, rect).unwrap();
                assert_eq!(part, shown.crop(rect).unwrap(), "コマ {frame} の一部");
            }
        }
    }
}

#[test]
fn writing_straight_in_place_matches_converting() {
    let doc = sparse_document();
    let image = composite(&doc, 0, &DisplayOptions::default(), Background::Transparent).unwrap();
    let mut out = vec![0; image.pixels().len()];
    image.write_straight(&mut out);
    assert_eq!(out, image.to_straight_bytes());
    let made = RgbaImage::from_rgba_vec(6, 5, out.clone()).unwrap();
    assert_eq!(made.rgba(), &out[..]);
    assert!(RgbaImage::from_rgba_vec(6, 4, out).is_err());
}

/// 大半が透明な絵でも、帯に分けて透明な所を飛ばした色付きのオニオンが、1枚のまま作ったものと同じ。
#[test]
fn tinted_onion_skipping_transparent_areas_matches_the_whole_image() {
    let doc = sparse_document();
    let sources = layers::Sources::new(&doc).unwrap();
    let options = DisplayOptions::default();
    let selected = [(0u8, 255u8, 0u8), (9, 200, 30)];
    for frame in 0..3 {
        for (color_enabled, selected, all_layers) in [
            (true, None, true),
            (false, None, true),
            (true, Some(&selected[..]), true),
            (true, None, false),
        ] {
            let make = |banded: bool| {
                if banded {
                    onion::tinted_banded(
                        &doc,
                        &sources,
                        frame,
                        &options,
                        (200, 40, 90),
                        color_enabled,
                        selected,
                        all_layers,
                        Some((6, 5)),
                    )
                    .unwrap()
                    .expect("帯に分けて作れる")
                } else {
                    onion::tinted_whole(
                        &doc,
                        &sources,
                        frame,
                        &options,
                        (200, 40, 90),
                        color_enabled,
                        selected,
                        all_layers,
                        Some((6, 5)),
                    )
                    .unwrap()
                }
            };
            assert_eq!(
                make(true).pixels(),
                make(false).pixels(),
                "コマ {frame} {color_enabled} {all_layers}"
            );
        }
    }
}

#[test]
fn drawing_in_parallel_matches_drawing() {
    let premul = |w: usize, h: usize, seed: usize| {
        let bytes: Vec<u8> = (0..w * h)
            .flat_map(|i| {
                let v = i * 7 + seed * 13;
                let a = (v * 11 % 256) as u8;
                pixel::premultiply([(v % 251) as u8, (v * 3 % 253) as u8, (v * 5 % 255) as u8, a])
            })
            .collect();
        PremulImage::from_premultiplied(w, h, bytes).unwrap()
    };
    let base = premul(37, 41, 1);
    let src = premul(13, 9, 2);
    for (x, y) in [(0, 0), (5, 7), (-4, -3), (30, 36), (40, 0), (-20, 5)] {
        for opacity in [1.0, 0.6] {
            let mut expected = base.clone();
            expected.draw(&src, x, y, opacity);
            let mut parallel = base.clone();
            parallel.draw_parallel(&src, x, y, opacity);
            assert_eq!(parallel, expected, "({x}, {y}) {opacity}");
        }
    }
}

/// 色を付ける前の絵に後から色を付けても、色付きのオニオンと1画素も違わない。
#[test]
fn tinting_the_onion_base_matches_the_tinted_onion() {
    let doc = sparse_document();
    let options = DisplayOptions::default();
    let selected = [(0u8, 255u8, 0u8), (9, 200, 30)];
    for frame in 0..3 {
        for all_layers in [true, false] {
            let base = onion::onion_base(&doc, frame, &options, all_layers, Some((6, 5)))
                .unwrap()
                .expect("帯に分けて作れる");
            for (color, color_enabled, selected) in [
                ((200, 40, 90), true, None),
                ((10, 90, 250), false, None),
                ((200, 40, 90), true, Some(&selected[..])),
            ] {
                let tinted = onion::tinted_onion_image(
                    &doc,
                    frame,
                    &options,
                    color,
                    color_enabled,
                    selected,
                    all_layers,
                    Some((6, 5)),
                )
                .unwrap();
                assert_eq!(
                    onion::tint_onion(&base, color, color_enabled, selected),
                    tinted,
                    "コマ {frame} {all_layers} {color_enabled}"
                );
            }
        }
    }
    // 画面用の大きさが違えば作らない。
    assert!(onion::onion_base(&doc, 0, &options, true, Some((3, 2)))
        .unwrap()
        .is_none());
}

/// 色ごとに覚えて使い回しても、1画素ずつ色を付けたのと同じ。
#[test]
fn memoized_onion_tint_matches_tinting_each_pixel() {
    // 同じ色の面（使い回す）と、同じ升に入る違う色（入れ替わる）を混ぜる。
    let mut pixels = Vec::new();
    for i in 0..20_000u32 {
        let v = if i % 7 < 4 {
            1234
        } else {
            i.wrapping_mul(2_654_435_761)
        };
        let a = (v >> 24) as u8;
        pixels.extend(pixel::premultiply([
            v as u8,
            (v >> 8) as u8,
            (v >> 16) as u8,
            a,
        ]));
    }
    let image = PremulImage::from_premultiplied(100, 200, pixels).unwrap();
    let selected = [(10u8, 20u8, 30u8)];
    for (color, enabled, selected) in [
        ((200, 40, 90), true, None),
        ((10, 90, 250), false, None),
        ((200, 40, 90), true, Some(&selected[..])),
    ] {
        let tinted = onion::tint_onion(&image, color, enabled, selected);
        let set: Option<rustc_hash::FxHashSet<_>> = selected.map(|s| s.iter().copied().collect());
        for (out, input) in tinted
            .pixels()
            .chunks_exact(4)
            .zip(image.pixels().chunks_exact(4))
        {
            let mut expected = [0u8; 4];
            if input != [0; 4] {
                let mut straight = pixel::unpremultiply([input[0], input[1], input[2], input[3]]);
                crate::display::tint_onion_pixel(&mut straight, color, enabled, set.as_ref());
                expected = pixel::premultiply(straight);
            }
            assert_eq!(out, expected);
        }
    }
}
