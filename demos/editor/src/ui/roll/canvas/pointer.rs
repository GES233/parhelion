use super::*;
impl Editor {
    pub(super) fn handle_canvas_pointer(
        &mut self,
        frame: CanvasFrame<'_>,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        hover_pos: Option<Pos2>,
        hit_list: &HitRegions,
        pre_tips: &HitRegions,
    ) {
        let CanvasFrame {
            rect,
            geom,
            top_pitch,
            row_h,
            roll_top,
            timeline_rect,
            track_notes,
            check,
            curves,
            ..
        } = frame;
        let response = ui.interact(
            timeline_rect,
            ui.id().with("piano_roll_canvas"),
            Sense::click_and_drag(),
        );

        if !self.is_sequence_capture()
            && response.hovered()
            && self.drags.note_drag.is_none()
            && self.drags.curve_stroke.is_none()
            && let Some(pos) = hover_pos
            && let Some((_, msg)) = pre_tips.iter().find(|(rr, _)| rr.contains(pos))
        {
            let tl = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("preutterance_hover_tip"),
            ));
            let tw = tl
                .layout_no_wrap(msg.clone(), sans_font(11.0), TEXT_PRIMARY)
                .size()
                .x;
            let tx = (pos.x + 14.0)
                .min(geom.right - tw - 22.0)
                .max(geom.left + 4.0);
            let tr = Rect::from_min_size(
                Pos2::new(tx, (pos.y + 22.0).min(rect.bottom() - 30.0)),
                Vec2::new(tw + 20.0, 26.0),
            );
            tl.rect_filled(
                tr,
                cr(4.0),
                Color32::from_rgba_unmultiplied(18, 24, 36, 244),
            );
            tl.rect_stroke(
                tr,
                cr(4.0),
                Stroke::new(1.0, SKY.gamma_multiply(0.8)),
                StrokeKind::Inside,
            );
            tl.text(
                Pos2::new(tr.left() + 10.0, tr.center().y),
                Align2::LEFT_CENTER,
                msg,
                sans_font(11.0),
                TEXT_PRIMARY,
            );
        }
        let find_hit = |pos: Pos2| -> RollHit {
            for (r, id) in hit_list.iter().rev() {
                if r.contains(pos) {
                    if pos.x < r.left() + 6.0 {
                        return RollHit::LeftEdge(id.clone());
                    }
                    if pos.x > r.right() - 6.0 {
                        return RollHit::RightEdge(id.clone());
                    }
                    return RollHit::Note(id.clone());
                }
            }
            RollHit::Background
        };

        if let Some(pos) = hover_pos.filter(|p| timeline_rect.contains(*p)) {
            let cursor = match (self.panels.tool, find_hit(pos)) {
                (ToolMode::Split, h) if h.note_id().is_some() => egui::CursorIcon::Crosshair,
                (ToolMode::DrawPitch, _) => egui::CursorIcon::Crosshair,
                (_, RollHit::LeftEdge(_) | RollHit::RightEdge(_)) => {
                    egui::CursorIcon::ResizeHorizontal
                }
                _ => egui::CursorIcon::Default,
            };
            ctx.set_cursor_icon(cursor);
        }

        if response.drag_started()
            && self.preview_node.is_none()
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            match self.panels.tool {
                ToolMode::DrawPitch => {
                    if let Some(note) = hit_note_at(hit_list, track_notes, origin) {
                        let span = (note.end_tick - note.start_tick) as i64;
                        let off = (geom.x_to_tick(origin.x) as i64 - note.start_tick as i64)
                            .clamp(0, span - 1);
                        let base_m = curves
                            .base_at(geom.x_to_tick(origin.x))
                            .unwrap_or(crate::pitch_support::semitone_f32(&note.content.pitch));
                        let cur_m = top_pitch - (origin.y - roll_top - row_h * 0.5) / row_h;
                        // 量化到 0.05 半音（50 milli）步进：先按步长取整再乘回步长（之前漏乘 50 导致偏移缩小 50 倍）。
                        let val_milli = (((cur_m - base_m) * 1000.0 / 50.0).round() * 50.0)
                            .clamp(-7000.0, 7000.0) as i64;
                        self.drags.curve_stroke = Some(CurveStroke {
                            track_id: self.editing.track.clone(),
                            note_id: note.id.clone(),
                            points: vec![LocalPoint::from_offset_milli(off, val_milli)],
                            expected: self.displayed_pin,
                            from_lane: false,
                        });
                    }
                }
                ToolMode::Split => {}
                ToolMode::Select => match find_hit(origin) {
                    RollHit::LeftEdge(id) | RollHit::RightEdge(id) => {
                        if let Some(n) = track_notes.iter().find(|n| n.id == id) {
                            let kind = if matches!(find_hit(origin), RollHit::LeftEdge(_)) {
                                NoteDragKind::ResizeLeft
                            } else {
                                NoteDragKind::ResizeRight
                            };
                            self.drags.note_drag = Some(NoteDragState {
                                track_id: self.editing.track.clone(),
                                note_id: id.clone(),
                                kind,
                                origin_mouse: origin,
                                origin_start: n.start_tick,
                                origin_end: n.end_tick,
                                origin_pitch: n.content.pitch.clone(),
                                expected: self.displayed_pin,
                                preview_start: n.start_tick,
                                preview_end: n.end_tick,
                                preview_pitch: n.content.pitch.clone(),
                            });
                            if !self.editing.selected.contains(&id) {
                                self.select_single(&id);
                            }
                        }
                    }
                    RollHit::Note(id) => {
                        if !self.editing.selected.contains(&id) {
                            if ui.input(|i| i.modifiers.shift) {
                                self.toggle_select(&id);
                            } else {
                                self.select_single(&id);
                            }
                        }
                        if let Some(n) = track_notes.iter().find(|n| n.id == id) {
                            self.drags.note_drag = Some(NoteDragState {
                                track_id: self.editing.track.clone(),
                                note_id: id,
                                kind: NoteDragKind::Move,
                                origin_mouse: origin,
                                origin_start: n.start_tick,
                                origin_end: n.end_tick,
                                origin_pitch: n.content.pitch.clone(),
                                expected: self.displayed_pin,
                                preview_start: n.start_tick,
                                preview_end: n.end_tick,
                                preview_pitch: n.content.pitch.clone(),
                            });
                        }
                    }
                    RollHit::Background => {
                        self.view.top_pitch_frac = 0.0;
                        self.drags.pan_drag =
                            Some((origin, self.view.view_start_tick, self.view.top_pitch));
                    }
                },
            }
        }

        if let Some(origin) = response.interact_pointer_pos()
            && response.clicked()
            && self.preview_node.is_none()
        {
            // egui 的 Click.count 不看点击位置：单击 A 音符后 0.3s 内再单击 B 音符或 Shift 加选，
            // 第二下也会带上 count=2，若直接信 double_clicked() 会误开改词框并吞掉多选。
            // 这里按「同一目标身份 + 6px 内 + 0.32s 内」自行配对双击；配对成功后清空记录防三击连发。
            let now_t = ui.input(|i| i.time);
            let hit_id = find_hit(origin).note_id().map(str::to_owned);
            let is_double = self
                .drags
                .last_roll_click
                .as_ref()
                .is_some_and(|(lp, lt, lid)| {
                    now_t - *lt < 0.32 && lp.distance(origin) < 6.0 && *lid == hit_id
                });
            if is_double {
                self.drags.last_roll_click = None;
                if self.panels.tool != ToolMode::Split {
                    if let Some(id) = &hit_id {
                        if let Some(note) = track_notes.iter().find(|n| &n.id == id) {
                            self.select_single(id);
                            self.editing.inline_lyric = Some(InlineLyric {
                                track_id: self.editing.track.clone(),
                                note_id: id.to_owned(),
                                text: note.content.lyric.clone().unwrap_or_default(),
                                opened_pin: self.displayed_pin,
                                focus_set: false,
                            });
                        }
                    } else {
                        self.insert_note_at_canvas(origin, geom, roll_top, row_h, track_notes, ctx);
                    }
                }
            } else {
                self.drags.last_roll_click = Some((origin, now_t, hit_id));
                match self.panels.tool {
                    ToolMode::Split => {
                        if let Some(note) = hit_note_at(hit_list, track_notes, origin) {
                            let raw_t = geom.x_to_tick(origin.x);
                            let mut at =
                                (raw_t / self.view.snap as f64).round() * self.view.snap as f64;
                            if at <= note.start_tick as f64 || at >= note.end_tick as f64 {
                                at = raw_t;
                            }
                            self.execute_split_at(&note, at as u64, ctx);
                        }
                    }
                    ToolMode::DrawPitch => {}
                    ToolMode::Select => match find_hit(origin) {
                        RollHit::Note(id) | RollHit::LeftEdge(id) | RollHit::RightEdge(id) => {
                            if ui.input(|i| i.modifiers.shift) {
                                self.toggle_select(&id);
                            } else {
                                self.select_single(&id);
                            }
                        }
                        RollHit::Background => {
                            self.editing.selected.clear();
                            self.editing.draft = None;
                        }
                    },
                }
            }
        }

        if let Some(mut drag) = self.drags.note_drag.take() {
            if ui.input(|i| i.pointer.primary_down()) {
                if let Some(cur) = ui.input(|i| i.pointer.interact_pos()) {
                    let dx_tick = ((cur.x - drag.origin_mouse.x) / geom.px_per_tick) as f64;
                    let dy_pitch = ((drag.origin_mouse.y - cur.y) / row_h).round() as i64;
                    let snapped_ticks =
                        (dx_tick / self.view.snap as f64).round() as i64 * self.view.snap as i64;
                    let span = drag.origin_end - drag.origin_start;
                    match drag.kind {
                        NoteDragKind::Move => {
                            let s = (drag.origin_start as i64 + snapped_ticks).max(0) as u64;
                            drag.preview_start = s;
                            drag.preview_end = s + span;
                            drag.preview_pitch = crate::pitch_support::clamp_semitones(
                                &crate::pitch_support::transpose_semitones(
                                    &drag.origin_pitch,
                                    dy_pitch,
                                ),
                                LOW_PITCH,
                                96,
                            );
                        }
                        NoteDragKind::ResizeRight => {
                            drag.preview_end = (drag.origin_end as i64 + snapped_ticks)
                                .max(drag.origin_start as i64 + 24)
                                as u64;
                        }
                        NoteDragKind::ResizeLeft => {
                            drag.preview_start = (drag.origin_start as i64 + snapped_ticks)
                                .clamp(0, drag.origin_end as i64 - 24)
                                as u64;
                        }
                    }
                }
                self.drags.note_drag = Some(drag);
            } else {
                let mut edits = Vec::new();
                let dtick = drag.preview_start as i64 - drag.origin_start as i64;
                let dpitch = crate::pitch_support::midi_key(&drag.preview_pitch)
                    - crate::pitch_support::midi_key(&drag.origin_pitch);
                if drag.kind == NoteDragKind::Move
                    && self.editing.selected.len() > 1
                    && self.editing.selected.contains(&drag.note_id)
                {
                    let snap_now = self.controller.session.snapshot();
                    let track_id = self.editing.track.clone();
                    for id in &self.editing.selected {
                        if let Some(n) = snap_now.note(&track_id, id) {
                            let new_s = (n.start_tick as i64 + dtick).max(0) as u64;
                            edits.push(NoteRetime::new(
                                &track_id,
                                id,
                                new_s,
                                new_s + (n.end_tick - n.start_tick),
                                crate::pitch_support::clamp_semitones(
                                    &crate::pitch_support::transpose_semitones(
                                        &n.content.pitch,
                                        dpitch,
                                    ),
                                    LOW_PITCH,
                                    HIGH_PITCH,
                                ),
                            ));
                        }
                    }
                } else {
                    edits.push(NoteRetime::new(
                        &drag.track_id,
                        &drag.note_id,
                        drag.preview_start,
                        drag.preview_end,
                        drag.preview_pitch,
                    ));
                }
                let snap_now = self.controller.session.snapshot();
                let changed = edits.iter().any(|e| {
                    snap_now.note(&e.track_id, &e.note_id).is_none_or(|n| {
                        n.start_tick != e.start_tick
                            || n.end_tick != e.end_tick
                            || n.content.pitch != e.pitch
                    })
                });
                if changed {
                    let result = self.controller.session.retime_notes(drag.expected, edits);
                    self.report_edit(result, "已调整音符（一次拖动 = 一步原子撤销）", ctx);
                    if let Some(first) = self.editing.selected.first().cloned() {
                        self.editing.draft = self.make_draft(&self.editing.track.clone(), &first);
                    }
                }
            }
        }

        if let Some(mut stroke) = self.drags.curve_stroke.take() {
            if !stroke.from_lane {
                if ui.input(|i| i.pointer.primary_down()) {
                    if let Some(pos) = ui.input(|i| i.pointer.interact_pos())
                        && let Some(note) = track_notes.iter().find(|n| n.id == stroke.note_id)
                    {
                        let span = (note.end_tick - note.start_tick) as i64;
                        let off = (geom.x_to_tick(pos.x) as i64 - note.start_tick as i64)
                            .clamp(0, span - 1);
                        let base_m = curves
                            .base_at(geom.x_to_tick(pos.x))
                            .unwrap_or(crate::pitch_support::semitone_f32(&note.content.pitch));
                        let cur_m = top_pitch - (pos.y - roll_top - row_h * 0.5) / row_h;
                        let val_milli = (((cur_m - base_m) * 1000.0 / 50.0).round() * 50.0)
                            .clamp(-7000.0, 7000.0) as i64;
                        if stroke
                            .points
                            .last()
                            .is_none_or(|last| (last.offset_tick - off).abs() >= 6)
                        {
                            stroke
                                .points
                                .push(LocalPoint::from_offset_milli(off, val_milli));
                        } else if let Some(last) = stroke.points.last_mut() {
                            *last = LocalPoint::from_offset_milli(last.offset_tick, val_milli);
                        }
                    }
                    self.drags.curve_stroke = Some(stroke);
                } else if let Some(note) = track_notes.iter().find(|n| n.id == stroke.note_id) {
                    let span = (note.end_tick - note.start_tick) as i64;
                    let merged = merge_stroke_into_points(
                        &self.existing_pitch_points_for(&note.id, check),
                        &stroke.points,
                        span,
                    );
                    let result = self.controller.session.upsert_pin(
                        stroke.expected,
                        &stroke.track_id,
                        &note.id,
                        PinDraft::PitchOffset(merged),
                        &self.pin_host(),
                    );
                    self.report_edit(result, "已画入手调音高曲线（1 步记录）", ctx);
                    self.panels.inspector_tab = InspectorTab::Props;
                }
            } else {
                self.drags.curve_stroke = Some(stroke);
            }
        }

        if let Some((origin, start_tick, start_pitch)) = self.drags.pan_drag {
            if ui.input(|i| i.pointer.primary_down()) {
                if let Some(cur) = ui.input(|i| i.pointer.interact_pos()) {
                    self.view.view_start_tick =
                        (start_tick - ((cur.x - origin.x) / geom.px_per_tick) as f64).max(-120.0);
                    self.view.top_pitch = (start_pitch
                        + ((cur.y - origin.y) / row_h).round() as i64)
                        .clamp(LOW_PITCH + 10, 92);
                    self.view.top_pitch_frac = 0.0;
                }
            } else {
                self.drags.pan_drag = None;
            }
        }
    }
}
