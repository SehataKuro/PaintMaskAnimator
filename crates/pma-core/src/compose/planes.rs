//! 主線プレーン・彩色プレーン（表示だけ）。
//!
//! 1 枚の絵を、登録した主線の色（使用色の「実線」、#114）の画素と、それ以外に分けて見せる。
//! データは 1 枚のまま。彩色プレーンは主線の画素を、いちばん近い主線でない画素の色で埋めた
//! もの（`image_ops::under_line::fill_under`、主線の色を消したときと同じ埋め方）。
//!
//! 書き出し・コピー・サムネイルには掛けない（[`DisplayOptions::planes`] は画面の表示の
//! 合成だけが入れる）。

use std::cell::RefCell;
use std::hash::{Hash, Hasher};

use crate::display::Rgb;
use crate::document::model::TrackId;
use crate::image::RgbaImage;
use crate::image_ops::under_line::fill_under;
use crate::Error;

use super::layers::FrameLayer;
use super::DisplayOptions;

/// レイヤーの中の、どのプレーンを見せるか。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Planes {
    /// 主線プレーン（主線の色の画素）。
    pub line: bool,
    /// 彩色プレーン（主線の下を埋めた塗り）。
    pub paint: bool,
}

impl Default for Planes {
    fn default() -> Self {
        Self {
            line: true,
            paint: true,
        }
    }
}

/// 表示のプレーンの設定。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlaneOptions {
    /// 主線の色。
    pub line_colors: Vec<Rgb>,
    /// 片方でも隠したレイヤー（列の ID）。載っていない列は両方を見せる。
    pub layers: Vec<(TrackId, Planes)>,
}

impl PlaneOptions {
    fn of(&self, track: TrackId) -> Planes {
        self.layers
            .iter()
            .find(|(id, _)| *id == track)
            .map_or_else(Planes::default, |(_, planes)| *planes)
    }
}

/// レイヤーの絵をどう見せるか。
pub(crate) enum PlaneImage {
    /// そのまま。
    Keep,
    /// 何も見せない（両方のプレーンを隠した）。
    Hide,
    /// 片方のプレーンだけにした絵。
    Replace(RgbaImage),
}

/// `layer` の絵（初期画像は対象外）に、プレーンの表示を当てる。
pub(crate) fn plane_image(
    layer: &FrameLayer<'_>,
    options: &DisplayOptions,
) -> Result<PlaneImage, Error> {
    let planes = options.planes.of(layer.track);
    if planes.line && planes.paint {
        return Ok(PlaneImage::Keep);
    }
    if !planes.line && !planes.paint {
        return Ok(PlaneImage::Hide);
    }
    let Some(image) = layer.image else {
        return Ok(PlaneImage::Keep);
    };
    let lines = &options.planes.line_colors;
    if lines.is_empty() {
        // 主線の色が無ければ、絵はすべて彩色プレーン。
        return Ok(if planes.paint {
            PlaneImage::Keep
        } else {
            PlaneImage::Hide
        });
    }
    cached(image, lines, planes.line).map(PlaneImage::Replace)
}

/// 主線の色の画素だけを残した絵。
fn line_only(image: &RgbaImage, lines: &[[u8; 3]]) -> Result<RgbaImage, Error> {
    let mut rgba = image.rgba().to_vec();
    for px in rgba.chunks_exact_mut(4) {
        if px[3] == 0 || !lines.contains(&[px[0], px[1], px[2]]) {
            px.fill(0);
        }
    }
    RgbaImage::from_rgba(image.width(), image.height(), &rgba)
}

/// 主線の下を塗りで埋めた絵（主線の画素は残らない）。
fn paint_only(image: &RgbaImage, lines: &[[u8; 3]]) -> Result<RgbaImage, Error> {
    Ok(match fill_under(image, lines, lines, None)? {
        Some(edit) => edit.image,
        None => image.clone(),
    })
}

/// 作った絵を、画素の世代・主線の色・どちらのプレーンかで覚えておく（同じ絵を何度も
/// 計算しない）。画面の合成は 1 つのスレッドで行うので、スレッドごとに持つ。
const CACHE_ENTRIES: usize = 32;

type CacheKey = (u64, u64, bool);

thread_local! {
    static CACHE: RefCell<Vec<(CacheKey, RgbaImage)>> = const { RefCell::new(Vec::new()) };
}

fn cached(image: &RgbaImage, lines: &[Rgb], line: bool) -> Result<RgbaImage, Error> {
    let mut hasher = rustc_hash::FxHasher::default();
    lines.hash(&mut hasher);
    let key = (image.generation(), hasher.finish(), line);
    if let Some(hit) = CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        let index = cache.iter().position(|(k, _)| *k == key)?;
        // よく使うものを後ろへ（古いものから捨てる）。
        let entry = cache.remove(index);
        let image = entry.1.clone();
        cache.push(entry);
        Some(image)
    }) {
        return Ok(hit);
    }
    let lines: Vec<[u8; 3]> = lines.iter().map(|&(r, g, b)| [r, g, b]).collect();
    let made = if line {
        line_only(image, &lines)?
    } else {
        paint_only(image, &lines)?
    };
    CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() >= CACHE_ENTRIES {
            cache.remove(0);
        }
        cache.push((key, made.clone()));
    });
    Ok(made)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::model::TrackSettings;

    fn settings() -> TrackSettings {
        TrackSettings {
            name: "A".into(),
            visible: true,
            opacity: 1.0,
            alpha_locked: false,
            is_paper: false,
            is_draft: false,
            color_filter_enabled: false,
            color_filter_rgb: None,
        }
    }

    // 赤 | 黒（主線）| 青
    fn image() -> RgbaImage {
        RgbaImage::from_rgba(3, 1, &[255, 0, 0, 255, 0, 0, 0, 255, 0, 0, 255, 255]).unwrap()
    }

    fn options(planes: Planes) -> DisplayOptions {
        DisplayOptions {
            planes: PlaneOptions {
                line_colors: vec![(0, 0, 0)],
                layers: vec![(TrackId(7), planes)],
            },
            ..DisplayOptions::default()
        }
    }

    fn shown(planes: Planes) -> Option<Vec<u8>> {
        let settings = settings();
        let image = image();
        let layer = FrameLayer {
            layer: 0,
            key_frame: 0,
            track: TrackId(7),
            settings: &settings,
            image: Some(&image),
            initial_image: None,
        };
        match plane_image(&layer, &options(planes)).unwrap() {
            PlaneImage::Keep => Some(image.rgba().to_vec()),
            PlaneImage::Hide => None,
            PlaneImage::Replace(made) => Some(made.rgba().to_vec()),
        }
    }

    #[test]
    fn line_plane_keeps_only_line_colors() {
        let line = shown(Planes {
            line: true,
            paint: false,
        })
        .unwrap();
        assert_eq!(line, [0, 0, 0, 0, 0, 0, 0, 255, 0, 0, 0, 0]);
    }

    #[test]
    fn paint_plane_fills_under_the_line() {
        let paint = shown(Planes {
            line: false,
            paint: true,
        })
        .unwrap();
        // 主線の画素は両側の塗りのどちらかで埋まり、主線の色は残らない。
        assert_eq!(&paint[..4], &[255, 0, 0, 255]);
        assert_eq!(&paint[8..], &[0, 0, 255, 255]);
        assert_eq!(paint[7], 255);
        assert_ne!(&paint[4..7], &[0, 0, 0]);
    }

    #[test]
    fn both_planes_show_the_image_and_none_hides_it() {
        assert_eq!(shown(Planes::default()).unwrap(), image().rgba());
        assert!(shown(Planes {
            line: false,
            paint: false
        })
        .is_none());
    }
}
