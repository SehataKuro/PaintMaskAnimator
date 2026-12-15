//! 連番の表示で、表の一列（A5・B5・C5 …）をそのまま重ねて見る・描く。
//!
//! 選択と描画はシートのコマ（と列）を指すが、シートのコマはレイヤーごとに番号がばらばら
//! で、シートに置いていない番号（連番保管の絵、兼用カットでほかのタイムラインだけが使う絵）
//! も選べない。連番の表示で列を選ぶと、末尾に仮のコマ（列のコマ）を足し、その番号の絵を
//! 持つすべてのレイヤーの位置を「配置待ち」としてその番号に向ける（`pending` の位置は
//! シートの表示・書き出しには出ず、絵はバンクのものを指すので、描けばシートの絵も変わる）。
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
    /// 連番の表示で、列 `layer_index` を選んだまま番号 `number` の列を見るコマ
    /// （[`Self::sequence_column_view`]。選んだレイヤーがシートのどのコマにその番号を
    /// 置いていても、シートのコマではなく列のコマ）。どのレイヤーにも無い番号はエラー。
    pub fn sequence_view_column(
        &mut self,
        layer_index: usize,
        number: CellNumber,
    ) -> Result<usize, Error> {
        if layer_index >= self.track_order.len() {
            return Err(invalid("範囲外の列"));
        }
        self.sequence_column_view(number)
    }

    /// 番号 `number` の列のコマ：その番号の絵を持つすべてのレイヤーをその番号に向けた
    /// 仮のコマ。前に足したものがあればそれを返す。どのレイヤーにも無い番号はエラー。
    pub fn sequence_column_view(&mut self, number: CellNumber) -> Result<usize, Error> {
        let tracks: Vec<_> = self
            .track_order
            .iter()
            .copied()
            .filter(|track| self.tracks[track].cells.contains_key(&number))
            .collect();
        if tracks.is_empty() {
            return Err(invalid("どのレイヤーにも無い番号"));
        }
        let existing = self.frame_order.iter().position(|id| {
            self.sequence_views.contains(id)
                && self.sheet[id].positions.iter().all(|(track, p)| {
                    if tracks.contains(track) {
                        p.pending && p.reference == Reference::Number(number)
                    } else {
                        !p.pending && p.reference == Reference::Empty
                    }
                })
        });
        if let Some(column) = existing {
            return Ok(column);
        }
        let column = self.frame_order.len();
        self.ensure_frame_count(column + 1)?;
        for track in tracks {
            let position = self.position_mut(column, track);
            position.reference = Reference::Number(number);
            position.pending = true;
            position.compatibility.local = None;
        }
        self.sequence_views.push(self.frame_order[column]);
        Ok(column)
    }

    /// コマ `column` が仮のコマなら、その番号。
    pub(super) fn sequence_view_number(&self, column: usize) -> Option<CellNumber> {
        let id = self.frame_order.get(column)?;
        if !self.sequence_views.contains(id) {
            return None;
        }
        self.sheet[id]
            .positions
            .values()
            .find_map(|p| match p.reference {
                Reference::Number(number) if p.pending => Some(number),
                _ => None,
            })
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
            if others_used {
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

    /// 連番の表示で、今の列（番号）から `step` だけ進めた列の番号。列は 1 から、どれかの
    /// レイヤーにある最大の番号まで（選択レイヤーに無い番号の列も含む）。`wrap` なら端で
    /// 反対側へ回る。`step` の大きさが列の数以上なら端へ。
    pub fn sequence_step_column(
        &self,
        layer_index: usize,
        current: usize,
        step: i64,
        wrap: bool,
    ) -> Option<CellNumber> {
        if step == 0 || layer_index >= self.track_order.len() {
            return None;
        }
        let len = self.sequence_frame_count() as i64;
        let index = self
            .sequence_display_column(layer_index, current)
            .map_or(if step > 0 { -1 } else { len }, |c| c as i64);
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
        CellNumber::new(target + 1).ok()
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
        // シートにある番号3も、シートのコマ（2）ではなく末尾の列のコマで見る。
        assert_eq!(doc.sequence_view_column(0, number(3)).unwrap(), 4);
        assert_eq!(doc.position_cell(4, 0).unwrap().image.rgba()[0], 3);
        // 置いていない番号2も、末尾の仮のコマで見る。
        let column = doc.sequence_view_column(0, number(2)).unwrap();
        assert_eq!(column, 5);
        assert_eq!(doc.position_cell(column, 0).unwrap().image.rgba()[0], 2);
        // 2回目は同じコマ。
        assert_eq!(doc.sequence_view_column(0, number(2)).unwrap(), 5);
        assert_eq!(doc.sequence_view_column(0, number(3)).unwrap(), 4);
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
    fn drawing_on_a_column_writes_the_bank_and_leaves_the_sheet_alone() {
        let cel = |v: u8| RgbaImage::from_rgba(2, 1, &[v, 0, 0, 255, 0, 0, 0, 0]).unwrap();
        let key = |tag: &str| CelKey {
            frame: 0,
            tag: tag.into(),
        };
        let layers = [
            AnimationLayer {
                name: "A".into(),
                keys: vec![key("1")],
                cels: vec![("1".into(), cel(1)), ("2".into(), cel(2))],
            },
            AnimationLayer {
                name: "B".into(),
                keys: vec![key("1")],
                cels: (1..=3u8).map(|v| (v.to_string(), cel(10 + v))).collect(),
            },
        ];
        let mut doc = Document::from_animation(2, 1, 0, 0, &layers, (2, 1))
            .unwrap()
            .document;
        let rect = crate::image::Rect {
            x: 1,
            y: 0,
            width: 1,
            height: 1,
        };
        let red = [200, 0, 0, 255];
        // 列1（シートにも置いてある番号）：A の 1 へ描ける。
        let c1 = doc.sequence_view_column(0, number(1)).unwrap();
        doc.number_for_drawing(c1, 0).unwrap();
        doc.write_drawing_patch_with_content(c1, 0, rect, &red, true)
            .unwrap();
        // 列3：A には 3 が無いので、描くと A の 3 を作る（シートには置かない）。
        let c3 = doc.sequence_view_column(0, number(3)).unwrap();
        doc.number_for_drawing(c3, 0).unwrap();
        doc.write_drawing_patch_with_content(c3, 0, rect, &red, true)
            .unwrap();
        // 同じ列は同じコマで、A の 3 も重なる。
        assert_eq!(doc.sequence_view_column(0, number(3)).unwrap(), c3);
        assert!(doc.clear_sequence_views().unwrap());
        assert_eq!(doc.frame_order().len(), 1);
        assert!(!doc.has_pending_positions());
        let a = &doc.tracks[&doc.track_order()[0]].cells;
        assert_eq!(&a[&number(1)].image.rgba()[4..], &red);
        assert_eq!(&a[&number(3)].image.rgba()[4..], &red);
        // シートの 1 も同じ絵。
        assert_eq!(&doc.position_cell(0, 0).unwrap().image.rgba()[4..], &red);
    }

    #[test]
    fn stepping_visits_every_number_in_order() {
        let doc = document();
        let step = |current, s, wrap| {
            doc.sequence_step_column(0, current, s, wrap)
                .map(|n| n.get())
        };
        assert_eq!(step(0, 1, false), Some(2));
        assert_eq!(step(2, -1, false), Some(2));
        assert_eq!(step(2, 1, false), Some(4));
        assert_eq!(step(0, -1, true), Some(4));
        assert_eq!(step(2, 1_000_000, false), Some(4));
        assert_eq!(step(2, -1_000_000, false), Some(1));
    }

    #[test]
    fn stepping_goes_past_the_selected_layer_into_the_columns_of_others() {
        let cel = |v: u8| RgbaImage::from_rgba(2, 1, &[v, 0, 0, 255, 0, 0, 0, 0]).unwrap();
        let key = |tag: &str| CelKey {
            frame: 0,
            tag: tag.into(),
        };
        let layers = [
            AnimationLayer {
                name: "A".into(),
                keys: vec![key("1")],
                cels: vec![("1".into(), cel(1)), ("2".into(), cel(2))],
            },
            AnimationLayer {
                name: "B".into(),
                keys: vec![key("1")],
                cels: (1..=4u8).map(|v| (v.to_string(), cel(10 + v))).collect(),
            },
        ];
        let mut doc = Document::from_animation(2, 1, 0, 0, &layers, (2, 1))
            .unwrap()
            .document;
        // A は 2 までだが、B の 4 まで列がある。A を選んだまま 2 の次は 3。
        let a2 = doc.sequence_view_column(0, number(2)).unwrap();
        assert_eq!(doc.sequence_step_column(0, a2, 1, false), Some(number(3)));
        let c3 = doc.sequence_view_column(0, number(3)).unwrap();
        // 列 3 のコマ：A は空、B は 3。選択レイヤー A のままでも表示の列は 3 番目。
        assert!(doc.position_cell(c3, 0).is_none());
        assert_eq!(doc.position_cell(c3, 1).unwrap().image.rgba()[0], 13);
        assert_eq!(doc.sequence_display_column(0, c3), Some(2));
        assert_eq!(doc.sequence_step_column(0, c3, 1, false), Some(number(4)));
        assert_eq!(doc.sequence_step_column(0, c3, 5, false), Some(number(4)));
        assert_eq!(doc.sequence_step_column(0, c3, 2, true), Some(number(1)));
        // 同じ列をもう一度選ぶと同じコマ。
        assert_eq!(doc.sequence_view_column(0, number(3)).unwrap(), c3);
        assert!(doc.clear_sequence_views().unwrap());
        assert_eq!(doc.frame_order().len(), 1);
    }
}
