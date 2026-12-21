//! 読み込んだ絵を新しい列として文書へ入れる（Qt 版の `import_image_sequence`・`psd_dialog`・
//! `insert_layout_paper`）。
//!
//! Python は空の絵の `Layer` を各コマに作って `insert_track(staged=True)` で入れ、
//! `stage_numbered_drawing` で絵と番号を置き、最後に `install_legacy_frames`（用紙は
//! `link_layer_tracks`）で番号の絵をバンクへ移す。ここも同じ手順を同じ順で当てる。

use std::collections::BTreeMap;

use super::changes::{Change, ChangeSet};
use super::commands::PreparedTrack;
use super::model::{Cell, CellNumber, Document, Position, Reference, Track, TrackSettings};
use crate::{image::RgbaImage, Error};

/// 新しく入れる1列。
#[derive(Clone, Debug)]
pub struct ImportedTrack {
    /// レイヤー名。
    pub name: String,
    /// 下書きレイヤーか（「変換せず読み込む」・レイアウト用紙）。
    pub draft: bool,
    /// 表示するか（PSD のレイヤーの表示）。
    pub visible: bool,
    /// 不透明度（PSD のレイヤーの不透明度、0〜1）。
    pub opacity: f64,
    /// コマの順の絵（キャンバスの大きさ、1枚目が番号 1）。
    pub images: Vec<RgbaImage>,
    /// 読み込んだファイル（「元のファイルから再変換」が使う、`track.import_sources`）。
    pub sources: Option<Vec<String>>,
    /// 原画の印を付けるか（「原画を読み込む」、`mark_layer_as_genga`）。
    pub genga: bool,
}

impl ImportedTrack {
    /// 表示・不透明度 1 の列。
    pub fn new(name: impl Into<String>, images: Vec<RgbaImage>) -> Self {
        Self {
            name: name.into(),
            draft: false,
            visible: true,
            opacity: 1.0,
            images,
            sources: None,
            genga: false,
        }
    }
}

fn invalid(reason: &str) -> Error {
    Error::Invalid(format!("読み込み：{reason}"))
}

impl Document {
    /// `Layer(name, blank_image(), ...)` を各コマに並べた、まだ番号の無い列。
    pub(super) fn blank_import_track(
        &self,
        settings: TrackSettings,
    ) -> Result<PreparedTrack, Error> {
        let mut empty = Position::default();
        empty.compatibility.local = Some(Cell {
            image: self.blank_artwork()?,
            initial_image: None,
            cell_name: None,
            is_genga: false,
        });
        Ok(PreparedTrack {
            track: Track {
                settings,
                cells: BTreeMap::new(),
                legacy_archive_hints: Default::default(),
                import_sources: None,
            },
            positions: vec![empty; self.frame_order.len()],
        })
    }

    /// `tracks` を末尾に足し、各列の絵を `start_frame` から1コマずつ番号 1, 2, … で置く
    /// （`import_image_sequence`・`psd_dialog`）。今のコマは `start_frame`、選択は最初に
    /// 足した列。足りないコマは末尾に延ばす。失敗したら文書を変えない。
    pub fn import_image_tracks(
        &mut self,
        start_frame: usize,
        tracks: Vec<ImportedTrack>,
    ) -> Result<ChangeSet, Error> {
        let longest = tracks.iter().map(|t| t.images.len()).max().unwrap_or(0);
        if longest == 0 {
            return Err(invalid("絵がない"));
        }
        if start_frame > self.frame_order.len() {
            return Err(invalid("始めのコマが範囲外"));
        }
        let (width, height) = (self.width, self.height);
        if tracks
            .iter()
            .flat_map(|t| &t.images)
            .any(|image| image.width() != width || image.height() != height)
        {
            return Err(invalid("絵の大きさがキャンバスと違う"));
        }
        let mut edited = self.clone();
        // 新しい空の絵は1枚を共有する（Python の blank_image() の雛形）。
        if edited.blank.is_none() {
            edited.blank = Some(edited.blank_artwork()?);
        }
        let end = start_frame
            .checked_add(longest)
            .ok_or(Error::TimelineSizeOverflow)?;
        let mut changes = edited.ensure_frame_count(end)?;
        let first = edited.track_order.len();
        let mut sources = Vec::new();
        for imported in tracks {
            let index = edited.track_order.len();
            let mut prepared = edited.blank_import_track(TrackSettings {
                name: imported.name,
                visible: imported.visible,
                opacity: imported.opacity,
                alpha_locked: false,
                is_paper: false,
                is_draft: imported.draft,
                color_filter_enabled: false,
                color_filter_rgb: None,
            })?;
            // stage_numbered_drawing で置いた絵は install_legacy_frames で番号のバンクへ
            // 移り、位置の局所の絵は外れる。その結果を直接作る。
            for (offset, image) in imported.images.into_iter().enumerate() {
                let number = CellNumber::new(offset as i64 + 1)?;
                prepared.track.cells.insert(
                    number,
                    Cell {
                        image,
                        initial_image: None,
                        cell_name: None,
                        is_genga: imported.genga,
                    },
                );
                let slot = &mut prepared.positions[start_frame + offset];
                slot.reference = Reference::Number(number);
                slot.compatibility.local = None;
                changes.push(Change::DrawingPixels {
                    layer_index: index,
                    number: Some(number),
                    frame: Some(start_frame + offset),
                    rects: vec![],
                });
            }
            changes.extend(edited.insert_track(index, prepared, None)?);
            sources.push((index, imported.sources));
        }
        edited.reinstall_legacy_frames()?;
        for (index, paths) in sources {
            let id = edited.track_order[index];
            if let Some(track) = edited.tracks.get_mut(&id) {
                track.import_sources = paths;
            }
        }
        edited.set_selection_index(start_frame, first)?;
        changes.push(Change::Selection { layer_index: first });
        *self = edited;
        Ok(changes)
    }

    /// レイアウト用紙を一番下の下書きレイヤーとして各コマに入れる（`insert_layout_paper`）。
    /// 選択は用紙のすぐ上の列。失敗したら文書を変えない。
    pub fn insert_layout_paper(
        &mut self,
        name: impl Into<String>,
        image: RgbaImage,
    ) -> Result<ChangeSet, Error> {
        if image.width() != self.width || image.height() != self.height {
            return Err(invalid("用紙の大きさがキャンバスと違う"));
        }
        let mut edited = self.clone();
        if edited.blank.is_none() {
            edited.blank = Some(edited.blank_artwork()?);
        }
        let prepared = edited.blank_import_track(TrackSettings {
            name: name.into(),
            visible: true,
            opacity: 1.0,
            alpha_locked: false,
            is_paper: false,
            is_draft: true,
            color_filter_enabled: false,
            color_filter_rgb: None,
        })?;
        // 番号の無い絵（has_content だけ）として置き、link_layer_tracks の
        // install_legacy_frames で番号を付けてバンクへ移す。
        let mut prepared = prepared;
        for slot in &mut prepared.positions {
            if let Some(cell) = &mut slot.compatibility.local {
                cell.image = image.clone();
            }
            slot.compatibility.unnumbered_content = true;
        }
        let mut changes = edited.insert_track(0, prepared, None)?;
        edited.reinstall_legacy_frames()?;
        let frame = edited
            .frame_order
            .iter()
            .position(|&id| id == self.current_frame)
            .unwrap_or(0);
        let layer = 1.min(edited.track_order.len() - 1);
        edited.set_selection_index(frame, layer)?;
        changes.push(Change::Selection { layer_index: layer });
        *self = edited;
        Ok(changes)
    }
}

impl Document {
    /// 置いてある絵のうち、色塗り前の初期状態をまだ持たない絵の今の絵を初期状態にする
    /// （`InitialStateController.keep_cells`・`keep(confirm=False)`）。`layers` が None なら
    /// 全レイヤー。同じ絵（番号）は1回。初期状態にした数を返す。
    pub fn keep_initial_images(&mut self, layers: Option<&[usize]>) -> usize {
        let mut kept = 0;
        let order = self.track_order.clone();
        for (index, tid) in order.iter().enumerate() {
            if layers.is_some_and(|l| !l.contains(&index)) {
                continue;
            }
            let mut numbers = std::collections::BTreeSet::new();
            for fid in &self.frame_order {
                let Some(position) = self.sheet.get(fid).and_then(|r| r.positions.get(tid)) else {
                    continue;
                };
                if let Reference::Number(number) = position.reference {
                    numbers.insert(number);
                } else if position.compatibility.unnumbered_content {
                    let row = std::sync::Arc::make_mut(self.sheet.get_mut(fid).unwrap());
                    if let Some(cell) = row
                        .positions
                        .get_mut(tid)
                        .and_then(|p| p.compatibility.local.as_mut())
                    {
                        if cell.initial_image.is_none() {
                            cell.initial_image = Some(cell.image.clone());
                            kept += 1;
                        }
                    }
                }
            }
            if let Some(track) = self.tracks.get_mut(tid) {
                for number in numbers {
                    if let Some(cell) = track.cells.get_mut(&number) {
                        if cell.initial_image.is_none() {
                            cell.initial_image = Some(cell.image.clone());
                            kept += 1;
                        }
                    }
                }
            }
        }
        kept
    }

    /// 置いてある絵のうち、色塗り前の初期状態をまだ持たない絵の数。
    pub fn cells_without_initial(&self, layers: Option<&[usize]>) -> usize {
        self.clone().keep_initial_images(layers)
    }
}

/// キャンバスの大きさを変えるときに、元の絵を置く位置（9 マス）。`x`・`y` は 0 が左・上、
/// 1 が中央、2 が右・下。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Anchor {
    pub x: u8,
    pub y: u8,
}

impl Anchor {
    pub const TOP_LEFT: Self = Self { x: 0, y: 0 };

    /// 0〜2 でなければ None。
    pub fn new(x: u8, y: u8) -> Option<Self> {
        (x <= 2 && y <= 2).then_some(Self { x, y })
    }

    /// 元の大きさ `from` から `to` にしたとき、元の絵の左上が来る位置。中央で割り切れない
    /// 1 画素は、広げるときも狭めるときも右・下の側で足し引きする。
    fn offset(position: u8, from: usize, to: usize) -> i64 {
        let grow = to as i64 - from as i64;
        match position {
            0 => 0,
            1 => grow / 2,
            _ => grow,
        }
    }
}

/// 大きさを変えた絵。元の絵の左上を (`dx`, `dy`) に置き、はみ出す分は切り、足りない分は透明。
fn resized(
    image: &RgbaImage,
    width: usize,
    height: usize,
    dx: i64,
    dy: i64,
) -> Result<RgbaImage, Error> {
    let mut out = vec![0u8; width * height * 4];
    let (iw, ih) = (image.width() as i64, image.height() as i64);
    let (left, right) = (dx.max(0), (iw + dx).min(width as i64));
    let source = image.rgba();
    if left < right {
        let len = (right - left) as usize * 4;
        for y in dy.max(0)..(ih + dy).min(height as i64) {
            let from = (((y - dy) * iw + (left - dx)) * 4) as usize;
            let to = ((y * width as i64 + left) * 4) as usize;
            out[to..to + len].copy_from_slice(&source[from..from + len]);
        }
    }
    Ok(RgbaImage::from_rgba(width, height, &out)?.with_tag(image.tag()))
}

impl Document {
    /// キャンバスの大きさを変える（Qt の `replace_doc(w, h, preserve=True)`）。左上をそろえる。
    pub fn resize_canvas(&mut self, width: usize, height: usize) -> Result<bool, Error> {
        self.resize_canvas_at(width, height, Anchor::TOP_LEFT)
    }

    /// キャンバスの大きさを変え、元の絵を `anchor` の位置に置く。
    ///
    /// はみ出す分は切る。同じ絵を共有していた所は共有したまま。
    /// Qt は初期状態の絵を写さない（大きさが合わなくなる）が、ここでは同じように写す。
    pub fn resize_canvas_at(
        &mut self,
        width: usize,
        height: usize,
        anchor: Anchor,
    ) -> Result<bool, Error> {
        if width == 0 || height == 0 {
            return Err(invalid("キャンバスの大きさが 0"));
        }
        if (width, height) == (self.width, self.height) {
            return Ok(false);
        }
        let dx = Anchor::offset(anchor.x, self.width, width);
        let dy = Anchor::offset(anchor.y, self.height, height);
        let mut done: BTreeMap<u64, RgbaImage> = BTreeMap::new();
        let mut resize = |image: &mut RgbaImage| -> Result<(), Error> {
            if image.width() == 0 || image.height() == 0 {
                return Ok(());
            }
            let new = match done.get(&image.generation()) {
                Some(new) => new.clone(),
                None => {
                    let new = resized(image, width, height, dx, dy)?;
                    done.insert(image.generation(), new.clone());
                    new
                }
            };
            *image = new;
            Ok(())
        };
        let mut edited = self.clone();
        let mut cell = |cell: &mut Cell| -> Result<(), Error> {
            resize(&mut cell.image)?;
            if let Some(initial) = &mut cell.initial_image {
                resize(initial)?;
            }
            Ok(())
        };
        for track in edited.tracks.values_mut() {
            for c in track.cells.values_mut() {
                cell(c)?;
            }
        }
        for row in edited.sheet.values_mut() {
            for position in std::sync::Arc::make_mut(row).positions.values_mut() {
                let compat = &mut position.compatibility;
                if let Some(c) = &mut compat.local {
                    cell(c)?;
                }
                if let Some(c) = compat
                    .legacy
                    .as_mut()
                    .and_then(|l| l.legacy.as_mut())
                    .and_then(|l| l.artwork.as_mut())
                {
                    cell(c)?;
                }
            }
        }
        edited.width = width;
        edited.height = height;
        edited.blank = None;
        *self = edited;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1 画素ごとに赤の値が番号（1 から）の絵。
    fn numbered(w: usize, h: usize) -> RgbaImage {
        let mut px = Vec::new();
        for i in 0..w * h {
            px.extend_from_slice(&[i as u8 + 1, 0, 0, 255]);
        }
        RgbaImage::from_rgba(w, h, &px).unwrap()
    }

    fn reds(image: &RgbaImage) -> Vec<u8> {
        image.rgba().chunks(4).map(|p| p[0]).collect()
    }

    #[test]
    fn resized_places_the_picture_at_the_anchor() {
        // 2x2（1 2 / 3 4）を 4x3 に広げる。
        let image = numbered(2, 2);
        let at = |x, y| {
            reds(
                &resized(
                    &image,
                    4,
                    3,
                    Anchor::offset(x, 2, 4),
                    Anchor::offset(y, 2, 3),
                )
                .unwrap(),
            )
        };
        assert_eq!(at(0, 0), [1, 2, 0, 0, 3, 4, 0, 0, 0, 0, 0, 0]);
        // 中央：横は 1 ずつ、縦の余り 1 は下へ。
        assert_eq!(at(1, 1), [0, 1, 2, 0, 0, 3, 4, 0, 0, 0, 0, 0]);
        assert_eq!(at(2, 2), [0, 0, 0, 0, 0, 0, 1, 2, 0, 0, 3, 4]);
        // 3x3（1..9）を 2x2 に狭める：右下なら 5 6 / 8 9、中央なら余り 1 を右・下で切る。
        let image = numbered(3, 3);
        let at = |x, y| {
            reds(
                &resized(
                    &image,
                    2,
                    2,
                    Anchor::offset(x, 3, 2),
                    Anchor::offset(y, 3, 2),
                )
                .unwrap(),
            )
        };
        assert_eq!(at(2, 2), [5, 6, 8, 9]);
        assert_eq!(at(1, 1), [1, 2, 4, 5]);
        assert_eq!(at(0, 2), [4, 5, 7, 8]);
        // まったく重ならなければ透明。
        assert_eq!(reds(&resized(&image, 2, 2, 5, 0).unwrap()), [0, 0, 0, 0]);
        assert_eq!(Anchor::new(3, 0), None);
    }

    #[test]
    fn canvas_resize_moves_every_cell_to_the_anchor() {
        let mut doc = Document::new_blank(2, 2).unwrap();
        let images = vec![numbered(2, 2)];
        doc.import_image_tracks(1, vec![ImportedTrack::new("B", images)])
            .unwrap();
        let tid = doc.track_order()[1];
        assert!(doc
            .resize_canvas_at(4, 2, Anchor::new(2, 1).unwrap())
            .unwrap());
        assert_eq!(doc.size(), (4, 2));
        let cell = doc.track(tid).unwrap().cells.values().next().unwrap();
        assert_eq!(reds(&cell.image), [0, 0, 1, 2, 0, 0, 3, 4]);
    }

    fn image(doc: &Document, value: u8) -> RgbaImage {
        let (w, h) = doc.size();
        RgbaImage::from_rgba(w, h, &vec![value; w * h * 4]).unwrap()
    }

    #[test]
    fn sequence_is_numbered_from_the_current_frame() {
        let mut doc = Document::new_blank(4, 3).unwrap();
        doc.ensure_frame_count(2).unwrap();
        doc.set_selection_index(1, 0).unwrap();
        let images = vec![image(&doc, 10), image(&doc, 20), image(&doc, 30)];
        let mut track = ImportedTrack::new("B", images);
        track.draft = true;
        track.sources = Some(vec!["a.png".into()]);
        doc.import_image_tracks(1, vec![track]).unwrap();
        assert_eq!(doc.frame_order().len(), 4);
        let tid = doc.track_order()[1];
        let track = doc.track(tid).unwrap();
        assert!(track.settings.is_draft);
        assert_eq!(track.settings.name, "B");
        assert_eq!(track.cells.len(), 3);
        assert_eq!(
            track.import_sources.as_deref(),
            Some(&["a.png".to_string()][..])
        );
        let refs: Vec<_> = doc
            .frame_order()
            .iter()
            .map(|f| doc.frame(*f).unwrap().positions[&tid].reference)
            .collect();
        assert!(matches!(refs[0], Reference::Empty));
        assert!(matches!(refs[1], Reference::Number(n) if n.get() == 1));
        assert!(matches!(refs[3], Reference::Number(n) if n.get() == 3));
        assert_eq!(doc.selection(), (doc.frame_order()[1], tid));
        assert_eq!(doc.cells_without_initial(Some(&[1])), 3);
        assert_eq!(doc.keep_initial_images(Some(&[1])), 3);
        assert_eq!(doc.keep_initial_images(None), 0);
    }

    #[test]
    fn wrong_size_leaves_the_document() {
        let mut doc = Document::new_blank(4, 3).unwrap();
        let bad = RgbaImage::blank(2, 2).unwrap();
        let before = doc.to_graph_text().0;
        assert!(doc
            .import_image_tracks(0, vec![ImportedTrack::new("B", vec![bad])])
            .is_err());
        assert!(doc
            .insert_layout_paper("用紙", RgbaImage::blank(1, 1).unwrap())
            .is_err());
        assert_eq!(doc.to_graph_text().0, before);
    }

    #[test]
    fn resize_keeps_the_top_left_and_sharing() {
        let mut doc = Document::new_blank(2, 2).unwrap();
        doc.ensure_frame_count(2).unwrap();
        let px: Vec<u8> = (0..16).collect();
        let art = RgbaImage::from_rgba(2, 2, &px).unwrap();
        doc.import_image_tracks(0, vec![ImportedTrack::new("B", vec![art])])
            .unwrap();
        assert!(doc.resize_canvas(3, 1).unwrap());
        assert!(!doc.resize_canvas(3, 1).unwrap());
        assert_eq!(doc.size(), (3, 1));
        let tid = doc.track_order()[1];
        let cell = doc.track(tid).unwrap().cells.values().next().unwrap();
        assert_eq!(cell.image.rgba(), &[0, 1, 2, 3, 4, 5, 6, 7, 0, 0, 0, 0]);
        let first = doc.track_order()[0];
        for f in doc.frame_order() {
            let local = doc.frame(*f).unwrap().positions[&first]
                .compatibility
                .local
                .as_ref();
            assert_eq!(
                local.map(|c| (c.image.width(), c.image.height())),
                Some((3, 1))
            );
        }
    }

    #[test]
    fn paper_goes_under_every_layer() {
        let mut doc = Document::new_blank(4, 3).unwrap();
        let paper = image(&doc, 200);
        doc.insert_layout_paper("レイアウト用紙", paper).unwrap();
        let tid = doc.track_order()[0];
        let track = doc.track(tid).unwrap();
        assert!(track.settings.is_draft);
        assert_eq!(track.cells.len(), 1);
        assert_eq!(doc.selection().1, doc.track_order()[1]);
    }
}
