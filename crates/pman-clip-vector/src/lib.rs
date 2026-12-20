//! .clip のセルを、CLIP STUDIO の描き方（ベクターの線・レイヤーのフチなど）で描く部品の窓口。
//!
//! 公開のソースのこの実装は何も描かない。[`CelSource::open`] がいつも `None` を返すので、
//! PMAn は .clip に保存された表示画像からセルを合成する（ベクターレイヤーの線は、表示画像に
//! 残っていなければ抜ける）。配布版は、同じ名前・同じ版で同じ窓口を持つ別の実装に
//! `[patch.crates-io]` で差し替えて組む。

use std::path::Path;

/// 開いた .clip。
pub struct CelSource(());

impl CelSource {
    /// .clip を開く。描けない（この実装、または読めないファイル）なら `None`。
    pub fn open(_path: &Path) -> Option<Self> {
        None
    }

    /// Layer 表の `MainId` が `layer` のセルを、キャンバス（`width`×`height`、左上が原点）に
    /// 描いたストレートの RGBA。全部は描けなければ `None`（PMAn の合成に任せる）。
    pub fn render(&mut self, _layer: i64, _width: usize, _height: usize) -> Option<Vec<u8>> {
        None
    }
}
