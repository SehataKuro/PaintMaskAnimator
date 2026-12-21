//! 一つの文書に複数のタイムライン（シート）を持つ（兼用カット）。
//!
//! 絵（列のバンク）と列の設定は全タイムラインで共有し、シート（コマの並び・尺・位置）だけを
//! タイムラインごとに持つ。今のタイムラインのシートは文書の本体（`frame_order`・`sheet`・
//! `current_frame`）にあり、ほかのタイムラインは [`StoredTimeline`] に控えておく。
//! 切り替えると本体と控えを入れ替えるので、ほかの命令は今のタイムラインだけを見ればよい。
//!
//! 控えのシートは列の追加・削除や絵の削除に追いつかないことがある。切り替えるとき
//! （と保存するとき）に [`Document::reconcile_timeline`] で今の列と絵に合わせる。
//! 番号の付け替え（`apply_number_mapping`）だけは控えにもその場で当てる。

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{json, Value};

use super::model::{
    Cell, CellNumber, Document, Frame, FrameId, Position, Reference, Sheet, TrackId,
};
use crate::Error;

/// 今ではないタイムラインのシート。
#[derive(Clone, Debug)]
pub struct StoredTimeline {
    pub(super) name: String,
    pub(super) frame_order: Vec<FrameId>,
    pub(super) sheet: Sheet,
    pub(super) current_frame: FrameId,
}

/// 文書のタイムラインの一覧。今のタイムラインの中身は文書の本体にある。
#[derive(Clone, Debug, Default)]
pub struct Timelines {
    /// 今のタイムラインの名前（名前の無い文書では空）。
    pub(super) active_name: String,
    /// 今のタイムラインの、一覧での位置。
    pub(super) active: usize,
    /// 今のタイムラインを除いた一覧（表示順）。
    pub(super) others: Vec<StoredTimeline>,
}

fn invalid(reason: &str) -> Error {
    Error::Invalid(format!("タイムライン：{reason}"))
}

/// 保存したシートの一つの位置（[`Document::timelines_value`] の書き方）。
fn position_value(position: &Position) -> Value {
    let reference = match position.reference_for(false) {
        Reference::Number(number) => json!(number.get()),
        Reference::Blank => json!("o"),
        Reference::Empty => Value::Null,
    };
    if !position.blank_start && position.tween.is_none() && position.tween_member.is_none() {
        return reference;
    }
    json!([
        reference,
        position.blank_start,
        position.tween.clone().unwrap_or(Value::Null),
        position
            .tween_member
            .clone()
            .map_or(Value::Null, Value::String),
    ])
}

impl Document {
    /// タイムラインの数（1 以上）。
    pub fn timeline_count(&self) -> usize {
        self.timelines.others.len() + 1
    }

    /// 今のタイムラインの一覧での位置。
    pub fn active_timeline(&self) -> usize {
        self.timelines.active
    }

    /// タイムラインの名前を表示順で返す。
    pub fn timeline_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .timelines
            .others
            .iter()
            .map(|t| t.name.clone())
            .collect();
        names.insert(self.timelines.active, self.timelines.active_name.clone());
        names
    }

    /// 今のタイムラインを、一覧の `index` 番目に並べ替える（ほかの並びは保つ）。
    pub fn move_active_timeline(&mut self, index: usize) -> Result<(), Error> {
        if index >= self.timeline_count() {
            return Err(invalid("範囲外のタイムライン"));
        }
        self.timelines.active = index;
        Ok(())
    }

    /// 今のタイムラインの名前を付け替える。
    pub fn set_active_timeline_name(&mut self, name: &str) {
        self.timelines.active_name = name.to_string();
    }

    /// 一覧の `index` のタイムラインへ切り替える。配置待ちの位置があれば切り替えない
    /// （呼び出し側で先に配置するか取り除くこと）。
    pub fn switch_timeline(&mut self, index: usize) -> Result<(), Error> {
        if index >= self.timeline_count() {
            return Err(invalid("範囲外のタイムライン"));
        }
        if index == self.timelines.active {
            return Ok(());
        }
        self.clear_sequence_views()?;
        if self.has_pending_positions() {
            return Err(invalid("配置待ちの絵がある"));
        }
        let mut all = std::mem::take(&mut self.timelines.others);
        all.insert(
            self.timelines.active,
            StoredTimeline {
                name: std::mem::take(&mut self.timelines.active_name),
                frame_order: std::mem::take(&mut self.frame_order),
                sheet: std::mem::take(&mut self.sheet),
                current_frame: self.current_frame,
            },
        );
        let mut target = all.remove(index);
        self.reconcile_timeline(&mut target)?;
        self.frame_order = target.frame_order;
        self.sheet = target.sheet;
        self.current_frame = target.current_frame;
        self.timelines = Timelines {
            active_name: target.name,
            active: index,
            others: all,
        };
        Ok(())
    }

    /// 別の文書の今のシートを、この文書の最後のタイムラインとして足す。列は表示順で
    /// 対応させる（列の数が同じこと）。絵はこの文書のバンクを使い、無い番号は未使用にする。
    pub fn push_timeline_from(&mut self, other: &Document, name: &str) -> Result<(), Error> {
        if other.track_order.len() != self.track_order.len() {
            return Err(invalid("列の数が違う"));
        }
        let tracks: BTreeMap<_, _> = other
            .track_order
            .iter()
            .copied()
            .zip(self.track_order.iter().copied())
            .collect();
        let count = other.frame_order.len() as u64;
        let next = self
            .next_frame_id
            .checked_add(count)
            .ok_or(Error::TimelineSizeOverflow)?;
        let mut frame_order = Vec::with_capacity(other.frame_order.len());
        let mut sheet = Sheet::new();
        let mut current_frame = FrameId(self.next_frame_id);
        for (offset, id) in other.frame_order.iter().enumerate() {
            let new_id = FrameId(self.next_frame_id + offset as u64);
            if *id == other.current_frame {
                current_frame = new_id;
            }
            let row = &other.sheet[id];
            let positions = row
                .positions
                .iter()
                .filter_map(|(track, position)| Some((*tracks.get(track)?, position.clone())))
                .collect();
            frame_order.push(new_id);
            sheet.insert(
                new_id,
                Arc::new(Frame {
                    duration: row.duration,
                    positions,
                }),
            );
        }
        self.next_frame_id = next;
        let mut stored = StoredTimeline {
            name: name.to_string(),
            frame_order,
            sheet,
            current_frame,
        };
        self.reconcile_timeline(&mut stored)?;
        self.timelines.others.push(stored);
        Ok(())
    }

    /// 控えのシートを今の列と絵に合わせる。無くなった列の位置は捨て、増えた列には未使用の
    /// 位置を足し、バンクに無い番号を指す位置は未使用にする。
    pub(super) fn reconcile_timeline(&self, stored: &mut StoredTimeline) -> Result<(), Error> {
        if stored.frame_order.is_empty() {
            return Err(invalid("コマが無い"));
        }
        if !stored.frame_order.contains(&stored.current_frame) {
            stored.current_frame = stored.frame_order[0];
        }
        let mut empty = Position::default();
        empty.compatibility.local = Some(Cell {
            image: self.blank_artwork()?,
            initial_image: None,
            cell_name: None,
            is_genga: false,
        });
        for id in &stored.frame_order {
            let row = stored
                .sheet
                .get_mut(id)
                .ok_or_else(|| invalid("コマの行が無い"))?;
            let needs = row.positions.len() != self.track_order.len()
                || row.positions.iter().any(|(track, position)| {
                    !self.tracks.contains_key(track) || self.dangling(*track, position)
                });
            if !needs {
                continue;
            }
            let row = Arc::make_mut(row);
            row.positions
                .retain(|track, _| self.tracks.contains_key(track));
            for track in &self.track_order {
                let position = row.positions.entry(*track).or_insert_with(|| empty.clone());
                if self.dangling(*track, position) {
                    *position = empty.clone();
                }
            }
        }
        Ok(())
    }

    /// 位置がバンクに無い番号を指しているか。
    fn dangling(&self, track: super::model::TrackId, position: &Position) -> bool {
        let Some(bank) = self.tracks.get(&track) else {
            return true;
        };
        [
            position.reference_for(false),
            position.reference_for(true),
            position.reference,
        ]
        .into_iter()
        .chain(
            position
                .compatibility
                .retained_number
                .map(Reference::Number),
        )
        .any(|reference| matches!(reference, Reference::Number(n) if !bank.cells.contains_key(&n)))
    }

    /// 列 `track` の位置を、すべてのタイムラインについて一覧の順に（各シートはコマ順）。
    /// 兼用カットの番号の正規化で、カットをまたいだ登場順を求めるのに使う。
    pub(super) fn positions_across_timelines<'a>(&'a self, track: TrackId) -> Vec<&'a Position> {
        fn sheet_positions<'a>(
            frame_order: &'a [FrameId],
            sheet: &'a Sheet,
            track: TrackId,
        ) -> impl Iterator<Item = &'a Position> {
            frame_order
                .iter()
                .filter_map(move |id| sheet.get(id)?.positions.get(&track))
        }
        let (before, after) = self
            .timelines
            .others
            .split_at(self.timelines.active.min(self.timelines.others.len()));
        let stored = |t: &'a StoredTimeline| sheet_positions(&t.frame_order, &t.sheet, track);
        before
            .iter()
            .flat_map(stored)
            .chain(sheet_positions(&self.frame_order, &self.sheet, track))
            .chain(after.iter().flat_map(stored))
            .collect()
    }

    /// 控えのシートすべてに `edit` を当てる（番号の付け替えなど）。
    pub(super) fn for_each_stored_row(&mut self, mut edit: impl FnMut(&mut Frame)) {
        for stored in &mut self.timelines.others {
            for row in stored.sheet.values_mut() {
                edit(Arc::make_mut(row));
            }
        }
    }

    /// 保存用の値。タイムラインが一つなら None（今までの形のまま）。
    ///
    /// `{"active": 今の位置, "items": [...]}`。今のタイムラインは `{"name"}` だけで、
    /// シートは project.json の本体（frame_durations・tracks の sheet）にある。ほかは
    /// `{"name", "current_frame", "frame_durations", "tracks": [[位置, ...], ...]}`。
    /// 位置は番号・`"o"`（空セル）・null（未使用）か、`[参照, 空キーの始まり, 補間, 中割り]`。
    pub fn timelines_value(&self) -> Result<Option<Value>, Error> {
        if self.timelines.others.is_empty() {
            return Ok(None);
        }
        let mut items = Vec::new();
        for (index, name) in self.timeline_names().into_iter().enumerate() {
            if index == self.timelines.active {
                items.push(json!({ "name": name }));
                continue;
            }
            let other = if index < self.timelines.active {
                index
            } else {
                index - 1
            };
            let mut stored = self.timelines.others[other].clone();
            self.reconcile_timeline(&mut stored)?;
            let durations: Vec<_> = stored
                .frame_order
                .iter()
                .map(|id| stored.sheet[id].duration)
                .collect();
            let tracks: Vec<Value> = self
                .track_order
                .iter()
                .map(|track| {
                    Value::Array(
                        stored
                            .frame_order
                            .iter()
                            .map(|id| position_value(&stored.sheet[id].positions[track]))
                            .collect(),
                    )
                })
                .collect();
            let current = stored
                .frame_order
                .iter()
                .position(|id| *id == stored.current_frame)
                .unwrap_or(0);
            items.push(json!({
                "name": name,
                "current_frame": current,
                "frame_durations": durations,
                "tracks": tracks,
            }));
        }
        Ok(Some(json!({
            "active": self.timelines.active,
            "items": items,
        })))
    }

    /// [`Self::timelines_value`] の値を読み込む。null なら何もしない。読めない控えのシートは
    /// 文書全体を読めなくしないよう、エラーにする（呼び出し側で知らせる）。
    pub fn load_timelines(&mut self, value: &Value) -> Result<(), Error> {
        if value.is_null() {
            return Ok(());
        }
        let items = value["items"]
            .as_array()
            .ok_or_else(|| invalid("items が無い"))?;
        let active = value["active"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|&n| n < items.len())
            .ok_or_else(|| invalid("active が不正"))?;
        let blank = self.blank_artwork()?;
        let local = |position: &mut Position| {
            position.compatibility.local = Some(Cell {
                image: blank.clone(),
                initial_image: None,
                cell_name: None,
                is_genga: false,
            });
        };
        let mut others = Vec::new();
        let mut active_name = String::new();
        for (index, item) in items.iter().enumerate() {
            let name = item["name"].as_str().unwrap_or_default().to_string();
            if index == active {
                active_name = name;
                continue;
            }
            let durations = item["frame_durations"]
                .as_array()
                .filter(|d| !d.is_empty())
                .ok_or_else(|| invalid("frame_durations が不正"))?;
            let tracks = item["tracks"]
                .as_array()
                .filter(|t| t.len() == self.track_order.len())
                .ok_or_else(|| invalid("tracks の数が違う"))?;
            let mut frame_order = Vec::with_capacity(durations.len());
            let mut sheet = Sheet::new();
            for (row, duration) in durations.iter().enumerate() {
                let id = FrameId(self.next_frame_id);
                self.next_frame_id = self
                    .next_frame_id
                    .checked_add(1)
                    .ok_or(Error::TimelineSizeOverflow)?;
                let duration = duration
                    .as_i64()
                    .filter(|d| *d > 0)
                    .ok_or_else(|| invalid("尺が不正"))?;
                let mut positions = BTreeMap::new();
                for (track, column) in self.track_order.iter().zip(tracks) {
                    let column = column
                        .as_array()
                        .filter(|c| c.len() == durations.len())
                        .ok_or_else(|| invalid("位置の数が違う"))?;
                    let entry = &column[row];
                    let (reference, extra) = match entry {
                        Value::Array(parts) => (parts.first().unwrap_or(&Value::Null), Some(parts)),
                        other => (other, None),
                    };
                    let mut position = Position {
                        reference: match reference {
                            Value::Null => Reference::Empty,
                            Value::String(s) if s == "o" => Reference::Blank,
                            other => Reference::Number(CellNumber::new(
                                other.as_i64().ok_or_else(|| invalid("番号が不正"))?,
                            )?),
                        },
                        ..Position::default()
                    };
                    if let Some(parts) = extra {
                        position.blank_start = parts.get(1).and_then(Value::as_bool) == Some(true);
                        position.tween = parts.get(2).and_then(super::v2::sanitize_tween);
                        position.tween_member =
                            parts.get(3).and_then(Value::as_str).map(str::to_string);
                    }
                    if !matches!(position.reference, Reference::Number(_)) {
                        local(&mut position);
                    }
                    positions.insert(*track, position);
                }
                frame_order.push(id);
                sheet.insert(
                    id,
                    Arc::new(Frame {
                        duration,
                        positions,
                    }),
                );
            }
            let current = item["current_frame"]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .and_then(|n| frame_order.get(n).copied())
                .unwrap_or(frame_order[0]);
            let mut stored = StoredTimeline {
                name,
                frame_order,
                sheet,
                current_frame: current,
            };
            self.reconcile_timeline(&mut stored)?;
            others.push(stored);
        }
        self.timelines = Timelines {
            active_name,
            active,
            others,
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::RgbaImage;
    use crate::import::clip::{AnimationLayer, CelKey};
    use crate::project::archive::{open_project, save_project, SaveOptions};
    use crate::project::json::{parse, Json};
    use crate::project::zip::ZipTime;

    fn key(frame: i64, tag: &str) -> CelKey {
        CelKey {
            frame,
            tag: tag.into(),
        }
    }

    fn cel(v: u8) -> RgbaImage {
        RgbaImage::from_rgba(2, 1, &[v, 0, 0, 255, 0, 0, 0, 0]).unwrap()
    }

    fn layers(keys: Vec<CelKey>) -> Vec<AnimationLayer> {
        vec![AnimationLayer {
            name: "A".into(),
            keys,
            cels: vec![
                ("1".into(), cel(1)),
                ("2".into(), cel(2)),
                ("3".into(), cel(3)),
            ],
        }]
    }

    fn n(v: i64) -> Reference {
        Reference::Number(CellNumber::new(v).unwrap())
    }

    /// c028 相当（A1・A2、4コマ）と c034 相当（A3、2コマ）の兼用カット。
    fn shared_cut() -> Document {
        let first =
            Document::from_animation(2, 1, 0, 3, &layers(vec![key(0, "1"), key(2, "2")]), (2, 1))
                .unwrap();
        let second =
            Document::from_animation(2, 1, 0, 1, &layers(vec![key(0, "3")]), (2, 1)).unwrap();
        let mut doc = first.document;
        doc.set_active_timeline_name("c028");
        doc.push_timeline_from(&second.document, "c034").unwrap();
        doc
    }

    fn refs(doc: &Document) -> Vec<Reference> {
        let track = doc.track_order()[0];
        doc.frame_order()
            .iter()
            .map(|id| doc.frame(*id).unwrap().positions[&track].reference)
            .collect()
    }

    #[test]
    fn timelines_share_the_bank_and_switch_sheets() {
        let mut doc = shared_cut();
        assert_eq!(doc.timeline_names(), ["c028", "c034"]);
        assert_eq!(refs(&doc), [n(1), n(1), n(2), n(2)]);
        doc.switch_timeline(1).unwrap();
        assert_eq!(doc.active_timeline(), 1);
        assert_eq!(refs(&doc), [n(3), n(3)]);
        // 絵はバンクで共有している（同じ列の同じ番号）。
        let track = doc.track_order()[0];
        assert_eq!(doc.track(track).unwrap().cells.len(), 3);
        doc.switch_timeline(0).unwrap();
        assert_eq!(refs(&doc), [n(1), n(1), n(2), n(2)]);
        assert_eq!(doc.timeline_names(), ["c028", "c034"]);
    }

    #[test]
    fn renumbering_follows_into_other_timelines() {
        let mut doc = shared_cut();
        // 番号1の後ろに連番の空きを入れると、2以降が一つずつ送られる。
        doc.insert_sequence_blank(0, 1, None).unwrap();
        doc.clear_sequence_views().unwrap();
        doc.place_pending_entries().unwrap();
        doc.switch_timeline(1).unwrap();
        assert_eq!(refs(&doc), [n(4), n(4)]);
    }

    #[test]
    fn removed_tracks_and_cells_are_reconciled_on_switch() {
        let mut doc = shared_cut();
        doc.add_track().unwrap();
        doc.switch_timeline(1).unwrap();
        let added = doc.track_order()[1];
        let row = doc.frame(doc.frame_order()[0]).unwrap();
        assert_eq!(row.positions[&added].reference, Reference::Empty);
        doc.switch_timeline(0).unwrap();
        // 番号3の絵を消すと、c034 の位置は未使用になる。
        doc.delete_sequence_entry(0, CellNumber::new(3).unwrap())
            .unwrap();
        doc.switch_timeline(1).unwrap();
        assert_eq!(refs(&doc), [Reference::Empty, Reference::Empty]);
    }

    #[test]
    fn timelines_survive_save_and_open() {
        let mut doc = shared_cut();
        doc.switch_timeline(1).unwrap();
        let metadata = parse("{}").unwrap().value;
        let options = SaveOptions::new(ZipTime(2026, 12, 15, 0, 0, 0));
        let bytes = save_project(&doc, &metadata, &options, None).unwrap();
        let opened = open_project(&bytes).unwrap();
        assert!(
            !matches!(&opened.metadata, Json::Object(f) if f.iter().any(|(k, _)| k == "timelines"))
        );
        let mut reopened = opened.document;
        assert_eq!(reopened.timeline_names(), ["c028", "c034"]);
        assert_eq!(reopened.active_timeline(), 1);
        assert_eq!(refs(&reopened), [n(3), n(3)]);
        reopened.switch_timeline(0).unwrap();
        assert_eq!(refs(&reopened), [n(1), n(1), n(2), n(2)]);
        // 保存し直しても同じ。
        let again = save_project(&reopened, &metadata, &options, None).unwrap();
        let mut twice = open_project(&again).unwrap().document;
        assert_eq!(twice.active_timeline(), 0);
        twice.switch_timeline(1).unwrap();
        assert_eq!(refs(&twice), [n(3), n(3)]);
    }

    #[test]
    fn shared_cuts_normalize_across_timelines() {
        // 既に c028 → c034 の順に並んでいれば、どちらで見ても振り直すものは無い。
        let mut doc = shared_cut();
        assert!(doc.normalization_changes(0).is_empty());
        doc.switch_timeline(1).unwrap();
        assert!(doc.normalization_changes(0).is_empty());

        // c028 が 1・3、c034 が 2 を使う：カットをまたいだ登場順は 1, 3, 2。
        let first =
            Document::from_animation(2, 1, 0, 3, &layers(vec![key(0, "1"), key(2, "3")]), (2, 1))
                .unwrap();
        let second =
            Document::from_animation(2, 1, 0, 1, &layers(vec![key(0, "2")]), (2, 1)).unwrap();
        let mut doc = first.document;
        doc.set_active_timeline_name("c028");
        doc.push_timeline_from(&second.document, "c034").unwrap();
        doc.switch_timeline(1).unwrap();
        // c034 だけなら 2 → 1 だが、タイムラインの一覧の順（c028 が先）で振る。
        let changes: Vec<_> = doc
            .normalization_changes(0)
            .into_iter()
            .map(|(a, b)| (a.get(), b.get()))
            .collect();
        assert_eq!(changes, [(3, 2), (2, 3)]);
        doc.normalize_sheet_numbers(&[0]).unwrap();
        assert_eq!(refs(&doc), [n(3), n(3)]);
        let track = doc.track_order()[0];
        assert_eq!(
            doc.track(track).unwrap().cells[&CellNumber::new(3).unwrap()]
                .image
                .rgba()[0],
            2
        );
        doc.switch_timeline(0).unwrap();
        assert_eq!(refs(&doc), [n(1), n(1), n(2), n(2)]);
        assert!(doc.normalization_changes(0).is_empty());
    }

    #[test]
    fn a_single_timeline_saves_as_before() {
        let doc = Document::from_animation(2, 1, 0, 1, &layers(vec![key(0, "1")]), (2, 1))
            .unwrap()
            .document;
        assert!(doc.timelines_value().unwrap().is_none());
    }
}
