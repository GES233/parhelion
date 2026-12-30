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
        if let Some(m) = &self.drags.marquee {
            let mr = Rect::from_two_pos(m.origin, m.current).intersect(timeline_rect);
            tp.rect_filled(mr, 0.0, Color32::from_rgba_unmultiplied(108, 178, 242, 34));
            tp.rect_stroke(mr, 0.0, Stroke::new(1.0, SELECTION), StrokeKind::Inside);
        }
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
            let color = if is_black_key(pitch) {
                ROW_BLACK_KEY
            } else {
                ROW_WHITE_KEY
            };
            tp.rect_filled(row_rect, 0.0, color);
            // 相邻白键行（E/F、B/C）之间也必须有分隔线，否则会并成一条两倍高的亮带。
            let line = if pitch.rem_euclid(12) == 0 {
                GRID_BEAT.gamma_multiply(0.62)
            } else {
                GRID_SUB.gamma_multiply(0.55)
            };
            tp.line_segment(
                [Pos2::new(geom.left, y_row), Pos2::new(geom.right, y_row)],
                Stroke::new(1.0, line),
            );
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
                .map(|n| crate::pitch_support::midi_key(&n.content.pitch))
        });

        // 键盘侧栏（固定 sticky，不随横向滚动移动）
        let gutter = Rect::from_min_max(rect.left_top(), Pos2::new(geom.left, rect.bottom()));
        // 键盘底板略亮于卷帘井底，近黑键面才能在深色界面上保持可辨的轮廓。
        painter.rect_filled(gutter, 0.0, Color32::from_rgb(26, 32, 45));
        let gp = painter.with_clip_rect(gutter);
        let mut pitch = top_pitch.ceil() as i64;
        loop {
            let y = roll_top + (top_pitch - pitch as f32) * row_h;
            if y >= rect.bottom() {
                break;
            }
            // 调内标记只落在琴键上（冰蓝调）；卷帘行底色恒按黑白键，不参与调式染色。
            let scale_key = view.scale_highlight && in_scale(pitch);
            if !is_black_key(pitch) {
                let key_rect = Rect::from_min_max(
                    Pos2::new(rect.left() + 1.0, y),
                    Pos2::new(geom.left - 1.0, y + row_h - 0.5),
                );
                gp.rect_filled(
                    key_rect,
                    cr(1.5),
                    if scale_key {
                        Color32::from_rgb(188, 216, 241)
                    } else {
                        Color32::from_rgb(213, 218, 227)
                    },
                );
                gp.line_segment(
                    [
                        Pos2::new(key_rect.left() + 2.0, key_rect.top() + 0.5),
                        Pos2::new(key_rect.right() - 2.0, key_rect.top() + 0.5),
                    ],
                    Stroke::new(
                        1.0,
                        if scale_key {
                            Color32::from_rgb(221, 238, 251)
                        } else {
                            Color32::from_rgb(236, 240, 247)
                        },
                    ),
                );
                gp.line_segment(
                    [key_rect.left_bottom(), key_rect.right_bottom()],
                    Stroke::new(
                        if pitch.rem_euclid(12) == 0 { 1.8 } else { 1.0 },
                        if pitch.rem_euclid(12) == 0 {
                            Color32::from_rgb(62, 70, 88)
                        } else {
                            Color32::from_rgb(88, 96, 112)
                        },
                    ),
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
                let key_top = y + row_h * 0.14;
                let key_bottom = y + row_h * 0.86;
                let key_rect = Rect::from_min_max(
                    Pos2::new(rect.left(), key_top),
                    Pos2::new(rect.left() + KEY_GUTTER * 0.62, key_bottom),
                );
                gp.rect_filled(
                    key_rect,
                    cr(2.0),
                    if scale_key {
                        Color32::from_rgb(20, 46, 74)
                    } else {
                        Color32::from_rgb(7, 10, 16)
                    },
                );
                gp.line_segment(
                    [key_rect.left_top(), key_rect.right_top()],
                    Stroke::new(
                        1.0,
                        if scale_key {
                            Color32::from_rgb(66, 100, 136)
                        } else {
                            Color32::from_rgb(58, 68, 88)
                        },
                    ),
                );
                gp.line_segment(
                    [key_rect.left_bottom(), key_rect.right_bottom()],
                    Stroke::new(
                        1.0,
                        if scale_key {
                            Color32::from_rgb(66, 100, 136)
                        } else {
                            Color32::from_rgb(58, 68, 88)
                        },
                    ),
                );
                gp.line_segment(
                    [
                        Pos2::new(key_rect.left(), key_top + 1.0),
                        Pos2::new(key_rect.left(), key_bottom - 1.0),
                    ],
                    Stroke::new(
                        1.0,
                        if scale_key {
                            Color32::from_rgb(74, 110, 148)
                        } else {
                            Color32::from_rgb(64, 74, 96)
                        },
                    ),
                );
                gp.line_segment(
                    [key_rect.right_top(), key_rect.right_bottom()],
                    Stroke::new(
                        1.5,
                        if scale_key {
                            Color32::from_rgb(126, 184, 232)
                        } else {
                            Color32::from_rgb(116, 132, 160)
                        },
                    ),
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
                let accent = track_accent_for(snap, &other.id);
                for note in &other.notes {
                    let r = note_rect(note, geom, roll_top, top_pitch, row_h);
                    tp.rect_filled(
                        r,
                        cr(2.0),
                        Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 24),
                    );
                    tp.rect_stroke(
                        r,
                        cr(2.0),
                        Stroke::new(
                            1.0,
                            Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 70),
                        ),
                        StrokeKind::Inside,
                    );
                    if r.width() > 30.0 {
                        let ltp = tp.with_clip_rect(r.shrink2(Vec2::new(2.0, 1.0)));
                        ltp.text(
                            r.center(),
                            Align2::CENTER_CENTER,
                            note_lyric_text(note),
                            sans_font(10.5),
                            Color32::from_rgba_unmultiplied(
                                accent.r(),
                                accent.g(),
                                accent.b(),
                                150,
                            ),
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
        // 拖动 ghost：预览列表包含所有将一起提交的音符（多选移动时整组绘制）。
        if let Some(drag) = &drags.note_drag
            && !drag.preview_notes.is_empty()
        {
            let moving: std::collections::BTreeSet<&str> =
                drag.origins.iter().map(|o| o.id.as_str()).collect();
            let mut any_overlap = false;
            for p in &drag.preview_notes {
                let content = track_notes
                    .iter()
                    .find(|n| n.id == p.id)
                    .map(|orig| NoteContent {
                        pitch: p.pitch.clone(),
                        ..orig.content()
                    })
                    .unwrap_or_else(|| NoteContent {
                        pitch: p.pitch.clone(),
                        lyric: None,
                        explicit_phonemes: None,
                        melisma_flag: false,
                    });
                let ghost_note = NoteView {
                    id: p.id.clone(),
                    start_tick: p.start,
                    end_tick: p.end,
                    content,
                };
                let gr = note_rect(&ghost_note, geom, roll_top, top_pitch, row_h);
                let overlaps = track_notes.iter().any(|other| {
                    !moving.contains(other.id.as_str())
                        && note_span_overlap(other.start_tick, other.end_tick, p.start, p.end)
                });
                any_overlap |= overlaps;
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
            }
            if let Some(anchor) = drag
                .preview_notes
                .iter()
                .find(|p| p.id == drag.note_id)
                .or_else(|| drag.preview_notes.first())
            {
                let ar = Rect::from_min_max(
                    Pos2::new(
                        geom.tick_to_x(anchor.start as f64).round(),
                        pitch_to_y_f(
                            crate::pitch_support::semitone_f32(&anchor.pitch),
                            roll_top,
                            top_pitch,
                            row_h,
                        ) - row_h * 0.5,
                    ),
                    Pos2::new(
                        geom.tick_to_x(anchor.end as f64).round(),
                        pitch_to_y_f(
                            crate::pitch_support::semitone_f32(&anchor.pitch),
                            roll_top,
                            top_pitch,
                            row_h,
                        ) + row_h * 0.5,
                    ),
                );
                let label = if any_overlap {
                    "与相邻音符重叠 · 已限制边界".to_owned()
                } else if drag.preview_notes.len() > 1 {
                    format!(
                        "{} 个音符一起移动 · 位置 {:.2} 拍",
                        drag.preview_notes.len(),
                        anchor.start as f64 / TPQN_F
                    )
                } else {
                    format!(
                        "{} · 位置 {:.2} 拍 · 时长 {:.2} 拍",
                        note_name(crate::pitch_support::midi_key(&anchor.pitch)),
                        anchor.start as f64 / TPQN_F,
                        (anchor.end - anchor.start) as f64 / TPQN_F
                    )
                };
                let border_color = if any_overlap { CORAL } else { HUMAN_GOLD };
                let tag_rect = Rect::from_min_size(
                    Pos2::new(ar.left(), (ar.top() - 24.0).max(rect.top() + 2.0)),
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
                    let m = curves
                        .base_at(tick)
                        .unwrap_or(crate::pitch_support::semitone_f32(&note.content.pitch))
                        + crate::pitch_support::local_semitone_f32(p);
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
