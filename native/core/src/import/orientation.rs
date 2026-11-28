//! JPEG の EXIF の向き（サブビューの `QImageReader.setAutoTransform(True)`）。
//!
//! 取り込み（`decode_image`）は向きを無視する（Qt 版も `setAutoTransform(False)`）。
//! サブビューだけは Qt と同じく向きに従って回す・裏返す。EXIF は kamadak-exif で読む。

/// JPEG の EXIF の向き（1〜8）。無い・読めなければ 1。
pub fn jpeg_orientation(data: &[u8]) -> u16 {
    exif_orientation(data)
        .filter(|o| (1..=8).contains(o))
        .unwrap_or(1)
}

fn exif_orientation(data: &[u8]) -> Option<u16> {
    // JPEG だけを見る（Qt の setAutoTransform も JPEG の EXIF に従う）。
    if data.get(..2)? != [0xFF, 0xD8] {
        return None;
    }
    let exif = exif::Reader::new()
        .read_from_container(&mut std::io::Cursor::new(data))
        .ok()?;
    let field = exif.get_field(exif::Tag::Orientation, exif::In::PRIMARY)?;
    field.value.get_uint(0).and_then(|v| u16::try_from(v).ok())
}

/// RGBA（幅 × 高さ × 4）を EXIF の向きに従って直す。戻りは (幅, 高さ, 画素)。
pub fn apply_orientation(
    orientation: u16,
    width: usize,
    height: usize,
    rgba: &[u8],
) -> (usize, usize, Vec<u8>) {
    if !(2..=8).contains(&orientation) || rgba.len() != width * height * 4 {
        return (width, height, rgba.to_vec());
    }
    let swap = orientation >= 5;
    let (out_w, out_h) = if swap {
        (height, width)
    } else {
        (width, height)
    };
    let mut out = vec![0u8; rgba.len()];
    for y in 0..out_h {
        for x in 0..out_w {
            let (sx, sy) = match orientation {
                2 => (width - 1 - x, y),
                3 => (width - 1 - x, height - 1 - y),
                4 => (x, height - 1 - y),
                5 => (y, x),
                6 => (y, height - 1 - x),
                7 => (width - 1 - y, height - 1 - x),
                _ => (width - 1 - y, x),
            };
            let s = (sy * width + sx) * 4;
            let d = (y * out_w + x) * 4;
            out[d..d + 4].copy_from_slice(&rgba[s..s + 4]);
        }
    }
    (out_w, out_h, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jpeg_with_orientation(value: u16, little: bool) -> Vec<u8> {
        let mut tiff = Vec::new();
        let p16 = |v: u16| {
            if little {
                v.to_le_bytes()
            } else {
                v.to_be_bytes()
            }
        };
        let p32 = |v: u32| {
            if little {
                v.to_le_bytes()
            } else {
                v.to_be_bytes()
            }
        };
        tiff.extend_from_slice(if little { b"II" } else { b"MM" });
        tiff.extend_from_slice(&p16(42));
        tiff.extend_from_slice(&p32(8));
        tiff.extend_from_slice(&p16(1));
        tiff.extend_from_slice(&p16(0x0112));
        tiff.extend_from_slice(&p16(3));
        tiff.extend_from_slice(&p32(1));
        tiff.extend_from_slice(&p16(value));
        tiff.extend_from_slice(&[0, 0]);
        tiff.extend_from_slice(&p32(0));
        let mut segment = b"Exif\0\0".to_vec();
        segment.extend_from_slice(&tiff);
        let mut data = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 0, 0, 0xFF, 0xE1];
        data.extend_from_slice(&((segment.len() + 2) as u16).to_be_bytes());
        data.extend_from_slice(&segment);
        data.extend_from_slice(&[0xFF, 0xDA, 0, 2, 0xFF, 0xD9]);
        data
    }

    #[test]
    fn reads_the_orientation_tag() {
        assert_eq!(jpeg_orientation(&jpeg_with_orientation(6, true)), 6);
        assert_eq!(jpeg_orientation(&jpeg_with_orientation(8, false)), 8);
        assert_eq!(jpeg_orientation(&jpeg_with_orientation(9, false)), 1);
        assert_eq!(jpeg_orientation(&[0xFF, 0xD8, 0xFF, 0xD9]), 1);
        assert_eq!(jpeg_orientation(b"\x89PNG"), 1);
    }

    #[test]
    fn rotates_and_mirrors_like_qt() {
        // 2×1: [A, B]
        let px = [1, 0, 0, 255, 2, 0, 0, 255];
        let first = |o| {
            let (w, h, out) = apply_orientation(o, 2, 1, &px);
            (w, h, out.chunks(4).map(|c| c[0]).collect::<Vec<_>>())
        };
        assert_eq!(first(1), (2, 1, vec![1, 2]));
        assert_eq!(first(2), (2, 1, vec![2, 1]));
        assert_eq!(first(3), (2, 1, vec![2, 1]));
        assert_eq!(first(4), (2, 1, vec![1, 2]));
        // 時計回りに 90°：左の A が上に来る。
        assert_eq!(first(6), (1, 2, vec![1, 2]));
        // 反時計回りに 90°：右の B が上に来る。
        assert_eq!(first(8), (1, 2, vec![2, 1]));
        assert_eq!(first(5), (1, 2, vec![1, 2]));
        assert_eq!(first(7), (1, 2, vec![2, 1]));
    }
}
