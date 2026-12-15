use super::*;
use crate::session::{Point, StrokeTool};
use std::path::Path;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../fixtures/projects/v2")
        .join(name)
}

/// 見本を開いて使用色を数えた Session。
fn opened(name: &str) -> Session {
    let mut s = Session::empty(64, 64);
    s.open(&fixture(name)).unwrap();
    sync(&mut s);
    s
}

/// 背景以外で2色以上ある見本のレイヤーを選ぶ。
fn with_two_colors() -> (Session, Rgb, Rgb) {
    for name in [
        "basic-bank-sheet.pman",
        "paper-draft.pman",
        "tween-initial-display.pman",
        "pending-compat.pman",
    ] {
        let mut s = opened(name);
        let layers = s.project.as_ref().unwrap().document.track_order().len();
        for layer in 0..layers {
            let p = s.project.as_mut().unwrap();
            let (frame, _) = crate::session::current_index(&p.document);
            p.document.set_selection_index(frame, layer).unwrap();
            s.touch_structure();
            sync(&mut s);
            let colors = s.colors.palette.ordered_non_background();
            if colors.len() >= 2 {
                return (s, colors[0], colors[1]);
            }
        }
    }
    panic!("2色以上ある見本のレイヤーが無い");
}

fn undo_labels(s: &Session) -> Vec<String> {
    s.history().undo
}

#[test]
fn opening_scans_the_selected_layer() {
    let (s, a, b) = with_two_colors();
    let view = s.palette_view();
    assert!(view.loaded);
    assert!(matches!(
        &view.rows[0],
        RowView::Color {
            background: true,
            ..
        }
    ));
    assert!(s.colors.palette.contains(a) && s.colors.palette.contains(b));
    assert_eq!(
        view.count_text,
        format!("{}色", s.colors.palette.colors().len())
    );
}

#[test]
fn reorder_is_recorded_and_undone_with_the_palette_state() {
    let (mut s, a, b) = with_two_colors();
    let before = s.colors.palette.colors().to_vec();
    let out = s
        .palette_op(PaletteOp::Drop {
            dragged: rgb3(b),
            target: rgb3(a),
            ratio: 0.1,
        })
        .unwrap();
    assert!(out.changed);
    assert_eq!(undo_labels(&s).last().unwrap(), "使用色の並べ替え");
    assert_ne!(s.colors.palette.colors(), &before[..]);
    s.undo().unwrap();
    sync(&mut s);
    assert_eq!(s.colors.palette.colors(), &before[..]);
    s.redo().unwrap();
    sync(&mut s);
    assert_ne!(s.colors.palette.colors(), &before[..]);
}

#[test]
fn visibility_drives_the_canvas_display_options() {
    let (mut s, a, _) = with_two_colors();
    assert_eq!(s.colors.display, DisplayOptions::default());
    s.palette_op(PaletteOp::SweepBegin {
        column: ColumnArg::Visibility,
        rgb: rgb3(a),
        checked: false,
    })
    .unwrap();
    s.palette_op(PaletteOp::SweepEnd).unwrap();
    assert_eq!(undo_labels(&s).last().unwrap(), "表示の一括切り替え");
    let synced = sync(&mut s);
    assert!(synced.display);
    let visible = s.colors.display.visible_colors.clone().unwrap();
    assert!(!visible.contains(&a));
    s.palette_op(PaletteOp::ShowAll).unwrap();
    assert_eq!(undo_labels(&s).last().unwrap(), "全表示");
    sync(&mut s);
    assert_eq!(s.colors.display.visible_colors, None);
}

#[test]
fn replacement_preview_remaps_only_in_replace_mode() {
    let (mut s, a, _) = with_two_colors();
    s.palette_op(PaletteOp::SetReplacement {
        targets: vec![rgb3(a)],
        color: [1, 2, 3],
    })
    .unwrap();
    assert_eq!(undo_labels(&s).last().unwrap(), "置換色を設定");
    sync(&mut s);
    assert!(s.colors.display.color_remap.is_empty());
    s.palette_op(PaletteOp::ReplaceMode { on: true }).unwrap();
    sync(&mut s);
    assert_eq!(s.colors.display.color_remap, vec![(a, (1, 2, 3))]);
    s.palette_op(PaletteOp::ReplacementPreview { on: false })
        .unwrap();
    sync(&mut s);
    assert!(s.colors.display.color_remap.is_empty());
}

#[test]
fn merge_into_focus_rewrites_pixels_and_undo_restores_rows() {
    let (mut s, a, b) = with_two_colors();
    let order = s.colors.palette.colors().to_vec();
    s.palette_op(PaletteOp::Click {
        rgb: rgb3(b),
        shift: false,
        ctrl: true,
    })
    .unwrap();
    // 行のクリックは選択も変えるので、統合の先（フォーカス）は Ctrl＋クリックで足した色。
    s.palette_op(PaletteOp::Click {
        rgb: rgb3(a),
        shift: false,
        ctrl: true,
    })
    .unwrap();
    assert!(s.palette_view().can_merge);
    let out = s.palette_op(PaletteOp::Merge).unwrap();
    assert!(out.changed, "{:?}", out.message);
    assert!(out
        .message
        .unwrap()
        .ends_with("ピクセルへ色統合を適用しました。"));
    assert_eq!(undo_labels(&s).last().unwrap(), "色統合");
    sync(&mut s);
    assert!(!s.colors.palette.contains(b));
    assert_eq!(s.colors.palette.focus(), Some(a));
    s.undo().unwrap();
    sync(&mut s);
    assert_eq!(s.colors.palette.colors(), &order[..]);
}

#[test]
fn delete_turns_pixels_transparent() {
    let (mut s, a, _) = with_two_colors();
    let out = s.palette_op(PaletteOp::Delete { rgb: rgb3(a) }).unwrap();
    assert!(out.changed);
    assert_eq!(out.message.unwrap(), "1色を #FFFFFF へ統合しました。");
    assert_eq!(undo_labels(&s).last().unwrap(), "色削除");
    sync(&mut s);
    assert!(!s.colors.palette.contains(a));
}

/// 選択レイヤーの今のコマの絵の1画素。
fn layer_pixel(s: &Session, x: usize, y: usize) -> [u8; 4] {
    let doc = &s.project.as_ref().unwrap().document;
    let (frame, layer) = crate::session::current_index(doc);
    let layers = pma_core::compose::frame_layers(doc, frame).unwrap();
    let image = layers[layer].as_ref().unwrap().image.unwrap();
    let i = (y * image.width() + x) * 4;
    image.rgba()[i..i + 4].try_into().unwrap()
}

#[test]
fn locked_color_is_protected_from_the_brush() {
    let mut s = opened("basic-bank-sheet.pman");
    let (w, h) = (s.display.width(), s.display.height());
    let (cx, cy) = (w / 2, h / 2);
    let tool = |color| StrokeTool {
        size: Some(9.0),
        color: Some(color),
        eraser: false,
        stabilizer: Some(0),
        zoom: 1.0,
    };
    let pt = |x: usize, y: usize| Point {
        x: x as f64 + 0.5,
        y: y as f64 + 0.5,
        pressure: 1.0,
        pen: false,
        time: 0.0,
    };
    // 赤い点を描き、使用色に赤が出る。
    s.stroke_begin(&tool([255, 0, 0]), pt(cx, cy)).unwrap();
    s.stroke_end(None).unwrap();
    sync(&mut s);
    assert!(s.colors.palette.contains((255, 0, 0)));
    assert_eq!(layer_pixel(&s, cx, cy), [255, 0, 0, 255]);
    // 赤に鍵をかけると、同じところへ青を描いても赤のまま。
    s.palette_op(PaletteOp::SweepBegin {
        column: ColumnArg::Lock,
        rgb: [255, 0, 0],
        checked: true,
    })
    .unwrap();
    s.palette_op(PaletteOp::SweepEnd).unwrap();
    assert_eq!(undo_labels(&s).last().unwrap(), "マスクの一括切り替え");
    // 描ける範囲は sync でツールのマスク色の絞り込みになる（ブラシ・塗りと同じ1か所）。
    sync(&mut s);
    let filter = s.tools.mask_filter.clone().unwrap();
    assert!(!filter.colors.contains(&[255, 0, 0]) && filter.background);
    s.stroke_begin(&tool([0, 0, 255]), pt(cx, cy)).unwrap();
    s.stroke_end(None).unwrap();
    assert_eq!(layer_pixel(&s, cx, cy), [255, 0, 0, 255]);
    // 鍵を外せば描ける。
    s.palette_op(PaletteOp::UnlockAll).unwrap();
    sync(&mut s);
    assert!(s.tools.mask_filter.is_none());
    s.stroke_begin(&tool([0, 0, 255]), pt(cx, cy)).unwrap();
    s.stroke_end(None).unwrap();
    assert_eq!(layer_pixel(&s, cx, cy), [0, 0, 255, 255]);
}

#[test]
fn metadata_round_trips_drawing_colors_categories_and_chart() {
    let (mut s, a, b) = with_two_colors();
    // 描画色の正本はツールの設定。
    s.tools.settings.color_sub = [1, 2, 3];
    s.tools.settings.color_mode = "transparent".into();
    s.tools.settings.background_color = [10, 20, 30];
    s.palette_op(PaletteOp::CreateCategory { name: "線".into() })
        .unwrap();
    s.palette_op(PaletteOp::DropToCategory {
        dragged: rgb3(a),
        name: "線".into(),
    })
    .unwrap();
    s.palette_op(PaletteOp::Drop {
        dragged: rgb3(b),
        target: rgb3(a),
        ratio: 0.5,
    })
    .unwrap();
    s.colors.chart_op(ChartOp::Capture).unwrap();
    let mut metadata = s.project.as_ref().unwrap().metadata.clone();
    s.colors.store(&s.tools.settings, &mut metadata);
    let mut settings = crate::tools::Settings::default();
    drawing_from_metadata(&metadata, &mut settings);
    assert_eq!(settings.color_sub, [1, 2, 3]);
    assert_eq!(settings.color_mode, "transparent");
    assert_eq!(settings.background_color, [10, 20, 30]);
    assert_eq!(
        canvas_background(&settings),
        Background::Color([10, 20, 30])
    );
    let mut again = ColorUi::from_metadata(&metadata);
    assert_eq!(again.chart, s.colors.chart);
    again
        .palette
        .set_colors(&s.colors.palette.ordered_non_background(), false);
    again
        .palette
        .restore_categories(again.pending_categories.as_ref());
    assert_eq!(again.palette.category_of(a), Some("線"));
}

#[test]
fn edit_filter_follows_selection_and_locks() {
    let (mut s, a, b) = with_two_colors();
    assert!(edit_filter(&s.colors.palette).is_none());
    // a だけ選ぶ：a の上にだけ描ける（背景は選んでいないので描けない）。
    s.colors.palette.select_only(a);
    let f = edit_filter(&s.colors.palette).unwrap();
    assert_eq!(f.colors, vec![rgb3(a)]);
    assert!(!f.background);
    // 背景だけ選ぶ：色の一覧は空でも背景には描ける。
    s.colors.palette.select_only(a);
    s.colors.palette.set_selected(a, false);
    s.colors.palette.set_selected(BACKGROUND, true);
    let f = edit_filter(&s.colors.palette).unwrap();
    assert!(f.colors.is_empty() && f.background);
    // 選択なしで b に鍵：b 以外（背景も）に描ける。
    s.colors.palette.set_selected(BACKGROUND, false);
    s.colors.palette.set_locked(b, true);
    let f = edit_filter(&s.colors.palette).unwrap();
    assert!(f.colors.contains(&rgb3(a)) && !f.colors.contains(&rgb3(b)) && f.background);
}

#[test]
fn chart_view_lists_tiles_and_tags() {
    let (mut s, a, b) = with_two_colors();
    assert!(s.colors.chart_op(ChartOp::Capture).is_err());
    s.palette_op(PaletteOp::Drop {
        dragged: rgb3(b),
        target: rgb3(a),
        ratio: 0.5,
    })
    .unwrap();
    assert_eq!(undo_labels(&s).last().unwrap(), "親子付け");
    let out = s.colors.chart_op(ChartOp::Capture).unwrap();
    assert_eq!(
        out.message.unwrap(),
        "現在の親子付けをカラーチャートへ登録しました（新規 1組）。"
    );
    let view = s.colors.chart_view();
    assert_eq!(view.summary, "1グループ・1子色");
    assert_eq!(view.tiles[0].parent.as_deref(), Some(hex(a).as_str()));
    assert_eq!(view.tags[0].0, "Base");
}

#[test]
fn thousands_separator_matches_python() {
    assert_eq!(thousands(0), "0");
    assert_eq!(thousands(999), "999");
    assert_eq!(thousands(1000), "1,000");
    assert_eq!(thousands(1234567), "1,234,567");
}

#[test]
fn sync_passes_selection_and_replacements_to_paint_and_bucket_replace_shares_the_path() {
    let (mut s, a, b) = with_two_colors();
    s.colors.palette.select_only(a);
    s.colors.palette.set_replacements(&[b], (1, 2, 3));
    sync(&mut s);
    assert_eq!(s.tools.paint.used_selection, vec![rgb3(a)]);
    assert_eq!(s.tools.paint.replacements, vec![(rgb3(b), [1, 2, 3])]);
    // バケツの色置換も使用色パネルと同じ経路・同じ履歴の名前。半透明の画素は Qt と同じく
    // 乗算済みの往復で丸まるので、丸まらない黒へ置き換える。
    let feedback =
        crate::paint_ops::apply_palette_replacements(&mut s, &[(rgb3(a), [0, 0, 0])]).unwrap();
    assert!(feedback.rect.is_some());
    assert_eq!(undo_labels(&s).last().unwrap(), "色置換");
    sync(&mut s);
    assert!(s.colors.palette.contains((0, 0, 0)));
    assert!(!s.colors.palette.contains(a));
}

/// 選択レイヤーの今のコマの絵。
fn layer_pixels(s: &Session) -> (usize, Vec<[u8; 4]>) {
    let doc = &s.project.as_ref().unwrap().document;
    let (frame, layer) = crate::session::current_index(doc);
    let layers = pma_core::compose::frame_layers(doc, frame).unwrap();
    let image = layers[layer].as_ref().unwrap().image.unwrap();
    let pixels = image
        .rgba()
        .chunks_exact(4)
        .map(|p| [p[0], p[1], p[2], p[3]])
        .collect();
    (image.width(), pixels)
}

#[test]
fn deleting_a_solid_line_fills_the_paint_under_it() {
    let (mut s, a, b) = with_two_colors();
    let is = |p: &[u8; 4], c: Rgb| p[3] > 0 && (p[0], p[1], p[2]) == c;
    let (width, before) = layer_pixels(&s);
    // a のうち、b と隣り合う画素がいくつあるか。
    let touching = (0..before.len())
        .filter(|&i| is(&before[i], a))
        .filter(|&i| {
            let (x, y) = ((i % width) as i64, (i / width) as i64);
            [(-1, 0), (1, 0), (0, -1), (0, 1)].iter().any(|(dx, dy)| {
                let (nx, ny) = (x + dx, y + dy);
                nx >= 0
                    && ny >= 0
                    && (nx as usize) < width
                    && before
                        .get(ny as usize * width + nx as usize)
                        .is_some_and(|p| is(p, b))
            })
        })
        .count();
    let count_b = |pixels: &[[u8; 4]]| pixels.iter().filter(|p| is(p, b)).count();

    let out = s
        .palette_op(PaletteOp::SetSolid {
            rgb: rgb3(a),
            on: true,
        })
        .unwrap();
    assert!(out.changed);
    assert!(s.palette_view().rows.iter().any(|row| matches!(
        row,
        RowView::Color { rgb, solid: true, .. } if *rgb == rgb3(a)
    )));
    assert_eq!(undo_labels(&s).last().unwrap(), "実線として登録");

    let out = s.palette_op(PaletteOp::Delete { rgb: rgb3(a) }).unwrap();
    assert!(out.changed);
    assert!(out.message.unwrap().contains("線の下の塗り"));
    let (_, after) = layer_pixels(&s);
    assert!(!after.iter().any(|p| is(p, a)));
    if touching > 0 {
        assert!(count_b(&after) > count_b(&before));
    }
    sync(&mut s);
    assert!(!s.colors.palette.contains(a));
    assert!(s.colors.palette.line_colors().is_empty());
}

#[test]
fn background_row_shows_the_background_display_color() {
    let mut s = opened("basic-bank-sheet.pman");
    s.tools.settings.background_color = [0x2E, 0xDD, 0x23];
    assert!(
        sync(&mut s).palette,
        "背景色が変わったら使用色パネルを出し直す"
    );
    let view = s.palette_view();
    let RowView::Color {
        hex,
        code,
        rgb,
        background: true,
        ..
    } = &view.rows[0]
    else {
        panic!("先頭は背景の行");
    };
    assert_eq!((hex.as_str(), code.as_str()), ("#2EDD23", "2EDD23"));
    // 操作に使う値は画素の値（白）のまま。
    assert_eq!(*rgb, [255, 255, 255]);
}
