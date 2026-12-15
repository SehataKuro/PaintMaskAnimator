//! 連番の表示で、シートに置いていない番号の絵を見る・描く。
//!
//! 選択と描画はシートのコマ（と列）を指すので、シートに置いていない番号（連番保管の絵、
//! 兼用カットでほかのタイムラインだけが使う絵）はそのままでは選べない。連番の表示で
//! そうした番号を選ぶと、末尾に仮のコマを足し、その列の位置を「配置待ち」としてその番号に
//! 向ける（`pending` の位置はシートの表示・書き出しには出ず、絵はバンクのものを指す）。
//!
//! 仮のコマは [`Document::clear_sequence_views`] で取り除く。シートの表示へ戻る・
//! タイムラインを切り替える・保存するときに取り除き、配置待ちとしてシートへ置かれない
//! ようにする。仮のコマに描いた絵はバンクに残る。

use super::model::{CellNumber, Document, Reference};
use crate::Error;

fn invalid(reason: &str) -> Error {
    Error::Invalid(format!("連番の表示：{reason}"))
}

impl Document {
    /// 連番の表示で列 `layer_index` の番号 `number` を見るコマ。シートにあればそのコマ、
    /// 無ければ仮のコマを足して返す。バンクに無い番号はエラー。
    pub fn sequence_view_column(
        &mut self,
        layer_index: usize,
        number: CellNumber,
    ) -> Result<usize, Error> {
        if let Some(column) = self.sequence_number_column(layer_index, number.get()) {
            return Ok(column);
        }
        let track = *self
            .track_order
            .get(layer_index)
            .ok_or_else(|| invalid("範囲外の列"))?;
        if !self.tracks[&track].cells.contains_key(&number) {
            return Err(invalid("バンクに無い番号"));
        }
        let column = self.frame_order.len();
        self.ensure_frame_count(column + 1)?;
        let position = self.position_mut(column, track);
        position.reference = Reference::Number(number);
        position.pending = true;
        position.compatibility.local = None;
        self.sequence_views.push(self.frame_order[column]);
        Ok(column)
    }

    /// 仮のコマがあるか。
    pub fn has_sequence_views(&self) -> bool {
        self.sequence_views
            .iter()
            .any(|id| self.frame_order.contains(id))
    }

    /// 仮のコマを取り除く。仮のコマにほかの配置待ち（連番で足した絵など）が入っていれば、
    /// 仮の位置だけを未使用に戻してコマは残す。今のコマが消えたら、残ったコマのうち
    /// 同じ番号のコマ（無ければ最後のコマ）にする。
    pub fn clear_sequence_views(&mut self) -> Result<bool, Error> {
        let views = std::mem::take(&mut self.sequence_views);
        let mut changed = false;
        let current = self.current_frame;
        let active = self.active_layer;
        let current_number = self
            .sheet
            .get(&current)
            .and_then(|row| row.positions.get(&active))
            .and_then(|position| position.number());
        let blank = self.blank_artwork()?;
        for id in views {
            let Some(column) = self.frame_order.iter().position(|f| *f == id) else {
                continue;
            };
            changed = true;
            let row = &self.sheet[&id];
            // 仮のコマで向けた位置は、配置待ちで絵を指す位置。ほかに内容があればコマは残す。
            let view_tracks: Vec<_> = row
                .positions
                .iter()
                .filter(|(_, p)| p.pending && matches!(p.reference, Reference::Number(_)))
                .map(|(track, _)| *track)
                .collect();
            let others_used = row.positions.iter().any(|(track, p)| {
                !view_tracks.contains(track)
                    && (p.pending
                        || p.reference != Reference::Empty
                        || p.compatibility.unnumbered_content
                        || p.compatibility.retained_number.is_some())
            });
            if others_used || view_tracks.len() > 1 {
                for track in view_tracks {
                    let position = self.position_mut(column, track);
                    *position = Default::default();
                    position.compatibility.local = Some(super::model::Cell {
                        image: blank.clone(),
                        initial_image: None,
                        cell_name: None,
                        is_genga: false,
                    });
                }
                continue;
            }
            self.frame_order.remove(column);
            self.sheet.remove(&id);
        }
        if !self.frame_order.contains(&self.current_frame) {
            let placed = current_number.and_then(|number| {
                self.frame_order.iter().copied().find(|frame| {
                    self.sheet[frame]
                        .positions
                        .get(&active)
                        .is_some_and(|p| p.reference == Reference::Number(number) && !p.pending)
                })
            });
            self.current_frame = placed.unwrap_or(*self.frame_order.last().unwrap());
        }
        Ok(changed)
    }

    /// 連番の表示で、今の番号から `step` だけ進めた番号（シートに置いていない番号も含む、
    /// 番号順）。`wrap` なら端で反対側へ回る。`step` の大きさが番号の数以上なら端へ。
    pub fn sequence_step_number(
        &self,
        layer_index: usize,
        current: usize,
        step: i64,
        wrap: bool,
    ) -> Option<CellNumber> {
        let numbers: Vec<CellNumber> = self
            .sequence_entries(layer_index)
            .into_iter()
            .map(|entry| entry.number)
            .collect();
        if numbers.is_empty() || step == 0 {
            return None;
        }
        let track = *self.track_order.get(layer_index)?;
        let current_number = self
            .frame_order
            .get(current)
            .and_then(|frame| self.sheet[frame].positions.get(&track))
            .and_then(|position| position.number());
        let len = numbers.len() as i64;
        let index = numbers
            .iter()
            .position(|number| Some(*number) == current_number)
            .map_or(if step > 0 { -1 } else { len }, |i| i as i64);
        let target = if step.abs() >= len {
            if step > 0 {
                len - 1
            } else {
                0
            }
        } else if wrap {
            (index + step).rem_euclid(len)
        } else {
            (index + step).clamp(0, len - 1)
        };
        numbers.get(target as usize).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::RgbaImage;
    use crate::import::clip::{AnimationLayer, CelKey};

    fn document() -> Document {
        let cel = |v: u8| RgbaImage::from_rgba(2, 1, &[v, 0, 0, 255, 0, 0, 0, 0]).unwrap();
        let layers = [AnimationLayer {
            name: "A".into(),
            keys: vec![
                CelKey {
                    frame: 0,
                    tag: "1".into(),
                },
                CelKey {
                    frame: 2,
                    tag: "3".into(),
                },
            ],
            cels: vec![
                ("1".into(), cel(1)),
                ("2".into(), cel(2)),
                ("3".into(), cel(3)),
                ("4".into(), cel(4)),
            ],
        }];
        Document::from_animation(2, 1, 0, 3, &layers, (2, 1))
            .unwrap()
            .document
    }

    fn number(v: i64) -> CellNumber {
        CellNumber::new(v).unwrap()
    }

    #[test]
    fn unplaced_numbers_get_a_temporary_column_and_leave_no_trace() {
        let mut doc = document();
        assert_eq!(doc.frame_order().len(), 4);
        // シートにある番号はそのコマ。
        assert_eq!(doc.sequence_view_column(0, number(3)).unwrap(), 2);
        // 置いていない番号2は、末尾の仮のコマで見る。
        let column = doc.sequence_view_column(0, number(2)).unwrap();
        assert_eq!(column, 4);
        assert_eq!(doc.position_cell(column, 0).unwrap().image.rgba()[0], 2);
        // 2回目は同じコマ。
        assert_eq!(doc.sequence_view_column(0, number(2)).unwrap(), 4);
        assert_eq!(doc.sequence_number_column(0, 2), Some(4));
        doc.set_selection_index(column, 0).unwrap();
        // シートの表示には出ない。
        let track = doc.track_order()[0];
        let row = doc.frame(doc.frame_order()[column]).unwrap();
        assert_eq!(row.positions[&track].reference_for(false), Reference::Empty);
        // 保存しても残らない。
        let payload = super::super::v2::project(&doc, &serde_json::json!({}))
            .unwrap()
            .payload;
        assert_eq!(payload["frame_durations"].as_array().unwrap().len(), 4);
        assert!(doc.clear_sequence_views().unwrap());
        assert_eq!(doc.frame_order().len(), 4);
        assert!(!doc.has_pending_positions());
        // 今のコマが消えたら、最後のコマへ。
        assert_eq!(doc.selection().0, *doc.frame_order().last().unwrap());
        assert!(doc.sequence_view_column(0, number(9)).is_err());
    }

    #[test]
    fn stepping_visits_every_number_in_order() {
        let doc = document();
        let step = |current, s, wrap| {
            doc.sequence_step_number(0, current, s, wrap)
                .map(|n| n.get())
        };
        assert_eq!(step(0, 1, false), Some(2));
        assert_eq!(step(2, -1, false), Some(2));
        assert_eq!(step(2, 1, false), Some(4));
        assert_eq!(step(0, -1, true), Some(4));
        assert_eq!(step(2, 1_000_000, false), Some(4));
        assert_eq!(step(2, -1_000_000, false), Some(1));
    }
}
