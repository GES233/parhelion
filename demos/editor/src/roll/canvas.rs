use super::*;

mod layers;
mod pointer;

#[derive(Clone, Copy)]
struct CanvasFrame<'a> {
    rect: Rect,
    geom: &'a TimelineGeom,
    tp: &'a egui::Painter,
    top_pitch: f32,
    row_h: f32,
    roll_top: f32,
    timeline_rect: Rect,
    track_notes: &'a [NoteView],
    check: &'a parhelion_app::PinCheckReport,
    curves: &'a curve::DisplayCurves,
    ph_tick: Option<f64>,
}

type HitRegions = Vec<(Rect, String)>;

impl Editor {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_piano_roll(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        geom: &TimelineGeom,
        ctx: &egui::Context,
        snap: &SessionSnapshot,
        track_notes: &[NoteView],
        check: &parhelion_app::PinCheckReport,
        curves: &curve::DisplayCurves,
    ) {
        let painter = ui.painter().clone();
        let row_h = (rect.height() / 18.0).clamp(15.0, 32.0);
        let top_pitch = self.top_pitch_f();
        let roll_top = rect.top();
        let timeline_rect = Rect::from_min_max(
            Pos2::new(geom.left, rect.top()),
            Pos2::new(geom.right, rect.bottom()),
        );
        let tp = painter.with_clip_rect(timeline_rect);
        let frame = CanvasFrame {
            rect,
            geom,
            tp: &tp,
            top_pitch,
            row_h,
            roll_top,
            timeline_rect,
            track_notes,
            check,
            curves,
            ph_tick: self.playhead_tick(),
        };
        let hover_pos = ui.input(|input| input.pointer.hover_pos());
        frame.background(&painter, &self.view, snap, &self.editing.track);
        let mut sorted_notes = track_notes.to_vec();
        sorted_notes.sort_by_key(|n| (n.start_tick, n.id.clone()));
        let hit_list = self.paint_notes(frame, &sorted_notes);
        self.paint_curves(frame);
        frame.drag_preview(&self.drags);
        let pre_tips = self.paint_lyrics(frame, &sorted_notes);
        self.paint_explanation(frame, ui);
        self.paint_guides(frame, hover_pos, &hit_list);
        self.handle_canvas_pointer(frame, ui, ctx, hover_pos, &hit_list, &pre_tips);
    }
}

impl CanvasFrame<'_> {
    fn background(
        self,
        painter: &egui::Painter,
        view: &crate::Viewport,
        snap: &SessionSnapshot,
        track: &str,
    ) {
        let CanvasFrame {
            rect,
            geom,
            tp,
            top_pitch,
            row_h,
            roll_top,
            track_notes,
            ph_tick,
            ..
        } = self;
        let mut pitch = top_pitch.ceil() as i64;
        loop {
            let y_row = roll_top + (top_pitch - pitch as f32) * row_h;
            if y_row >= rect.bottom() {
                break;
            }
            let row_rect = Rect::from_min_max(
                Pos2::new(geom.left, y_row),
                Pos2::new(geom.right, (y_row + row_h).min(rect.bottom())),
            );
            let scale_row = view.scale_highlight && in_scale(pitch);
            let color = match (pitch.rem_euclid(2) == 0, scale_row) {
                (true, true) => ROW_SCALE_DARK,
                (false, true) => ROW_SCALE_LIGHT,
                (true, false) => ROW_DARK,
                (false, false) => ROW_LIGHT,
            };
            let color = if view.scale_highlight && !scale_row {
                color.gamma_multiply(0.88)
            } else {
                color
            };
            tp.rect_filled(row_rect, 0.0, color);
            pitch -= 1;
        }

        let tick_start = geom.x_to_tick(geom.left).floor() as i64;
        let tick_end = geom.x_to_tick(geom.right).ceil() as i64;
        if view.snap >= 60 && geom.px_per_tick * view.snap as f32 >= 11.0 {
            let start_sub = (tick_start.max(0) / view.snap as i64) * view.snap as i64;
            for tick in (start_sub..=tick_end.max(0)).step_by(view.snap as usize) {
                if tick % 480 != 0 {
                    let x = geom.tick_to_x(tick as f64).round();
                    tp.line_segment(
                        [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                        Stroke::new(1.0, GRID_SUB),
                    );
                }
            }
        }
        let first_beat = (tick_start.max(0) / 480) * 480;
        for beat_tick in (first_beat..=tick_end.max(0)).step_by(480usize) {
            let x = geom.tick_to_x(beat_tick as f64).round();
            let bar = beat_tick % 1920 == 0;
            tp.line_segment(
                [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                Stroke::new(1.0, if bar { GRID_BAR } else { GRID_BEAT }),
            );
        }

        let active_pitch = ph_tick.and_then(|t| {
            track_notes
                .iter()
                .find(|n| t >= n.start_tick as f64 && t < n.end_tick as f64)
                .map(|n| n.content.pitch)
        });

        // 键盘侧栏（固定 sticky，不随横向滚动移动）
        let gutter = Rect::from_min_max(rect.left_top(), Pos2::new(geom.left, rect.bottom()));
        painter.rect_filled(gutter, 0.0, PANEL_BG);
        let gp = painter.with_clip_rect(gutter);
        let mut pitch = top_pitch.ceil() as i64;
        loop {
            let y = roll_top + (top_pitch - pitch as f32) * row_h;
            if y >= rect.bottom() {
                break;
            }
            // 调内高亮只染卷帘行背景，不染琴键本体：白键恒亮、黑键恒深并带右缘高光。
            if !is_black_key(pitch) {
                let key_rect = Rect::from_min_max(
                    Pos2::new(rect.left() + 1.0, y),
                    Pos2::new(geom.left - 1.0, y + row_h - 0.5),
                );
                gp.rect_filled(key_rect, cr(1.5), Color32::from_rgb(213, 218, 227));
                gp.line_segment(
                    [key_rect.left_bottom(), key_rect.right_bottom()],
                    Stroke::new(1.0, Color32::from_rgb(88, 96, 112)),
                );
                if pitch.rem_euclid(12) == 0 {
                    gp.text(
                        Pos2::new(geom.left - 6.0, y + row_h * 0.5),
                        Align2::RIGHT_CENTER,
                        note_name(pitch),
                        mono_font((row_h * 0.44).clamp(9.0, 11.5)),
                        Color32::from_rgb(28, 34, 46),
                    );
                }
            } else {
                let key_rect = Rect::from_min_max(
                    Pos2::new(rect.left(), y + 0.5),
                    Pos2::new(rect.left() + KEY_GUTTER * 0.64, y + row_h * 0.92),
                );
                gp.rect_filled(key_rect, cr(1.5), Color32::from_rgb(20, 24, 33));
                gp.line_segment(
                    [key_rect.right_top(), key_rect.right_bottom()],
                    Stroke::new(1.4, Color32::from_rgb(82, 92, 112)),
                );
            }
            if active_pitch == Some(pitch) {
                gp.rect_filled(
                    Rect::from_min_max(
                        Pos2::new(geom.left - 5.0, y),
                        Pos2::new(geom.left - 1.0, y + row_h),
                    ),
                    0.0,
                    HUMAN_GOLD,
                );
            }
            pitch -= 1;
        }
        painter.line_segment(
            [
                Pos2::new(geom.left - 0.5, rect.top()),
                Pos2::new(geom.left - 0.5, rect.bottom()),
            ],
            Stroke::new(1.0, BORDER_CONTROL),
        );

        if view.show_other_tracks {
            for other in &snap.tracks {
                if other.id == track {
                    continue;
                }
                for note in &other.notes {
                    let r = note_rect(note, geom, roll_top, top_pitch, row_h);
                    tp.rect_filled(r, cr(2.0), Color32::from_rgba_unmultiplied(72, 92, 122, 38));
                    tp.rect_stroke(
                        r,
                        cr(2.0),
                        Stroke::new(1.0, Color32::from_rgba_unmultiplied(126, 150, 184, 64)),
                        StrokeKind::Inside,
                    );
                    if r.width() > 30.0 {
                        tp.text(
                            r.center(),
                            Align2::CENTER_CENTER,
                            format!("· {}", note.content.lyric.as_deref().unwrap_or("")),
                            sans_font(10.5),
                            Color32::from_rgba_unmultiplied(167, 177, 196, 90),
                        );
                    }
                }
            }
        }
    }
    fn drag_preview(self, drags: &crate::DragState) {
        let CanvasFrame {
            rect,
            geom,
            tp,
            top_pitch,
            row_h,
            roll_top,
            track_notes,
            curves,
            ..
        } = self;
        // 拖动 ghost
        if let Some(drag) = &drags.note_drag
            && let Some(orig) = track_notes.iter().find(|n| n.id == drag.note_id)
        {
            let ghost_note = NoteView {
                id: orig.id.clone(),
                start_tick: drag.preview_start,
                end_tick: drag.preview_end,
                content: NoteContent {
                    pitch: drag.preview_pitch,
                    ..orig.content()
                },
            };
            let gr = note_rect(&ghost_note, geom, roll_top, top_pitch, row_h);
            let overlaps = track_notes.iter().any(|other| {
                other.id != drag.note_id
                    && note_span_overlap(
                        other.start_tick,
                        other.end_tick,
                        drag.preview_start,
                        drag.preview_end,
                    )
            });
            let border_color = if overlaps { CORAL } else { HUMAN_GOLD };
            tp.rect_filled(
                gr,
                cr(2.0),
                Color32::from_rgba_unmultiplied(255, 217, 112, 42),
            );
            tp.rect_stroke(
                gr,
                cr(2.0),
                Stroke::new(2.0, border_color),
                StrokeKind::Inside,
            );
            let label = if overlaps {
                "与相邻音符重叠 · 松手将被拒绝（工程不变）".to_owned()
            } else {
                format!(
                    "{} · {}–{} tick",
                    note_name(drag.preview_pitch),
                    drag.preview_start,
                    drag.preview_end
                )
            };
            let tag_rect = Rect::from_min_size(
                Pos2::new(gr.left(), (gr.top() - 24.0).max(rect.top() + 2.0)),
                Vec2::new(
                    (label.chars().count() as f32 * 11.0 + 16.0).max(170.0),
                    21.0,
                ),
            );
            tp.rect_filled(tag_rect, cr(3.0), WELL_BG);
            tp.rect_stroke(
                tag_rect,
                cr(3.0),
                Stroke::new(1.0, border_color),
                StrokeKind::Inside,
            );
            text_center(tp, tag_rect, &label, sans_font(10.5), TEXT_PRIMARY);
        }

        if let Some(stroke) = &drags.curve_stroke
            && !stroke.from_lane
            && let Some(note) = track_notes.iter().find(|n| n.id == stroke.note_id)
        {
            let simplified = simplify_points(&stroke.points, 50.0, 24);
            let pts: Vec<Pos2> = simplified
                .iter()
                .map(|p| {
                    let tick = note.start_tick as f64 + p.offset_tick as f64;
                    let m = curves.base_at(tick).unwrap_or(note.content.pitch as f32)
                        + p.value_milli as f32 / 1000.0;
                    Pos2::new(
                        geom.tick_to_x(tick),
                        pitch_to_y_f(m, roll_top, top_pitch, row_h),
                    )
                })
                .collect();
            draw_poly_or_dashed(tp, &pts, Stroke::new(2.6, HUMAN_GOLD), false);
            for pos in &pts {
                tp.circle_filled(*pos, 2.5, HUMAN_GOLD);
            }
        }
    }
}
