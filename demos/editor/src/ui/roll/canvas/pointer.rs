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
            let cursor = if self.drags.pan_drag.is_some() || ui.input(|i| i.pointer.middle_down()) {
                egui::CursorIcon::Grabbing
            } else if self.panels.tool == ToolMode::Select && ui.input(|i| i.modifiers.alt) {
                egui::CursorIcon::Grab
            } else {
                match (self.panels.tool, find_hit(pos)) {
                    (ToolMode::Split, h) if h.note_id().is_some() => egui::CursorIcon::Crosshair,
                    (ToolMode::DrawPitch, _) => egui::CursorIcon::Crosshair,
                    (_, RollHit::LeftEdge(_) | RollHit::RightEdge(_)) => {
                        egui::CursorIcon::ResizeHorizontal
                    }
                    (ToolMode::Select, RollHit::Note(_)) => egui::CursorIcon::Grab,
                    _ => egui::CursorIcon::Default,
                }
            };
            ctx.set_cursor_icon(cursor);
        }

        // 中键拖动在音符上方也可平移画布，不与选择/移动冲突。
        if self.preview_node.is_none()
            && self.drags.note_drag.is_none()
            && self.drags.marquee.is_none()
            && ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Middle))
            && let Some(p) = ui
                .input(|i| {
                    i.pointer
                        .press_origin()
                        .or_else(|| i.pointer.interact_pos())
                })
                .filter(|p| timeline_rect.contains(*p))
        {
            self.drags.pan_drag = Some((p, self.view.view_start_tick, self.view.top_pitch));
        }

        if response.drag_started()
            && self.preview_node.is_none()
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            let shift = ui.input(|i| i.modifiers.shift);
            let ctrl = ui.input(|i| i.modifiers.ctrl);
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
                        // 量化到 0.05 半音（50 milli）步进：先按步长取整再乘回步长。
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
                            let origin_snap = DragNoteOrigin {
                                id: n.id.clone(),
                                start: n.start_tick,
                                end: n.end_tick,
                                pitch: n.content.pitch.clone(),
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
                                origins: vec![origin_snap.clone()],
                                preview_notes: vec![origin_snap],
                            });
                            if !self.editing.selected.contains(&id) {
                                self.select_single(&id);
                            }
                        }
                    }
                    RollHit::Note(id) => {
                        if !self.editing.selected.contains(&id) {
                            if shift || ctrl {
                                self.toggle_select(&id);
                            } else {
                                self.select_single(&id);
                            }
                        }
                        if let Some(n) = track_notes.iter().find(|n| n.id == id) {
                            let mut selected: Vec<&NoteView> = track_notes
                                .iter()
                                .filter(|cand| self.editing.selected.contains(&cand.id))
                                .collect();
                            selected.sort_by_key(|cand| (cand.start_tick, cand.id.clone()));
                            let origins: Vec<DragNoteOrigin> = selected
                                .into_iter()
                                .map(|cand| DragNoteOrigin {
                                    id: cand.id.clone(),
                                    start: cand.start_tick,
                                    end: cand.end_tick,
                                    pitch: cand.content.pitch.clone(),
                                })
                                .collect();
                            let preview_notes = origins.clone();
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
                                origins,
                                preview_notes,
                            });
                        }
                    }
                    RollHit::Background => {
                        self.view.top_pitch_frac = 0.0;
                        if ui.input(|i| i.modifiers.alt) {
                            self.drags.pan_drag =
                                Some((origin, self.view.view_start_tick, self.view.top_pitch));
                        } else {
                            let additive = shift || ctrl;
                            self.drags.marquee = Some(crate::MarqueeState {
                                origin,
                                current: origin,
                                base_selected: self.editing.selected.clone(),
                                additive,
                            });
                            if !additive {
                                self.editing.selected.clear();
                                self.editing.draft = None;
                            }
                        }
                    }
                },
            }
        }

        if let Some(mut marquee) = self.drags.marquee.take()
            && self.preview_node.is_none()
            && ui.input(|i| i.pointer.primary_down())
        {
            if let Some(cur) = ui.input(|i| i.pointer.interact_pos()) {
                marquee.current = Pos2::new(
                    cur.x.clamp(timeline_rect.left(), timeline_rect.right()),
                    cur.y.clamp(timeline_rect.top(), timeline_rect.bottom()),
                );
            }
            let sel_rect = Rect::from_two_pos(marquee.origin, marquee.current);
            let mut ids: Vec<String> = track_notes
                .iter()
                .filter(|n| note_rect(n, geom, roll_top, top_pitch, row_h).intersects(sel_rect))
                .map(|n| n.id.clone())
                .collect();
            if marquee.additive {
                for b in &marquee.base_selected {
                    if !ids.contains(b) {
                        ids.push(b.clone());
                    }
                }
            }
            ids.sort_by_key(|id| {
                track_notes
                    .iter()
                    .find(|n| &n.id == id)
                    .map_or((u64::MAX, id.clone()), |n| (n.start_tick, n.id.clone()))
            });
            self.drags.marquee = Some(marquee);
            if self.editing.selected != ids {
                self.editing.selected = ids;
                self.editing.draft = self
                    .editing
                    .selected
                    .first()
                    .and_then(|id| self.make_draft(&self.editing.track.clone(), id));
                self.editing.draft_error = None;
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
                    ToolMode::Select => {
                        let additive = ui.input(|i| i.modifiers.shift || i.modifiers.ctrl);
                        match find_hit(origin) {
                            RollHit::Note(id) | RollHit::LeftEdge(id) | RollHit::RightEdge(id) => {
                                if additive {
                                    self.toggle_select(&id);
                                } else {
                                    self.select_single(&id);
                                }
                            }
                            RollHit::Background => {
                                if !additive {
                                    self.editing.selected.clear();
                                    self.editing.draft = None;
                                }
                            }
                        }
                    }
                }
            }
        }

        if let Some(mut drag) = self.drags.note_drag.take() {
            if ui.input(|i| i.pointer.primary_down()) {
                if let Some(cur) = ui.input(|i| i.pointer.interact_pos()) {
                    let previews = compute_note_drag_preview(
                        drag.kind,
                        &drag.origins,
                        track_notes,
                        cur.x - drag.origin_mouse.x,
                        drag.origin_mouse.y - cur.y,
                        geom.px_per_tick,
                        row_h,
                        self.view.snap,
                    );
                    if let Some(anchor) = previews.iter().find(|p| p.id == drag.note_id) {
                        drag.preview_start = anchor.start;
                        drag.preview_end = anchor.end;
                        drag.preview_pitch = anchor.pitch.clone();
                    }
                    drag.preview_notes = previews;
                }
                self.drags.note_drag = Some(drag);
            } else {
                let edits: Vec<NoteRetime> = drag
                    .preview_notes
                    .iter()
                    .map(|p| {
                        NoteRetime::new(&drag.track_id, &p.id, p.start, p.end, p.pitch.clone())
                    })
                    .collect();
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
            if ui.input(|i| i.pointer.primary_down() || i.pointer.middle_down()) {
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
