//! 描画モードと描画範囲（issue #103）。ツールごとに覚える。
//!
//! 色を塗るツール（[`DRAW_TOOLS`]）は、塗る前に [`prepare`] で「塗るときの設定」と
//! [`Plan`] を作る。
//! - 消去：描画色を消しゴム（純白）に替えて塗るだけ。
//! - 合成：描画色を絵に無い目印の色に替えて塗り、書く直前に [`Plan::filter`] で、目印の画素を
//!   塗る前の画素と描画色の合成に置き換える（計算は pma-core の `draw_mode`）。
//! - 描画範囲：書く直前に [`Plan::filter`] で、範囲の外を塗る前に戻す。ペンなどは描き始めの絵、
//!   バケツのなぞり塗りは1か所塗るたびの絵で範囲を決める。
//!
//! E（ブラシの消去への切り替え）は [`toggle_erase`]、E の長押しは `ToolState::draw_hold`。

use std::collections::BTreeMap;

use pma_core::draw_mode::{self as core, Apply, BlendOptions, Mode, Range};
use pma_core::image::{Rect, RgbaImage};
use serde::{Deserialize, Serialize};

use crate::tools::{Settings, ToolState};

/// 描画モード・描画範囲を持つツール。
pub const DRAW_TOOLS: &[&str] = &[
    "brush",
    "shape",
    "line",
    "bucket",
    "lasso_fill",
    "skewer_fill",
];

/// 描画モードの名前（設定の値）。合成は pma-core の `BLEND_NAMES`。
pub const NORMAL: &str = "normal";
pub const ERASE: &str = "erase";

/// 1つのツールの描画モード・描画範囲。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct DrawOptions {
    /// normal / erase / 合成の名前。
    pub mode: String,
    /// 消去にする前のモード（E でもう一度押したときの戻り先）。
    pub previous: String,
    /// 描画範囲（バケツの対象色と同じ名前。all はすべての色）。
    pub range: String,
    /// 合成：透明な所は通常で塗る。
    pub transparent_normal: bool,
    /// 合成：白飛びを #FEFEFE にする。
    pub white_to_fe: bool,
}

impl Default for DrawOptions {
    fn default() -> Self {
        Self {
            mode: NORMAL.into(),
            previous: NORMAL.into(),
            range: "all".into(),
            transparent_normal: true,
            white_to_fe: true,
        }
    }
}

impl DrawOptions {
    /// 知らない値を既定に戻す。
    pub fn normalized(mut self) -> Self {
        let known =
            |m: &str| m == NORMAL || m == ERASE || core::BLEND_NAMES.iter().any(|(n, _)| *n == m);
        if !known(&self.mode) {
            self.mode = NORMAL.into();
        }
        if !known(&self.previous) || self.previous == ERASE {
            self.previous = NORMAL.into();
        }
        if Range::from_name(&self.range) == Range::All {
            self.range = "all".into();
        }
        self
    }
}

/// 描画モードを持つツールか。
pub fn has_draw_mode(tool: &str) -> bool {
    DRAW_TOOLS.contains(&tool)
}

/// ツールの描画モード・描画範囲（無ければ既定）。
pub fn options(settings: &Settings, tool: &str) -> DrawOptions {
    settings.draw.get(tool).cloned().unwrap_or_default()
}

/// E の長押しを含めた、今のモードの名前。
pub fn effective_mode(state: &ToolState, tool: &str) -> String {
    let mode = options(&state.settings, tool).mode;
    if !state.draw_hold {
        return mode;
    }
    if mode == ERASE {
        NORMAL.into()
    } else {
        ERASE.into()
    }
}

/// E：ブラシの消去にする（どのツールからでも）。ブラシの消去ならその前のモードへ戻し、
/// E でほかのツールから替えたなら、そのツールへ戻す。
pub fn toggle_erase(settings: &mut Settings) {
    const BRUSH: &str = "brush";
    let mut o = options(settings, BRUSH);
    if settings.tool == BRUSH && o.mode == ERASE {
        o.mode = std::mem::replace(&mut o.previous, NORMAL.into());
        settings.draw.insert(BRUSH.into(), o.normalized());
        if let Some(tool) = settings.erase_return_tool.take() {
            settings.tool = tool;
        }
        return;
    }
    settings.erase_return_tool = (settings.tool != BRUSH).then(|| settings.tool.clone());
    settings.tool = BRUSH.into();
    if o.mode != ERASE {
        o.previous = std::mem::replace(&mut o.mode, ERASE.into());
    }
    settings.draw.insert(BRUSH.into(), o.normalized());
}

/// 設定の表を整える（知らないツール・値を落とす）。
pub fn normalize(draw: &mut BTreeMap<String, DrawOptions>) {
    draw.retain(|tool, _| has_draw_mode(tool));
    for o in draw.values_mut() {
        *o = std::mem::take(o).normalized();
    }
}

/// 書く直前に当てるもの。
#[derive(Clone, Debug, Default)]
pub struct Plan {
    blend: Option<core::Blend>,
    markers: Vec<([u8; 3], [u8; 3])>,
    options: BlendOptions,
    opacity: f64,
    range: Option<Range>,
}

impl Plan {
    /// 書く直前に何もしない（通常・消去で、範囲がすべての色）。
    pub fn is_identity(&self) -> bool {
        self.blend.is_none() && self.range.is_none()
    }

    /// 塗る前の絵 `before` から、塗ってよい画素（None ならどこでも）。
    pub fn range_mask(&self, before: &RgbaImage) -> Option<Vec<u8>> {
        let range = self.range?;
        core::range_mask(before.rgba(), before.width(), before.height(), range)
    }

    /// `rect` の範囲で、塗る前の画素 `before`（矩形の RGBA）とツールが塗った画素 `after` から、
    /// 書く画素を作る。`mask` は [`Plan::range_mask`]、`width` は絵全体の幅。
    pub fn filter(
        &self,
        before: &[u8],
        after: &[u8],
        rect: Rect,
        width: usize,
        mask: Option<&[u8]>,
    ) -> Vec<u8> {
        core::apply(
            before,
            after,
            (rect.x, rect.y, rect.width, rect.height),
            width,
            &Apply {
                blend: self.blend,
                markers: &self.markers,
                options: self.options,
                opacity: self.opacity,
                range: mask,
            },
        )
    }

    /// 塗る前の絵全体 `before` から、`rect` の書く画素を作る（範囲もここで決める）。
    pub fn filter_image(
        &self,
        before: &RgbaImage,
        after: &[u8],
        rect: Rect,
    ) -> Result<Vec<u8>, String> {
        if self.is_identity() {
            return Ok(after.to_vec());
        }
        let mask = self.range_mask(before);
        let base = before.copy_rgba_rect(rect).map_err(crate::i18n::err)?;
        Ok(self.filter(&base, after, rect, before.width(), mask.as_deref()))
    }
}

/// ツール `tool` で塗るときの設定（描画色を替えたもの）と、書く直前に当てるもの。
/// `images` は塗る絵（合成の目印の色は、これらに無い色から選ぶ）。
pub fn prepare(state: &ToolState, tool: &str, images: &[&RgbaImage]) -> (Settings, Plan) {
    let settings = &state.settings;
    let mut paint = settings.clone();
    if !has_draw_mode(tool) {
        return (paint, Plan::default());
    }
    let o = options(settings, tool);
    let range = Some(Range::from_name(&o.range)).filter(|r| *r != Range::All);
    let mut plan = Plan {
        range,
        options: BlendOptions {
            transparent_normal: o.transparent_normal,
            white_to_fe: o.white_to_fe,
        },
        opacity: 1.0,
        ..Plan::default()
    };
    match Mode::from_name(&effective_mode(state, tool)) {
        Mode::Normal => {}
        Mode::Erase => {
            paint.color_main = pma_core::brush::ERASER_RGB;
            paint.color_sub = pma_core::brush::ERASER_RGB;
            paint.color_mode = "transparent".into();
        }
        Mode::Blend(blend) => {
            let slices: Vec<&[u8]> = images.iter().map(|i| i.rgba()).collect();
            let markers = core::marker_colors(&slices, 2);
            if let [main, sub] = markers[..] {
                plan.blend = Some(blend);
                plan.markers = vec![(main, settings.color_main), (sub, settings.color_sub)];
                plan.opacity = settings.fill_opacity as f64 / 100.0;
                paint.color_main = main;
                paint.color_sub = sub;
                paint.fill_opacity = 100;
            }
        }
    }
    (paint, plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> ToolState {
        ToolState::default()
    }

    #[test]
    fn e_switches_to_the_brush_eraser_and_back() {
        let mut s = Settings {
            tool: "lasso_fill".into(),
            ..Settings::default()
        };
        s.draw.insert(
            "brush".into(),
            DrawOptions {
                mode: "multiply".into(),
                ..DrawOptions::default()
            },
        );
        toggle_erase(&mut s);
        assert_eq!(s.tool, "brush");
        assert_eq!(options(&s, "brush").mode, ERASE);
        // ほかのツールは自分のモードのまま。
        assert_eq!(options(&s, "lasso_fill").mode, NORMAL);
        toggle_erase(&mut s);
        assert_eq!(s.tool, "lasso_fill");
        assert_eq!(options(&s, "brush").mode, "multiply");
        // ブラシからなら、ブラシのまま通常へ戻る。
        s.tool = "brush".into();
        toggle_erase(&mut s);
        toggle_erase(&mut s);
        assert_eq!(s.tool, "brush");
        assert_eq!(options(&s, "brush").mode, "multiply");
    }

    #[test]
    fn e_from_a_tool_without_modes_also_uses_the_brush() {
        let mut s = Settings {
            tool: "eyedropper".into(),
            ..Settings::default()
        };
        toggle_erase(&mut s);
        assert_eq!(s.tool, "brush");
        assert_eq!(options(&s, "brush").mode, ERASE);
        toggle_erase(&mut s);
        assert_eq!(s.tool, "eyedropper");
    }

    #[test]
    fn holding_e_flips_between_erase_and_the_tool_mode() {
        let mut st = state();
        assert_eq!(effective_mode(&st, "brush"), NORMAL);
        st.draw_hold = true;
        assert_eq!(effective_mode(&st, "brush"), ERASE);
        st.settings.draw.insert(
            "brush".into(),
            DrawOptions {
                mode: ERASE.into(),
                ..DrawOptions::default()
            },
        );
        assert_eq!(effective_mode(&st, "brush"), NORMAL);
    }

    #[test]
    fn prepare_swaps_colours_for_erase_and_blend() {
        let mut st = state();
        st.settings.color_main = [10, 20, 30];
        st.settings.fill_opacity = 50;
        st.settings.draw.insert(
            "brush".into(),
            DrawOptions {
                mode: ERASE.into(),
                ..DrawOptions::default()
            },
        );
        let image = RgbaImage::blank(2, 2).unwrap();
        let (paint, plan) = prepare(&st, "brush", &[&image]);
        assert_eq!(paint.paint_rgb(), pma_core::brush::ERASER_RGB);
        assert!(plan.is_identity());

        st.settings.draw.get_mut("brush").unwrap().mode = "multiply".into();
        let (paint, plan) = prepare(&st, "brush", &[&image]);
        assert_ne!(paint.paint_rgb(), [10, 20, 30]);
        assert_eq!(paint.fill_opacity, 100);
        assert!(!plan.is_identity());
        assert_eq!(plan.opacity, 0.5);

        // 描画モードを持たないツールは何も替えない。
        let (paint, plan) = prepare(&st, "eyedropper", &[&image]);
        assert_eq!(paint, st.settings);
        assert!(plan.is_identity());
    }

    #[test]
    fn unknown_values_are_normalized() {
        let mut draw = BTreeMap::new();
        draw.insert(
            "brush".into(),
            DrawOptions {
                mode: "??".into(),
                previous: ERASE.into(),
                range: "nope".into(),
                ..DrawOptions::default()
            },
        );
        draw.insert("eyedropper".into(), DrawOptions::default());
        normalize(&mut draw);
        assert_eq!(draw.len(), 1);
        assert_eq!(draw["brush"], DrawOptions::default());
    }
}
