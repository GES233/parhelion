use super::*;

impl Editor {
    pub(super) fn handle_duration_drag(
        &mut self,
        ui: &mut egui::Ui,
        body: Rect,
        geom: &TimelineGeom,
        _notes: &[NoteView],
        boundaries: &[BoundaryHit],
        ctx: &egui::Context,
    ) {
        let timeline_body = Rect::from_min_max(
            Pos2::new(geom.left, body.top() + 22.0),
            Pos2::new(geom.right, body.bottom() - 4.0),
        );
        let response = ui.interact(
            timeline_body,
            ui.id().with("duration_lane"),
            Sense::click_and_drag(),
        );
        let (pre_r, main_r) = {
            let (_, p, m) = Self::duration_row_layout(body);
            (p, m)
        };

        if response.hovered()
            && let Some(pos) = ui.input(|i| i.pointer.hover_pos())
            && let Some(hit) = boundaries
                .iter()
                .find(|h| (h.x - pos.x).abs() < 7.0 && (h.y - pos.y).abs() < 14.0)
        {
            ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            if self.drags.duration_boundary_drag.is_none() && !self.is_sequence_capture() {
                let tip = if hit.drag_left_edge {
                    "拖左缘改提前量 · 主韵起点不动"
                } else {
                    "拖右缘改音素时长 · 拍点不动"
                };
                let tl = ui.ctx().layer_painter(egui::LayerId::new(
                    egui::Order::Foreground,
                    egui::Id::new("duration_handle_tip"),
                ));
                let tw = tl
                    .layout_no_wrap(tip.to_owned(), sans_font(10.5), TEXT_PRIMARY)
                    .size()
                    .x;
                let tx = (pos.x - tw * 0.5 - 10.0).clamp(
                    geom.left + 4.0,
                    (geom.right - tw - 24.0).max(geom.left + 4.0),
                );
                let ty = (pos.y - 34.0).clamp(
                    body.top() + 2.0,
                    (body.bottom() - 26.0).max(body.top() + 2.0),
                );
                let tr = Rect::from_min_size(Pos2::new(tx, ty), Vec2::new(tw + 20.0, 24.0));
                tl.rect_filled(
                    tr,
                    cr(4.0),
                    Color32::from_rgba_unmultiplied(18, 24, 36, 246),
                );
                tl.rect_stroke(
                    tr,
                    cr(4.0),
                    Stroke::new(1.0, HUMAN_GOLD_DIM),
                    StrokeKind::Inside,
                );
                tl.text(
                    Pos2::new(tr.left() + 10.0, tr.center().y),
                    Align2::LEFT_CENTER,
                    tip,
                    sans_font(10.5),
                    TEXT_PRIMARY,
                );
            }
        }

        if response.drag_started()
            && self.preview_node.is_none()
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
            && let Some(hit) = boundaries
                .iter()
                .find(|h| (h.x - origin.x).abs() < 9.0 && (h.y - origin.y).abs() < 15.0)
        {
            self.drags.duration_boundary_drag = Some(DurationBoundaryDrag {
                track_id: self.editing.track.clone(),
                note_id: hit.note_id.clone(),
                index: hit.index,
                fixed_abs_tick: hit.fixed_abs_tick,
                drag_left_edge: hit.drag_left_edge,
                duration_tick: hit.duration_tick,
                min_dur_tick: hit.min_dur_tick,
                max_dur_tick: hit.max_dur_tick,
                expected: self.displayed_pin,
            });
        }

        if let Some(mut drag) = self.drags.duration_boundary_drag.take() {
            if ui.input(|i| i.pointer.primary_down()) {
                if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                    let cur_tick = geom.x_to_tick(pos.x);
                    let raw_d = if drag.drag_left_edge {
                        drag.fixed_abs_tick - cur_tick
                    } else {
                        cur_tick - drag.fixed_abs_tick
                    };
                    let snapped = ((raw_d / 4.0).round() as i64) * 4;
                    let (lo, hi) = crate::pipeline::token_duration_limits_ticks(
                        drag.min_dur_tick,
                        drag.max_dur_tick,
                    );
                    drag.duration_tick = snapped.clamp(lo, hi);
                }
                let other_edge_tick = if drag.drag_left_edge {
                    drag.fixed_abs_tick - drag.duration_tick as f64
                } else {
                    drag.fixed_abs_tick + drag.duration_tick as f64
                };
                let xa = geom.tick_to_x(drag.fixed_abs_tick.min(other_edge_tick));
                let xb = geom.tick_to_x(drag.fixed_abs_tick.max(other_edge_tick));
                let (bt, bb) = if drag.drag_left_edge {
                    (pre_r.top(), pre_r.bottom())
                } else {
                    (main_r.top(), main_r.bottom())
                };
                let painter = ui.painter().with_clip_rect(body);
                painter.rect_filled(
                    Rect::from_min_max(Pos2::new(xa, bt), Pos2::new(xb.max(xa + 2.0), bb)),
                    0.0,
                    HUMAN_GOLD.gamma_multiply(0.2),
                );
                let edge_x = geom.tick_to_x(other_edge_tick);
                painter.line_segment(
                    [Pos2::new(edge_x, bt - 2.0), Pos2::new(edge_x, bb + 2.0)],
                    Stroke::new(2.2, HUMAN_GOLD),
                );
                let ms = drag.duration_tick as f64 * 60_000.0 / (self.project_bpm() * 480.0);
                let label = if drag.drag_left_edge {
                    format!("前发声 {ms:.0} ms")
                } else {
                    format!("{ms:.0} ms")
                };
                let tw = painter
                    .layout_no_wrap(label.clone(), sans_font(11.0), HUMAN_GOLD)
                    .size()
                    .x
                    + 20.0;
                let tag = Rect::from_center_size(
                    Pos2::new(
                        edge_x.clamp(
                            geom.left + tw * 0.5,
                            (geom.right - tw * 0.5).max(geom.left + tw * 0.5),
                        ),
                        body.top() + 12.0,
                    ),
                    Vec2::new(tw.max(86.0), 21.0),
                );
                painter.rect_filled(tag, cr(4.0), WELL_BG);
                painter.rect_stroke(
                    tag,
                    cr(4.0),
                    Stroke::new(1.0, HUMAN_GOLD),
                    StrokeKind::Inside,
                );
                text_center(&painter, tag, &label, sans_font(11.0), HUMAN_GOLD);
                self.drags.duration_boundary_drag = Some(drag);
            } else {
                let is_left = drag.drag_left_edge;
                let res = self.controller.session.upsert_pin(
                    drag.expected,
                    &drag.track_id,
                    &drag.note_id,
                    PinDraft::Duration {
                        index: drag.index,
                        duration_tick: drag.duration_tick,
                    },
                    &self.pin_host(),
                );
                let ms = drag.duration_tick as f64 * 60_000.0 / (self.project_bpm() * 480.0);
                let msg = if is_left {
                    let tok_lbl = self
                        .cache
                        .phoneme_cache
                        .get(&drag.note_id)
                        .and_then(|ts| ts.get(drag.index as usize))
                        .map(|t| t.ipa_label())
                        .unwrap_or_else(|| "声母".to_owned());
                    format!("前发声 {tok_lbl} 已设为 {ms:.0} ms（主韵起点不动）")
                } else {
                    format!("音素时长已设为 {ms:.0} ms（已写入试听取值）")
                };
                self.report_edit(res, msg, ctx);
                self.editing.draft = self.make_draft(&self.editing.track.clone(), &drag.note_id);
                if let Some(d) = self.editing.draft.as_mut() {
                    d.duration_index = drag.index;
                    d.duration_value = drag.duration_tick;
                    d.initial_duration_value = drag.duration_tick;
                }
            }
        }
    }
}
