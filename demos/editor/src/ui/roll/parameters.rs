use super::*;

impl Editor {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_bottom_lane(
        &mut self,
        ui: &mut egui::Ui,
        header: Rect,
        body: Rect,
        geom: &TimelineGeom,
        ctx: &egui::Context,
        notes: &[NoteView],
        check: &parhelion_app::PinCheckReport,
    ) {
        let painter = ui.painter().clone();
        painter.rect_filled(header, 0.0, PANEL_BG);
        painter.line_segment(
            [header.left_top(), header.right_top()],
            Stroke::new(1.0, BORDER_SUBTLE),
        );
        painter.line_segment(
            [header.left_bottom(), header.right_bottom()],
            Stroke::new(1.0, BORDER_SUBTLE),
        );

        let gutter = Rect::from_min_max(header.left_top(), Pos2::new(geom.left, header.bottom()));
        let gutter_label = match &self.panels.bottom_lane {
            BottomLane::PitchOffset => "半音".to_owned(),
            BottomLane::Duration => "音素".to_owned(),
            BottomLane::Hidden => "泳道".to_owned(),
            BottomLane::Custom(channel) => self
                .panels
                .scalar_curve_metas
                .iter()
                .find(|m| &m.channel == channel)
                .map_or_else(|| "曲线".to_owned(), |m| m.unit_label.clone()),
        };
        painter.text(
            gutter.center(),
            Align2::CENTER_CENTER,
            gutter_label,
            sans_font(10.5),
            TEXT_MUTED,
        );

        let mut row = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(Rect::from_min_max(
                    Pos2::new(geom.left + 6.0, header.top() + 2.0),
                    Pos2::new(geom.right, header.bottom() - 2.0),
                ))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let lpt = lane_tab(
            &mut row,
            "音高偏移",
            self.panels.bottom_lane == BottomLane::PitchOffset,
        );
        self.ui_hit_rects.insert("lane_pitch".to_owned(), lpt.rect);
        if lpt.clicked() {
            self.panels.bottom_lane = BottomLane::PitchOffset;
        }
        let ldu = lane_tab(
            &mut row,
            "音素时长",
            self.panels.bottom_lane == BottomLane::Duration,
        );
        self.ui_hit_rects
            .insert("lane_duration".to_owned(), ldu.rect);
        if ldu.clicked() {
            self.panels.bottom_lane = BottomLane::Duration;
        }
        for meta in &self.panels.scalar_curve_metas {
            let active = matches!(
                &self.panels.bottom_lane,
                BottomLane::Custom(ch) if ch == &meta.channel
            );
            let tab = lane_tab(&mut row, &meta.label, active);
            self.ui_hit_rects
                .insert(format!("lane_curve:{}", meta.channel), tab.rect);
            if tab.clicked() {
                self.panels.bottom_lane = BottomLane::Custom(meta.channel.clone());
            }
        }
        if button_styled(
            &mut row,
            if self.panels.bottom_lane == BottomLane::Hidden {
                "展开"
            } else {
                "收起"
            },
            self.panels.bottom_lane == BottomLane::Hidden,
            true,
            false,
        )
        .clicked()
        {
            self.panels.bottom_lane = if self.panels.bottom_lane == BottomLane::Hidden {
                BottomLane::PitchOffset
            } else {
                BottomLane::Hidden
            };
        }

        // 右侧：音素模式下放两态分段开关 [ IPA | 拼音 ]；音高偏移模式画带小色线样的图例。
        if self.panels.bottom_lane == BottomLane::Duration {
            let right_left = (geom.left + 230.0).min(geom.right - 230.0);
            let hint_x = row.cursor().min.x + 10.0;
            let legend_txt = "▼ 字首拍点 · 前发声行=声母提前量 · 韵母浅色左端为拍前过渡";
            let leg_font = sans_font(10.5);
            let leg_w = ui
                .painter()
                .layout_no_wrap(legend_txt.to_owned(), leg_font.clone(), TEXT_MUTED)
                .size()
                .x;
            let avail_w = (geom.right - 236.0) - hint_x;
            if avail_w >= leg_w + 12.0 {
                ui.painter()
                    .with_clip_rect(Rect::from_min_max(
                        Pos2::new(hint_x - 4.0, header.top()),
                        Pos2::new(geom.right - 232.0, header.bottom()),
                    ))
                    .text(
                        Pos2::new(hint_x, header.center().y),
                        Align2::LEFT_CENTER,
                        legend_txt,
                        leg_font,
                        TEXT_MUTED,
                    );
            }
            let _ = right_left;
            let right_rect = Rect::from_min_max(
                Pos2::new((geom.left + 230.0).min(geom.right - 230.0), header.top()),
                header.right_bottom(),
            );
            let mut rui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(right_rect)
                    .layout(egui::Layout::right_to_left(egui::Align::Center)),
            );
            rui.spacing_mut().item_spacing.x = 5.0;
            // 左到右视觉顺序为 [ IPA | 拼音 ]：right_to_left 布局先加最右的「拼音」。
            let rpy = button_styled(&mut rui, "拼音", !self.panels.phoneme_ipa_mode, true, false);
            self.ui_hit_rects.insert("lane_pinyin".to_owned(), rpy.rect);
            if rpy.clicked() {
                self.panels.phoneme_ipa_mode = false;
            }
            let rip = button_styled(&mut rui, "IPA", self.panels.phoneme_ipa_mode, true, false);
            self.ui_hit_rects.insert("lane_ipa".to_owned(), rip.rect);
            if rip.clicked() {
                self.panels.phoneme_ipa_mode = true;
            }
            if let Some(sel) = self.editing.selected.first().cloned() {
                let has_pins = check
                    .pins_for_note(&sel)
                    .iter()
                    .any(|p| p.channel == parhelion::pin_lifecycle::pin_channel::DURATION);
                if small_button(&mut rui, "清除手调", has_pins).clicked() {
                    let ids: Vec<String> = check
                        .pins_for_note(&sel)
                        .iter()
                        .filter(|p| p.channel == parhelion::pin_lifecycle::pin_channel::DURATION)
                        .map(|p| p.id.clone())
                        .collect();
                    let res = self.controller.session.discard_pins(
                        self.displayed_pin,
                        &self.editing.track.clone(),
                        &ids,
                        "discard_pin",
                    );
                    self.report_edit(res, "已清除选中音符的时长手调（可撤销）", ctx);
                    self.editing.draft = self.make_draft(&self.editing.track.clone(), &sel);
                }
            }
        } else if self.panels.bottom_lane == BottomLane::PitchOffset {
            // 图例（带线样）画在 header 右侧，11px 清晰可读，不占卷帘画布。
            let items: [(&str, Color32, bool); 3] = [
                ("基底", CURVE_BASE, false),
                ("生效手调", HUMAN_GOLD, false),
                ("未生效", SAND, true),
            ];
            let font = sans_font(11.0);
            let mut widths = Vec::new();
            for (label, _, _) in &items {
                let tw = painter
                    .layout_no_wrap((*label).to_owned(), font.clone(), TEXT_SECONDARY)
                    .size()
                    .x;
                widths.push(22.0 + 5.0 + tw + 14.0);
            }
            let total_w: f32 = widths.iter().sum();
            let mut x = (geom.right - total_w - 10.0).max(geom.left + 180.0);
            for (label, col, dashed) in &items {
                let cy = header.center().y;
                if *dashed {
                    dashed_line(
                        &painter,
                        Pos2::new(x, cy),
                        Pos2::new(x + 22.0, cy),
                        Stroke::new(1.6, *col),
                        4.0,
                        3.0,
                    );
                } else {
                    painter.line_segment(
                        [Pos2::new(x, cy), Pos2::new(x + 22.0, cy)],
                        Stroke::new(2.0, *col),
                    );
                }
                painter.text(
                    Pos2::new(x + 27.0, cy),
                    Align2::LEFT_CENTER,
                    *label,
                    font.clone(),
                    TEXT_SECONDARY,
                );
                let tw = painter
                    .layout_no_wrap((*label).to_owned(), font.clone(), TEXT_SECONDARY)
                    .size()
                    .x;
                x += 22.0 + 5.0 + tw + 14.0;
            }
        }

        painter.rect_filled(body, 0.0, WELL_BG);
        painter.line_segment(
            [
                Pos2::new(geom.left - 0.5, header.top()),
                Pos2::new(geom.left - 0.5, body.bottom()),
            ],
            Stroke::new(1.0, BORDER_SUBTLE),
        );

        match &self.panels.bottom_lane {
            BottomLane::Hidden => {}
            BottomLane::PitchOffset => {
                self.draw_pitch_offset_lane(ui, body, geom, ctx, notes, check)
            }
            BottomLane::Duration => self.draw_duration_lane(ui, body, geom, ctx, notes, check),
            BottomLane::Custom(channel) => {
                let meta = self
                    .panels
                    .scalar_curve_metas
                    .iter()
                    .find(|m| &m.channel == channel)
                    .cloned();
                match meta {
                    Some(meta) => {
                        self.draw_scalar_curve_lane(ui, body, geom, ctx, notes, check, &meta)
                    }
                    None => {
                        painter.text(
                            body.center(),
                            Align2::CENTER_CENTER,
                            format!("自定义曲线通道 {channel} 缺少元数据，仅保留手调数据"),
                            sans_font(11.0),
                            TEXT_MUTED,
                        );
                    }
                }
            }
        }
    }

    pub(super) fn draw_pitch_offset_lane(
        &mut self,
        ui: &mut egui::Ui,
        body: Rect,
        geom: &TimelineGeom,
        ctx: &egui::Context,
        notes: &[NoteView],
        check: &parhelion_app::PinCheckReport,
    ) {
        let painter = ui.painter().clone();
        let bp = painter.with_clip_rect(Rect::from_min_max(
            Pos2::new(geom.left, body.top()),
            Pos2::new(geom.right, body.bottom()),
        ));
        let zero_y = body.center().y;
        let max_st = 3.5f32;
        let half_h = body.height() * 0.5 - 14.0;
        let val_to_y = |v: f32| zero_y - (v / max_st) * half_h;
        let y_to_val = |y: f32| ((zero_y - y) / half_h * max_st).clamp(-3.5, 3.5);

        let gutter = Rect::from_min_max(
            Pos2::new(body.left(), body.top()),
            Pos2::new(geom.left, body.bottom()),
        );
        painter.rect_filled(gutter, 0.0, WELL_BG);
        for st in [-2, -1, 0, 1, 2] {
            let y = val_to_y(st as f32).round();
            if y >= body.top() + 6.0 && y <= body.bottom() - 6.0 {
                if st == 0 {
                    dashed_line(
                        &bp,
                        Pos2::new(geom.left, y),
                        Pos2::new(geom.right, y),
                        Stroke::new(1.0, SAND.gamma_multiply(0.55)),
                        4.0,
                        4.0,
                    );
                } else {
                    bp.line_segment(
                        [Pos2::new(geom.left, y), Pos2::new(geom.right, y)],
                        Stroke::new(1.0, GRID_SUB.gamma_multiply(0.8)),
                    );
                }
                painter.text(
                    Pos2::new(geom.left - 7.0, y),
                    Align2::RIGHT_CENTER,
                    format!("{st:+}"),
                    mono_font(10.0),
                    if st == 0 { TEXT_SECONDARY } else { TEXT_MUTED },
                );
            }
        }

        // 竖向只留拍线与小节线，不画密麻 1/16 方格纸。
        crate::roll::draw_beat_grid_lines(&bp, body, geom);

        for note in notes {
            let x0 = geom.tick_to_x(note.start_tick as f64);
            let x1 = geom.tick_to_x(note.end_tick as f64);
            if x1 < geom.left || x0 > geom.right {
                continue;
            }
            bp.rect_filled(
                Rect::from_min_max(Pos2::new(x0, body.top()), Pos2::new(x1, body.bottom())),
                0.0,
                Color32::from_rgba_unmultiplied(
                    126,
                    150,
                    184,
                    if self.editing.selected.contains(&note.id) {
                        18
                    } else {
                        9
                    },
                ),
            );
        }

        let pitch_ch = parhelion::pin_lifecycle::pin_channel::PITCH_OFFSET;
        let unapplied_pitch = check
            .pins
            .iter()
            .filter(|p| p.channel == pitch_ch && p.status != PinStatus::Effective)
            .count();
        if unapplied_pitch > 0 {
            let eff_pitch = check
                .pins
                .iter()
                .filter(|p| p.channel == pitch_ch && p.status == PinStatus::Effective)
                .count();
            let text = if eff_pitch > 0 {
                format!("{unapplied_pitch} 笔音高未生效（虚线不发声） · {eff_pitch} 笔照常生效")
            } else {
                format!("{unapplied_pitch} 笔音高曲线未生效（虚线为原手调，不进入发声）")
            };
            let font = sans_font(10.5);
            let tw = bp
                .layout_no_wrap(text.clone(), font.clone(), CORAL)
                .size()
                .x;
            let bw = (tw + 20.0)
                .min((geom.right - geom.left - 16.0).max(120.0))
                .max(120.0);
            let banner = Rect::from_min_size(
                Pos2::new(geom.left + 8.0, body.top() + 6.0),
                Vec2::new(bw, 20.0),
            );
            bp.rect_filled(banner, cr(3.0), CORAL_BG);
            bp.rect_stroke(
                banner,
                cr(3.0),
                Stroke::new(1.0, CORAL.gamma_multiply(0.7)),
                StrokeKind::Inside,
            );
            text_center(&bp, banner, &text, font, CORAL);
        }

        let mut dot_hits: Vec<(Pos2, String, usize, Vec<LocalPoint>)> = Vec::new();
        for pin in &check.pins {
            if pin.channel != pitch_ch {
                continue;
            }
            let Some(note) = notes.iter().find(|n| n.id == pin.note_id) else {
                continue;
            };
            if pin.status == PinStatus::Effective {
                let mut seg = Vec::new();
                let mut t = note.start_tick as f64;
                while t <= note.end_tick as f64 {
                    let Some(m_base) = self.cache.curves.base_at(t) else {
                        t += 6.0;
                        continue;
                    };
                    let m_final = self.cache.curves.final_at(t).unwrap_or(m_base);
                    seg.push(Pos2::new(geom.tick_to_x(t), val_to_y(m_final - m_base)));
                    t += 6.0;
                }
                // 0 音分基线与手调偏移曲线之间的半透明暖金面积带，让音高包络一眼可读。
                let zero_y = val_to_y(0.0);
                let area_fill = Color32::from_rgba_unmultiplied(255, 214, 102, 28);
                for pair in seg.windows(2) {
                    let (a, b) = (pair[0], pair[1]);
                    let quad = vec![Pos2::new(a.x, zero_y), a, b, Pos2::new(b.x, zero_y)];
                    bp.add(Shape::convex_polygon(quad, area_fill, Stroke::NONE));
                }
                draw_glow_polyline(&bp, &seg, HUMAN_GOLD, 2.3, 68);
                for (idx, p) in pin.points.iter().enumerate() {
                    let abs_tick = note.start_tick as f64 + p.offset_tick as f64;
                    let pos = Pos2::new(
                        geom.tick_to_x(abs_tick),
                        val_to_y(crate::pitch_support::local_semitone_f32(p)),
                    );
                    let hovered = ui
                        .input(|i| i.pointer.hover_pos())
                        .is_some_and(|h| h.distance(pos) < 9.0);
                    bp.circle_filled(pos, if hovered { 6.0 } else { 4.8 }, WELL_BG);
                    bp.circle_filled(pos, if hovered { 4.4 } else { 3.4 }, HUMAN_GOLD);
                    if self.editing.selected.contains(&note.id) || hovered {
                        bp.circle_stroke(
                            pos,
                            4.8,
                            Stroke::new(1.0, HUMAN_GOLD.gamma_multiply(0.7)),
                        );
                    }
                    dot_hits.push((pos, note.id.clone(), idx, pin.points.clone()));
                }
            } else {
                let tpqn_g = self.controller.session.snapshot().timeline.tpqn.max(1);
                let beat_sec_g = 60.0 / self.view_bpm();
                let track = curve::ghost_offset_track(note, &pin.points, tpqn_g, self.view_bpm());
                let max_pt_tk = pin
                    .points
                    .iter()
                    .map(|p| note.start_tick as f64 + p.offset_tick.max(0) as f64)
                    .fold(note.end_tick as f64, f64::max);
                let end_tk = max_pt_tk.max(note.end_tick as f64);
                let mut sample_tks: Vec<f64> = Vec::new();
                let mut tick = note.start_tick as f64;
                while tick <= end_tk {
                    sample_tks.push(tick);
                    tick += 4.0;
                }
                for p in &pin.points {
                    sample_tks.push(
                        (note.start_tick as f64 + p.offset_tick as f64)
                            .clamp(note.start_tick as f64, end_tk),
                    );
                }
                sample_tks.sort_by(|a, b| a.total_cmp(b));
                sample_tks.dedup_by(|a, b| (*a - *b).abs() < 0.05);
                let ghost: Vec<Pos2> = sample_tks
                    .iter()
                    .map(|&tk| {
                        let t_sec = track.start_sec
                            + ((tk - note.start_tick as f64) / tpqn_g as f64) * beat_sec_g;
                        Pos2::new(
                            geom.tick_to_x(tk),
                            val_to_y(curve::offset_value_at(&track, t_sec)),
                        )
                    })
                    .collect();
                let color = if pin.status == PinStatus::Inapplicable {
                    CORAL
                } else {
                    SAND
                };
                draw_poly_or_dashed(&bp, &ghost, Stroke::new(1.8, color), true);
                for (idx, p) in pin.points.iter().enumerate() {
                    let tick = note.start_tick as f64 + p.offset_tick as f64;
                    let pos = Pos2::new(
                        geom.tick_to_x(tick),
                        val_to_y(crate::pitch_support::local_semitone_f32(p)),
                    );
                    bp.circle_filled(pos, 4.2, WELL_BG);
                    bp.circle_stroke(pos, 3.5, Stroke::new(1.4, color));
                    dot_hits.push((pos, note.id.clone(), idx, pin.points.clone()));
                }
            }
        }

        if let Some(stroke) = &self.drags.curve_stroke
            && stroke.from_lane
            && let Some(note) = notes.iter().find(|n| n.id == stroke.note_id)
        {
            let pts: Vec<Pos2> = stroke
                .points
                .iter()
                .map(|p| {
                    Pos2::new(
                        geom.tick_to_x(note.start_tick as f64 + p.offset_tick as f64),
                        val_to_y(crate::pitch_support::local_semitone_f32(p)),
                    )
                })
                .collect();
            draw_poly_or_dashed(&bp, &pts, Stroke::new(2.4, HUMAN_GOLD), false);
        }

        if let Some(drag) = &self.drags.param_drag
            && let Some(note) = notes.iter().find(|n| n.id == drag.note_id)
        {
            let pts: Vec<Pos2> = drag
                .points
                .iter()
                .map(|p| {
                    Pos2::new(
                        geom.tick_to_x(note.start_tick as f64 + p.offset_tick as f64),
                        val_to_y(crate::pitch_support::local_semitone_f32(p)),
                    )
                })
                .collect();
            draw_poly_or_dashed(&bp, &pts, Stroke::new(2.6, HUMAN_GOLD), false);
            for p in &pts {
                bp.circle_filled(*p, 4.2, HUMAN_GOLD);
            }
        }

        let ph = self
            .playhead_tick()
            .unwrap_or(self.playback.cursor_tick as f64);
        let px = geom.tick_to_x(ph).round();
        if px >= geom.left && px <= geom.right {
            bp.line_segment(
                [Pos2::new(px, body.top()), Pos2::new(px, body.bottom())],
                Stroke::new(3.2, WELL_BG),
            );
            bp.line_segment(
                [Pos2::new(px, body.top()), Pos2::new(px, body.bottom())],
                Stroke::new(1.5, PLAYHEAD),
            );
        }

        let timeline_body = Rect::from_min_max(
            Pos2::new(geom.left, body.top()),
            Pos2::new(geom.right, body.bottom()),
        );
        let response = ui.interact(
            timeline_body,
            ui.id().with("pitch_offset_lane"),
            Sense::click_and_drag(),
        );

        if response.secondary_clicked()
            && self.preview_node.is_none()
            && let Some(pos) = response.interact_pointer_pos()
            && let Some(hit) = dot_hits.iter().find(|h| h.0.distance(pos) < 9.0)
        {
            let mut rest = hit.3.clone();
            if hit.2 < rest.len() {
                rest.remove(hit.2);
            }
            let res = if rest.is_empty() {
                let pin_ids: Vec<String> = check
                    .pins_for_note(&hit.1)
                    .iter()
                    .filter(|p| p.channel == pitch_ch)
                    .map(|p| p.id.clone())
                    .collect();
                self.controller.session.discard_pins(
                    self.displayed_pin,
                    &self.editing.track.clone(),
                    &pin_ids,
                    "discard_pin",
                )
            } else {
                self.controller.session.upsert_pin(
                    self.displayed_pin,
                    &self.editing.track.clone(),
                    &hit.1,
                    PinDraft::PitchOffset(rest),
                    &self.pin_host(),
                )
            };
            self.report_edit(res, "已移除控制点（可撤销）", ctx);
        }

        if response.clicked()
            && self.preview_node.is_none()
            && let Some(pos) = response.interact_pointer_pos()
            && local_lane_double(&mut self.drags.last_lane_click, pos, ui.input(|i| i.time))
        {
            let tick = geom.x_to_tick(pos.x);
            if let Some(note) = notes
                .iter()
                .find(|n| tick >= n.start_tick as f64 && tick < n.end_tick as f64)
            {
                let off = crate::roll::local_note_offset(tick, note);
                let val_milli = (y_to_val(pos.y) * 1000.0 / 50.0).round() as i64;
                let mut pts = self.existing_pitch_points_for(&note.id, check);
                pts.retain(|p| (p.offset_tick - off).abs() > 3);
                pts.push(LocalPoint::from_offset_milli(off, val_milli));
                pts.sort_by_key(|p| p.offset_tick);
                let res = self.controller.session.upsert_pin(
                    self.displayed_pin,
                    &self.editing.track.clone(),
                    &note.id,
                    PinDraft::PitchOffset(pts),
                    &self.pin_host(),
                );
                self.report_edit(
                    res,
                    format!(
                        "已添加手调点（偏移 {off} tick，{:+.2} 半音）",
                        val_milli as f64 / 1000.0
                    ),
                    ctx,
                );
            }
        }

        if response.drag_started()
            && self.preview_node.is_none()
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            if let Some(hit) = dot_hits.iter().find(|h| h.0.distance(origin) < 10.0) {
                self.drags.param_drag = Some(ParamPointDrag {
                    track_id: self.editing.track.clone(),
                    note_id: hit.1.clone(),
                    point_index: hit.2,
                    points: hit.3.clone(),
                    expected: self.displayed_pin,
                });
            } else {
                let tick = geom.x_to_tick(origin.x);
                if let Some(note) = notes
                    .iter()
                    .find(|n| tick >= n.start_tick as f64 && tick < n.end_tick as f64)
                {
                    let off = crate::roll::local_note_offset(tick, note);
                    let val_milli = (y_to_val(origin.y) * 1000.0 / 50.0).round() as i64;
                    self.drags.curve_stroke = Some(CurveStroke {
                        track_id: self.editing.track.clone(),
                        note_id: note.id.clone(),
                        points: vec![LocalPoint::from_offset_milli(off, val_milli)],
                        expected: self.displayed_pin,
                        from_lane: true,
                    });
                }
            }
        }

        if let Some(mut drag) = self.drags.param_drag.take() {
            if ui.input(|i| i.pointer.primary_down()) {
                if let Some(pos) = ui.input(|i| i.pointer.interact_pos())
                    && let Some(note) = notes.iter().find(|n| n.id == drag.note_id)
                {
                    let span = (note.end_tick - note.start_tick) as i64;
                    let raw_off =
                        (geom.x_to_tick(pos.x) as i64 - note.start_tick as i64).clamp(0, span - 1);
                    let min_o = if drag.point_index > 0 {
                        drag.points[drag.point_index - 1].offset_tick + 1
                    } else {
                        0
                    };
                    let max_o = drag
                        .points
                        .get(drag.point_index + 1)
                        .map_or(span - 1, |p| p.offset_tick - 1);
                    let off = raw_off.clamp(min_o.min(max_o), max_o.max(min_o));
                    let val_milli = (y_to_val(pos.y) * 1000.0 / 50.0)
                        .round()
                        .clamp(-3500.0, 3500.0) as i64;
                    if let Some(p) = drag.points.get_mut(drag.point_index) {
                        p.offset_tick = off;
                        p.value = crate::pitch_support::offset_value_milli(val_milli);
                    }
                }
                self.drags.param_drag = Some(drag);
            } else {
                let result = self.controller.session.upsert_pin(
                    drag.expected,
                    &drag.track_id,
                    &drag.note_id,
                    PinDraft::PitchOffset(drag.points.clone()),
                    &self.pin_host(),
                );
                self.report_edit(result, "已移动控制点（1 次拖动 = 1 步撤销）", ctx);
            }
        }

        if let Some(mut stroke) = self.drags.curve_stroke.take() {
            if stroke.from_lane {
                if ui.input(|i| i.pointer.primary_down()) {
                    if let Some(pos) = ui.input(|i| i.pointer.interact_pos())
                        && let Some(note) = notes.iter().find(|n| n.id == stroke.note_id)
                    {
                        let off = crate::roll::local_note_offset(geom.x_to_tick(pos.x), note);
                        let val_milli = (y_to_val(pos.y) * 1000.0 / 50.0)
                            .round()
                            .clamp(-3500.0, 3500.0) as i64;
                        crate::roll::push_stroke_sample(&mut stroke.points, off, val_milli);
                    }
                    self.drags.curve_stroke = Some(stroke);
                } else if let Some(note) = notes.iter().find(|n| n.id == stroke.note_id) {
                    let span = (note.end_tick - note.start_tick) as i64;
                    let merged = merge_stroke_into_points(
                        &self.existing_pitch_points_for(&note.id, check),
                        &stroke.points,
                        span,
                    );
                    let res = self.controller.session.upsert_pin(
                        stroke.expected,
                        &stroke.track_id,
                        &note.id,
                        PinDraft::PitchOffset(merged),
                        &self.pin_host(),
                    );
                    self.report_edit(res, "已手绘音高偏移（1 步记录，可试听）", ctx);
                }
            } else {
                self.drags.curve_stroke = Some(stroke);
            }
        }
    }
}
