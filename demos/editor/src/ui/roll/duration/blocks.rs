use super::*;

impl Editor {
    pub(super) fn build_duration_blocks(
        &self,
        notes: &[NoteView],
        check: &parhelion_app::PinCheckReport,
        geom: &TimelineGeom,
    ) -> (Vec<LaneBlock>, Vec<f32>) {
        let mut blocks: Vec<LaneBlock> = Vec::new();
        let mut note_beat_xs: Vec<f32> = Vec::new();

        for note in notes {
            let x0 = geom.tick_to_x(note.start_tick as f64);
            let x1 = geom.tick_to_x(note.end_tick as f64);
            if x1 < geom.left || x0 > geom.right {
                continue;
            }
            if x0 >= geom.left && x0 <= geom.right {
                note_beat_xs.push(x0);
            }
            let duration_pin = check
                .pins_for_note(&note.id)
                .into_iter()
                .find(|p| p.kind == PinKind::Duration);

            let tokens = self
                .cache
                .phoneme_cache
                .get(&note.id)
                .cloned()
                .unwrap_or_else(|| phonetics::note_tokens(note));
            let eff_dur = check
                .lowered_durations
                .iter()
                .find(|(id, _)| id == &note.id)
                .map(|(_, v)| v.as_slice());

            let mut spans_f: Vec<(f64, f64, i64, i64)> = Vec::new();
            let real_spans = if self.preview_node.is_none() {
                self.cache
                    .token_timing_map
                    .get(&note.id)
                    .filter(|ts| ts.len() == tokens.len())
            } else {
                None
            };
            if let Some(ts) = real_spans {
                for t in ts {
                    spans_f.push((t.t0_tick, t.t1_tick, t.min_dur_tick, t.max_dur_tick));
                }
            } else {
                let weights = self.cache.token_dur_map.get(&note.id).map(Vec::as_slice);
                let rr = phonetics::segment_tick_ranges_with_weights(
                    note.start_tick,
                    note.end_tick,
                    &tokens,
                    eff_dur,
                    weights,
                );
                for (s, e) in rr {
                    let span = (e - s) as i64;
                    spans_f.push((
                        s as f64,
                        e as f64,
                        (span / 3).max(1),
                        (span * 4).max(span + 1),
                    ));
                }
            }

            for (idx, (token, (sf, ef, mind, maxd))) in
                tokens.iter().zip(spans_f.iter()).enumerate()
            {
                let (s, e) = (*sf, *ef);
                if e <= s {
                    continue;
                }
                let pin_seg = duration_pin
                    .as_ref()
                    .and_then(|p| p.durations.iter().find(|d| d.index as usize == idx));
                let pinned_eff =
                    eff_dur.is_some_and(|vals| vals.iter().any(|(i, _)| *i as usize == idx));
                let pin_pending = !pinned_eff && pin_seg.is_some();
                let is_inapplicable = pin_pending
                    && duration_pin
                        .as_ref()
                        .is_some_and(|p| p.status == PinStatus::Inapplicable);
                let drag_left_edge = token.role == SegmentRole::Onset;
                blocks.push(LaneBlock {
                    note_id: note.id.clone(),
                    index: idx,
                    role: token.role,
                    ipa_text: token.ipa_label(),
                    py_text: token.pinyin_label(),
                    s_tick: s,
                    e_tick: e,
                    note_start_tick: note.start_tick as i64,
                    min_dur_tick: *mind,
                    max_dur_tick: (*maxd).max(*mind),
                    in_pre_row: drag_left_edge,
                    pinned_eff,
                    pin_pending,
                    is_inapplicable,
                    pin_dur_tick: pin_seg.map(|d| d.duration_tick),
                });
            }
        }

        blocks.sort_by(|a, b| a.s_tick.total_cmp(&b.s_tick).then(a.index.cmp(&b.index)));
        (blocks, note_beat_xs)
    }
}
