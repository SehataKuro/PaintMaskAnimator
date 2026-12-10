//! 書き出しに埋め込む sRGB の ICC プロファイル（PSD の画像リソース 0x040F に入れる）。
//!
//! 外のファイルは使わず、ここで組む。ICC v2.1 のディスプレイ（`mntr`）・RGB・PCS は XYZ（D50）。
//!
//! - rXYZ・gXYZ・bXYZ：sRGB の原色（IEC 61966-2-1、白は D65）を Bradford で D50 に寄せた値。
//! - rTRC・gTRC・bTRC：sRGB の曲線（0.04045 までは直線、その先は 2.4 乗）の 1024 点の `curv`。
//!   3本は同じデータを指す（ICC で許される）。
//! - wtpt：v2 のディスプレイなので実際の白（D65）。chad は書かない（v2 の決まりに無い）。
//! - desc・cprt：v2 の `desc`・`text` 型。
//!
//! 作る日付は固定にして、毎回同じバイト列になるようにする。

/// プロファイルの説明（色の管理をするソフトが表示する名前）。
pub const DESCRIPTION: &str = "sRGB IEC61966-2.1";
const COPYRIGHT: &str = "No copyright, use freely";
/// TRC の点の数。
const CURVE_POINTS: usize = 1024;

/// sRGB の原色と白（xy）。
const PRIMARIES: [[f64; 2]; 3] = [[0.64, 0.33], [0.30, 0.60], [0.15, 0.06]];
const D65: [f64; 3] = [0.9505, 1.0, 1.0890];
/// ICC の PCS の白（D50）。
const D50: [f64; 3] = [0.9642, 1.0, 0.8249];
/// Bradford の錐体応答の行列。
const BRADFORD: [[f64; 3]; 3] = [
    [0.8951, 0.2664, -0.1614],
    [-0.7502, 1.7135, 0.0367],
    [0.0389, -0.0685, 1.0296],
];

type Matrix = [[f64; 3]; 3];

fn mul(a: &Matrix, b: &Matrix) -> Matrix {
    let mut out = [[0.0; 3]; 3];
    for (i, row) in out.iter_mut().enumerate() {
        for (j, cell) in row.iter_mut().enumerate() {
            *cell = (0..3).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    out
}

fn apply(m: &Matrix, v: [f64; 3]) -> [f64; 3] {
    [0, 1, 2].map(|i| (0..3).map(|k| m[i][k] * v[k]).sum())
}

fn inverse(m: &Matrix) -> Matrix {
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    let c =
        |r0: usize, c0: usize, r1: usize, c1: usize| m[r0][c0] * m[r1][c1] - m[r0][c1] * m[r1][c0];
    [
        [
            c(1, 1, 2, 2) / det,
            -c(0, 1, 2, 2) / det,
            c(0, 1, 1, 2) / det,
        ],
        [
            -c(1, 0, 2, 2) / det,
            c(0, 0, 2, 2) / det,
            -c(0, 0, 1, 2) / det,
        ],
        [
            c(1, 0, 2, 1) / det,
            -c(0, 0, 2, 1) / det,
            c(0, 0, 1, 1) / det,
        ],
    ]
}

/// D50 に寄せた sRGB の原色の XYZ（[赤, 緑, 青]）。
pub fn adapted_colorants() -> [[f64; 3]; 3] {
    // 原色の xy と白から RGB → XYZ（D65）の行列を作る。
    let columns = PRIMARIES.map(|[x, y]| [x / y, 1.0, (1.0 - x - y) / y]);
    let raw: Matrix = [0, 1, 2].map(|i| [columns[0][i], columns[1][i], columns[2][i]]);
    let scale = apply(&inverse(&raw), D65);
    let rgb_to_xyz: Matrix = [0, 1, 2].map(|i| [0, 1, 2].map(|j| raw[i][j] * scale[j]));
    // Bradford で D65 → D50。
    let source = apply(&BRADFORD, D65);
    let target = apply(&BRADFORD, D50);
    let gain: Matrix =
        [0, 1, 2].map(|i| [0, 1, 2].map(|j| if i == j { target[i] / source[i] } else { 0.0 }));
    let adapt = mul(&inverse(&BRADFORD), &mul(&gain, &BRADFORD));
    let adapted = mul(&adapt, &rgb_to_xyz);
    [0, 1, 2].map(|j| [adapted[0][j], adapted[1][j], adapted[2][j]])
}

/// sRGB の符号値（0〜1）→ 線形の光（0〜1）。
fn srgb_to_linear(value: f64) -> f64 {
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

fn s15_fixed16(value: f64) -> [u8; 4] {
    ((value * 65536.0).round() as i32).to_be_bytes()
}

fn xyz_tag(xyz: [f64; 3]) -> Vec<u8> {
    let mut out = b"XYZ \0\0\0\0".to_vec();
    for v in xyz {
        out.extend_from_slice(&s15_fixed16(v));
    }
    out
}

fn curve_tag() -> Vec<u8> {
    let mut out = b"curv\0\0\0\0".to_vec();
    out.extend_from_slice(&(CURVE_POINTS as u32).to_be_bytes());
    for i in 0..CURVE_POINTS {
        let y = srgb_to_linear(i as f64 / (CURVE_POINTS - 1) as f64);
        out.extend_from_slice(&((y * 65535.0).round() as u16).to_be_bytes());
    }
    out
}

/// v2 の textDescriptionType（ASCII だけ。Unicode と ScriptCode は空）。
fn desc_tag(text: &str) -> Vec<u8> {
    let mut out = b"desc\0\0\0\0".to_vec();
    out.extend_from_slice(&(text.len() as u32 + 1).to_be_bytes());
    out.extend_from_slice(text.as_bytes());
    out.push(0);
    out.extend_from_slice(&[0; 8]); // Unicode の言語・文字数
    out.extend_from_slice(&[0; 3]); // ScriptCode の符号・文字数
    out.extend_from_slice(&[0; 67]);
    out
}

fn text_tag(text: &str) -> Vec<u8> {
    let mut out = b"text\0\0\0\0".to_vec();
    out.extend_from_slice(text.as_bytes());
    out.push(0);
    out
}

/// sRGB の ICC プロファイル（v2.1・ディスプレイ）のバイト列。
pub fn srgb_profile() -> Vec<u8> {
    let [red, green, blue] = adapted_colorants();
    let curve = curve_tag();
    // (署名, データ)。同じデータは1つにまとめて、TRC の3本は同じ場所を指す。
    let tags: [(&[u8; 4], Vec<u8>); 9] = [
        (b"desc", desc_tag(DESCRIPTION)),
        (b"cprt", text_tag(COPYRIGHT)),
        (b"wtpt", xyz_tag(D65)),
        (b"rXYZ", xyz_tag(red)),
        (b"gXYZ", xyz_tag(green)),
        (b"bXYZ", xyz_tag(blue)),
        (b"rTRC", curve.clone()),
        (b"gTRC", curve.clone()),
        (b"bTRC", curve),
    ];
    let table_len = 4 + tags.len() * 12;
    let mut data = Vec::new();
    let mut entries = Vec::new();
    let mut placed: Vec<(usize, usize, &[u8])> = Vec::new();
    for (signature, body) in &tags {
        let (offset, size) = match placed.iter().find(|(_, _, b)| *b == body.as_slice()) {
            Some(&(offset, size, _)) => (offset, size),
            None => {
                while data.len() % 4 != 0 {
                    data.push(0);
                }
                let offset = 128 + table_len + data.len();
                data.extend_from_slice(body);
                placed.push((offset, body.len(), body));
                (offset, body.len())
            }
        };
        entries.push((*signature, offset, size));
    }
    while data.len() % 4 != 0 {
        data.push(0);
    }
    let size = 128 + table_len + data.len();

    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(&(size as u32).to_be_bytes());
    out.extend_from_slice(&[0; 4]); // CMM
    out.extend_from_slice(&0x0210_0000u32.to_be_bytes()); // 版 2.1.0
    out.extend_from_slice(b"mntr");
    out.extend_from_slice(b"RGB ");
    out.extend_from_slice(b"XYZ ");
    for part in [2026u16, 1, 1, 0, 0, 0] {
        out.extend_from_slice(&part.to_be_bytes());
    }
    out.extend_from_slice(b"acsp");
    out.extend_from_slice(&[0; 4]); // 基盤
    out.extend_from_slice(&[0; 4]); // 旗
    out.extend_from_slice(&[0; 8]); // 作り手・機種
    out.extend_from_slice(&[0; 8]); // 属性
    out.extend_from_slice(&0u32.to_be_bytes()); // 知覚的
    for v in D50 {
        out.extend_from_slice(&s15_fixed16(v));
    }
    out.extend_from_slice(&[0; 4]); // 作成者
    out.extend_from_slice(&[0; 44]); // ID（v2 は予約）と予約
    debug_assert_eq!(out.len(), 128);
    out.extend_from_slice(&(entries.len() as u32).to_be_bytes());
    for (signature, offset, size) in entries {
        out.extend_from_slice(signature);
        out.extend_from_slice(&(offset as u32).to_be_bytes());
        out.extend_from_slice(&(size as u32).to_be_bytes());
    }
    out.extend(data);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u32_at(data: &[u8], at: usize) -> u32 {
        u32::from_be_bytes(data[at..at + 4].try_into().unwrap())
    }

    #[test]
    fn profile_is_well_formed() {
        let icc = srgb_profile();
        assert_eq!(u32_at(&icc, 0) as usize, icc.len());
        assert_eq!(icc.len() % 4, 0);
        assert_eq!(&icc[12..24], b"mntrRGB XYZ ");
        assert_eq!(&icc[36..40], b"acsp");
        assert_eq!(u32_at(&icc, 8), 0x0210_0000);
        let count = u32_at(&icc, 128) as usize;
        assert_eq!(count, 9);
        let mut signatures = Vec::new();
        for i in 0..count {
            let at = 132 + i * 12;
            let (offset, size) = (u32_at(&icc, at + 4) as usize, u32_at(&icc, at + 8) as usize);
            assert_eq!(offset % 4, 0);
            assert!(offset >= 132 + count * 12 && offset + size <= icc.len());
            let kind = &icc[offset..offset + 4];
            let signature = &icc[at..at + 4];
            let expected: &[u8] = match signature {
                b"desc" => b"desc",
                b"cprt" => b"text",
                b"rTRC" | b"gTRC" | b"bTRC" => b"curv",
                _ => b"XYZ ",
            };
            assert_eq!(kind, expected);
            signatures.push(signature.to_vec());
        }
        for needed in [
            b"desc", b"cprt", b"wtpt", b"rXYZ", b"gXYZ", b"bXYZ", b"rTRC", b"gTRC", b"bTRC",
        ] {
            assert!(signatures.iter().any(|s| s == needed));
        }
        // 毎回同じバイト列。
        assert_eq!(srgb_profile(), icc);
    }

    #[test]
    fn colorants_match_the_icc_srgb_values() {
        // ICC の sRGB v4 プロファイルの値（小数4桁）。足すと D50 になる。
        let [r, g, b] = adapted_colorants();
        let expected = [
            [0.4361, 0.2225, 0.0139],
            [0.3851, 0.7169, 0.0971],
            [0.1431, 0.0606, 0.7141],
        ];
        for (got, want) in [r, g, b].iter().zip(expected) {
            for (a, e) in got.iter().zip(want) {
                assert!((a - e).abs() < 2e-4, "{got:?} {want:?}");
            }
        }
        for (i, white) in D50.iter().enumerate() {
            assert!((r[i] + g[i] + b[i] - white).abs() < 1e-9);
        }
    }

    #[test]
    fn curve_follows_srgb() {
        let curve = curve_tag();
        let point = |i: usize| u16::from_be_bytes([curve[12 + i * 2], curve[13 + i * 2]]);
        assert_eq!(point(0), 0);
        assert_eq!(point(CURVE_POINTS - 1), 65535);
        // 0.5 付近の値（0.21404）。
        let mid = point(511) as f64 / 65535.0;
        assert!((mid - srgb_to_linear(511.0 / 1023.0)).abs() < 1e-5);
        assert!((0..CURVE_POINTS - 1).all(|i| point(i) <= point(i + 1)));
    }
}
