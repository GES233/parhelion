use super::*;
impl Editor {
    pub(super) fn paint_notes(
        &self,
        frame: CanvasFrame<'_>,
        sorted_notes: &[NoteView],
    ) -> HitRegions {
        let CanvasFrame {
            geom,
            tp,
            top_pitch,
            row_h,
            roll_top,
            check,
            ph_tick,
            ..
        } = frame;
        let mut hit_list: Vec<(Rect, String)> = Vec::new();

        // 只有真实渲染过的 peaks 才画波形参考；在填充之后、曲线之前绘制。
        let real_peaks = self.playback.player.peaks();
        let use_real_peaks = !real_peaks.is_empty()
            && self.preview_node.is_none()
            && self.playback.player.last_start_tick() == 0;
        let wave_color = Color32::from_rgba_unmultiplied(186, 206, 236, 78);

        for note in sorted_notes {
            let r = note_rect(note, geom, roll_top, top_pitch, row_h);
            let selected = self.preview_node.is_none() && self.editing.selected.contains(&note.id);
            let dimmed_by_drag = self
                .drags
                .note_drag
                .as_ref()
                .is_some_and(|d| d.note_id == note.id && d.track_id == self.editing.track);

            let mut fill = if selected {
                NOTE_SELECTED_FILL
            } else {
                NOTE_FILL
            };
            if dimmed_by_drag {
                fill = NOTE_FILL.gamma_multiply(0.55);
            } else if ph_tick
                .is_some_and(|t| t >= note.start_tick as f64 && t < note.end_tick as f64)
            {
                fill = Color32::from_rgb(62, 120, 192);
            }
            if selected {
                tp.rect_filled(
                    r.expand(2.0),
                    cr(6.5),
                    Color32::from_rgba_unmultiplied(104, 178, 242, 42),
                );
            }
            tp.rect_filled(r, cr(5.0), fill);
            // 顶部极细镜面高光带，赋予音符玻璃质感与纵深层次。
            if r.width() > 8.0 && r.height() > 6.0 {
                let spec = Rect::from_min_max(
                    Pos2::new(r.left() + 3.0, r.top() + 1.0),
                    Pos2::new(r.right() - 3.0, r.top() + 2.5),
                );
                tp.rect_filled(
                    spec,
                    cr(1.0),
                    Color32::from_rgba_unmultiplied(186, 224, 255, if selected { 95 } else { 52 }),
                );
            }
            tp.rect_stroke(
                r,
                cr(5.0),
                Stroke::new(
                    if selected { 1.5 } else { 1.0 },
                    if selected {
                        SELECTION
                    } else {
                        NOTE_BORDER.gamma_multiply(0.78)
                    },
                ),
                StrokeKind::Inside,
            );

            if use_real_peaks {
                let inner = r.shrink2(Vec2::new(4.0, 5.0));
                if inner.height() > 6.0 && inner.width() > 4.0 {
                    let wp = tp.with_clip_rect(inner);
                    let bars = ((inner.width() / 4.0).round() as usize).clamp(4, 80);
                    let beat_sec = 60.0 / self.playback_bpm();
                    let t0 = LEAD_IN_SEC + note.start_tick as f64 / TPQN_F * beat_sec;
                    let t1 = LEAD_IN_SEC + note.end_tick as f64 / TPQN_F * beat_sec;
                    let dur = self.playback.player.last_duration_sec().max(0.01);
                    for i in 0..bars {
                        let frac = (i as f32 + 0.5) / bars as f32;
                        let t = t0 + (t1 - t0) * f64::from(frac);
                        let idx = ((t / dur) * real_peaks.len() as f64) as usize;
                        let amp = real_peaks.get(idx).copied().unwrap_or(0.0);
                        let half_h = (amp * inner.height() * 0.44).max(0.6);
                        let x = inner.left() + inner.width() * frac;
                        wp.line_segment(
                            [
                                Pos2::new(x, r.center().y - half_h),
                                Pos2::new(x, r.center().y + half_h),
                            ],
                            Stroke::new(2.0, wave_color),
                        );
                    }
                }
            }

            // 音符右上角只标「非生效」状态小图标（不再画误导成弯音的金顶线）。
            if let Some(pin) = check
                .pins_for_note(&note.id)
                .into_iter()
                .find(|p| p.status != PinStatus::Effective)
            {
                let (glyph, color) = match pin.status {
                    PinStatus::NeedsReview => (Glyph::Pending, SAND),
                    PinStatus::Inapplicable => (Glyph::Degrade, CORAL),
                    PinStatus::Paused => (Glyph::Paused, SAND),
                    PinStatus::Effective => (Glyph::Keep, SKY),
                };
                draw_glyph(
                    tp,
                    Pos2::new(r.right() - 8.5, r.top() + 8.0),
                    3.0,
                    glyph,
                    color,
                );
            }

            hit_list.push((r, note.id.clone()));
        }

        // 连音桥接：延续音符与主字之间缝桥接 + 底部连音线，读作同一字的延伸而非独立加减号。
        for pair in sorted_notes.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            if !b.content.melisma_flag {
                continue;
            }
            let ra = note_rect(a, geom, roll_top, top_pitch, row_h);
            let rb = note_rect(b, geom, roll_top, top_pitch, row_h);
            let seam_x0 = ra.right() - 1.0;
            let seam_x1 = rb.left() + 1.0;
            if (seam_x1 - seam_x0).abs() < 4.0
                && (ra.center().y - rb.center().y).abs() < row_h * 0.5
            {
                let y0 = ra.top().min(rb.top()) + 2.0;
                let y1 = ra.bottom().max(rb.bottom()) - 2.0;
                tp.rect_filled(
                    Rect::from_min_max(
                        Pos2::new(seam_x0.min(seam_x1), y0),
                        Pos2::new(seam_x0.max(seam_x1), y1),
                    ),
                    0.0,
                    NOTE_FILL,
                );
            }
            let bridge_y = ra.bottom().max(rb.bottom()) + 2.0;
            tp.line_segment(
                [
                    Pos2::new(ra.left() + 6.0, bridge_y),
                    Pos2::new(rb.right() - 6.0, bridge_y),
                ],
                Stroke::new(1.8, SKY.gamma_multiply(0.75)),
            );
        }

        hit_list
    }
    pub(super) fn paint_curves(&self, frame: CanvasFrame<'_>) {
        let CanvasFrame {
            geom,
            tp,
            top_pitch,
            row_h,
            roll_top,
            track_notes,
            check,
            curves,
            ..
        } = frame;
        if self.view.show_base_curve {
            for pts in segments_in_view(&curves.base_segments, geom, |m| {
                pitch_to_y_f(m, roll_top, top_pitch, row_h)
            }) {
                draw_glow_polyline(tp, &pts, CURVE_BASE.gamma_multiply(0.78), 1.4, 38);
            }
        }

        if self.view.show_final_curve && curves.has_effective_human {
            let effective_notes: Vec<String> = check
                .lowered_pitch_offsets
                .iter()
                .map(|(id, _)| id.clone())
                .chain(check.lowered_score_pitch.iter().map(|(id, _)| id.clone()))
                .collect();
            for seg in &curves.final_segments {
                let Some((first_tick, _)) = seg.first() else {
                    continue;
                };
                let belongs = effective_notes.iter().any(|id| {
                    track_notes
                        .iter()
                        .find(|n| &n.id == id)
                        .is_some_and(|n| (n.start_tick as f64 - *first_tick).abs() < 0.01)
                });
                let pts: Vec<Pos2> = seg
                    .iter()
                    .map(|(t, m)| {
                        Pos2::new(
                            geom.tick_to_x(*t),
                            pitch_to_y_f(*m, roll_top, top_pitch, row_h),
                        )
                    })
                    .collect();
                if pts.len() >= 2 {
                    if belongs {
                        draw_glow_polyline(tp, &pts, HUMAN_GOLD, 2.5, 76);
                    } else {
                        draw_glow_polyline(tp, &pts, HUMAN_GOLD.gamma_multiply(0.82), 1.8, 42);
                    }
                }
            }
            for (_, pts) in &check.lowered_pitch_offsets {
                for p in pts {
                    if let Some(m) = curves.final_at(p.tick as f64) {
                        let pos = Pos2::new(
                            geom.tick_to_x(p.tick as f64),
                            pitch_to_y_f(m, roll_top, top_pitch, row_h),
                        );
                        tp.circle_filled(
                            pos,
                            7.0,
                            Color32::from_rgba_unmultiplied(255, 214, 102, 42),
                        );
                        tp.circle_filled(pos, 4.6, WELL_BG);
                        tp.circle_filled(pos, 3.2, HUMAN_GOLD);
                    }
                }
            }
        }

        // 未生效手调幽灵虚线：用与有效曲线相同的 offset_value_at 求值，平滑且形状真实。
        for pin in &check.pins {
            if pin.status == PinStatus::Effective || pin.points.is_empty() {
                continue;
            }
            let Some(note) = track_notes.iter().find(|n| n.id == pin.note_id) else {
                continue;
            };
            let base_color = match pin.status {
                PinStatus::Inapplicable => CORAL,
                PinStatus::NeedsReview => SAND,
                _ => TEXT_MUTED,
            };
            let dim_k = if self.receipt.explain_anim.is_some() {
                0.45
            } else {
                1.0
            };
            let color = base_color.gamma_multiply(dim_k);
            let tpqn = self.controller.session.snapshot().timeline.tpqn.max(1);
            let beat_sec = 60.0 / self.project_bpm();
            let ghost_track =
                curve::ghost_offset_track(note, &pin.points, tpqn, self.project_bpm());
            let max_pt_tick = pin
                .points
                .iter()
                .map(|p| note.start_tick as f64 + p.offset_tick.max(0) as f64)
                .fold(note.end_tick as f64, f64::max);
            let sample_end = max_pt_tick.max(note.end_tick as f64);
            let base_at_ext = |tk: f64| {
                curves
                    .base_at(tk)
                    .or_else(|| curves.base_at(note.end_tick as f64 - 1.0))
                    .unwrap_or(note.content.pitch as f32)
            };
            let mut sample_ticks: Vec<f64> = Vec::new();
            let mut tick = note.start_tick as f64;
            while tick <= sample_end {
                sample_ticks.push(tick);
                tick += 4.0;
            }
            for p in &pin.points {
                let rt = (note.start_tick as f64 + p.offset_tick.max(0) as f64)
                    .clamp(note.start_tick as f64, sample_end);
                sample_ticks.push(rt);
            }
            sample_ticks.sort_by(|a, b| a.total_cmp(b));
            sample_ticks.dedup_by(|a, b| (*a - *b).abs() < 0.05);
            // 采样时间用 ghost_track 的全局秒域（start_sec + 相对音符秒），不再误传局部秒导致恒 0。
            let curve_pts: Vec<Pos2> = sample_ticks
                .iter()
                .map(|&tk| {
                    let t_sec = ghost_track.start_sec
                        + ((tk - note.start_tick as f64) / tpqn as f64) * beat_sec;
                    let m = base_at_ext(tk) + curve::offset_value_at(&ghost_track, t_sec);
                    Pos2::new(
                        geom.tick_to_x(tk),
                        pitch_to_y_f(m, roll_top, top_pitch, row_h),
                    )
                })
                .collect();
            draw_poly_or_dashed(tp, &curve_pts, Stroke::new(1.8, color), true);
            for p in &pin.points {
                let raw_tick = (note.start_tick as f64 + p.offset_tick as f64).min(sample_end);
                let t_sec = ghost_track.start_sec
                    + ((raw_tick - note.start_tick as f64) / tpqn as f64) * beat_sec;
                let m = base_at_ext(raw_tick) + curve::offset_value_at(&ghost_track, t_sec);
                let pos = Pos2::new(
                    geom.tick_to_x(note.start_tick as f64 + p.offset_tick as f64),
                    pitch_to_y_f(m, roll_top, top_pitch, row_h),
                );
                tp.circle_filled(pos, 4.2, WELL_BG);
                tp.circle_stroke(
                    pos,
                    3.5,
                    Stroke::new(1.5, base_color.gamma_multiply(0.85 * dim_k)),
                );
            }
            let note_right_x = geom.tick_to_x(note.end_tick as f64);
            let span = (note.end_tick - note.start_tick) as i64;
            let overflow_pts: Vec<LocalPoint> = pin
                .points
                .iter()
                .filter(|p| p.offset_tick > span)
                .copied()
                .collect();
            if !overflow_pts.is_empty() {
                let note_top_y =
                    pitch_to_y_f(note.content.pitch as f32, roll_top, top_pitch, row_h)
                        - row_h * 0.5;
                tp.line_segment(
                    [
                        Pos2::new(note_right_x, note_top_y - 4.0),
                        Pos2::new(note_right_x, note_top_y + row_h + 4.0),
                    ],
                    Stroke::new(1.5, CORAL),
                );
                let max_local = overflow_pts
                    .iter()
                    .map(|p| p.offset_tick)
                    .max()
                    .unwrap_or(span);
                let last_x = geom.tick_to_x((note.start_tick as i64 + max_local) as f64);
                let dim_y = (note_top_y - 20.0).max(roll_top + 14.0);
                let line_col = CORAL.gamma_multiply(0.95);
                // 尺寸界线 + 双箭头横线（把超出的 tick 距离明确画出来）。
                for x in [note_right_x, last_x] {
                    tp.line_segment(
                        [Pos2::new(x, dim_y - 5.0), Pos2::new(x, dim_y + 6.0)],
                        Stroke::new(1.1, line_col),
                    );
                }
                tp.line_segment(
                    [Pos2::new(note_right_x, dim_y), Pos2::new(last_x, dim_y)],
                    Stroke::new(1.3, line_col),
                );
                if last_x > note_right_x + 8.0 {
                    let ah = 4.5;
                    tp.add(Shape::convex_polygon(
                        vec![
                            Pos2::new(note_right_x, dim_y),
                            Pos2::new(note_right_x + ah, dim_y - 2.6),
                            Pos2::new(note_right_x + ah, dim_y + 2.6),
                        ],
                        line_col,
                        Stroke::NONE,
                    ));
                    tp.add(Shape::convex_polygon(
                        vec![
                            Pos2::new(last_x, dim_y),
                            Pos2::new(last_x - ah, dim_y - 2.6),
                            Pos2::new(last_x - ah, dim_y + 2.6),
                        ],
                        line_col,
                        Stroke::NONE,
                    ));
                }
                let over_tick = max_local - span;
                let ms = over_tick as f64 * 60_000.0 / (self.project_bpm() * tpqn as f64);
                let label = format!("超出 {over_tick} tick（{ms:.0} ms）");
                let label_center = Pos2::new(
                    ((note_right_x + last_x) * 0.5).max(note_right_x + 52.0),
                    (dim_y - 16.0).max(roll_top + 11.0),
                );
                let tag_rect = Rect::from_center_size(label_center, Vec2::new(142.0, 20.0));
                tp.rect_filled(tag_rect, cr(4.0), CORAL_BG);
                tp.rect_stroke(
                    tag_rect,
                    cr(4.0),
                    Stroke::new(1.0, CORAL.gamma_multiply(0.8)),
                    StrokeKind::Inside,
                );
                text_center(tp, tag_rect, &label, sans_font(10.5), CORAL);
            } else if pin.status == PinStatus::NeedsReview
                && !self.receipt.explain_anim.as_ref().is_some_and(|a| {
                    self.cache
                        .receipt_plan
                        .as_ref()
                        .and_then(|p| p.items.get(a.item_index))
                        .is_some_and(|it| it.note_id == pin.note_id)
                })
                && let Some(mid) = curve_pts.get(curve_pts.len() / 2)
            {
                let tag_rect =
                    Rect::from_center_size(*mid + Vec2::new(0.0, -20.0), Vec2::new(122.0, 21.0));
                tp.rect_filled(tag_rect, cr(4.0), WELL_BG);
                tp.rect_stroke(
                    tag_rect,
                    cr(4.0),
                    Stroke::new(1.0, SAND.gamma_multiply(0.8)),
                    StrokeKind::Inside,
                );
                text_center(tp, tag_rect, "待确认 · 暂停发声", sans_font(10.5), SAND);
            }
        }
    }
    pub(super) fn paint_lyrics(
        &self,
        frame: CanvasFrame<'_>,
        sorted_notes: &[NoteView],
    ) -> HitRegions {
        let CanvasFrame {
            geom,
            tp,
            top_pitch,
            row_h,
            roll_top,
            timeline_rect,
            ..
        } = frame;
        // 歌词标签统一画在曲线之后，避免弯音盖住字；连音延续按 SVS 惯例显示短横而非重复汉字。
        for note in sorted_notes {
            let r = note_rect(note, geom, roll_top, top_pitch, row_h);
            let r_clipped = r.intersect(timeline_rect);
            if r_clipped.width() < 4.0 {
                continue;
            }
            let center_x = (r.left().max(geom.left) + r.right().min(geom.right)) * 0.5;
            let lyric_y = r.bottom() - 9.5;
            let ltp = tp.with_clip_rect(r.shrink2(Vec2::new(2.0, 1.5)));
            let (ltxt, lfont, lcol) = if note.content.melisma_flag {
                ("–".to_owned(), sans_font(15.0), TEXT_SECONDARY)
            } else {
                let s = note
                    .content
                    .lyric
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("—");
                let fs = if r.width() >= 24.0 { 15.0 } else { 11.5 };
                (s.to_owned(), lyric_font(fs), TEXT_PRIMARY)
            };
            let ltw = ltp
                .layout_no_wrap(ltxt.clone(), lfont.clone(), lcol)
                .size()
                .x;
            let lr =
                Rect::from_center_size(Pos2::new(center_x, lyric_y), Vec2::new(ltw + 7.0, 18.0));
            ltp.rect_filled(
                lr,
                cr(3.0),
                Color32::from_rgba_unmultiplied(16, 23, 36, 188),
            );
            ltp.text(
                Pos2::new(center_x, lyric_y),
                Align2::CENTER_CENTER,
                ltxt,
                lfont,
                lcol,
            );
        }

        // 前发声尾翼：严格按声母真实区间 [t0, t1] 画成主音符左侧的低半高半透明影区（不像小音符）。
        let mut pre_tips: Vec<(Rect, String)> = Vec::new();
        let pre_ipa_mode = self.panels.phoneme_ipa_mode;
        for note in sorted_notes {
            if note.content.melisma_flag {
                continue;
            }
            let r = note_rect(note, geom, roll_top, top_pitch, row_h);
            let tokens = self
                .cache
                .phoneme_cache
                .get(&note.id)
                .cloned()
                .unwrap_or_else(|| phonetics::note_tokens(note));
            let Some(spans) = self.cache.token_timing_map.get(&note.id) else {
                continue;
            };
            if spans.len() != tokens.len() {
                continue;
            }
            let mut pre_s = note.start_tick as f64;
            let mut pre_e = 0.0f64;
            let mut onset_label = String::new();
            for (i, tok) in tokens.iter().enumerate() {
                if tok.role != SegmentRole::Onset {
                    continue;
                }
                let sp = &spans[i];
                if onset_label.is_empty() {
                    onset_label = if pre_ipa_mode {
                        tok.ipa_label()
                    } else {
                        tok.pinyin_label()
                    };
                }
                pre_s = pre_s.min(sp.t0_tick);
                pre_e = pre_e.max(sp.t1_tick);
            }
            if pre_e <= pre_s + 0.5 || pre_s >= geom.right as f64 {
                continue;
            }
            let tick_to_x_local = |tk: f64| geom.tick_to_x(tk);
            let wx0 = tick_to_x_local(pre_s).max(geom.left + 1.0);
            let wx1 = tick_to_x_local(pre_e).min(geom.right - 1.0);
            if wx1 - wx0 < 4.0 {
                continue;
            }
            let cy = r.center().y;
            let half_h = (row_h * 0.21).max(3.5);
            let band = Rect::from_min_max(Pos2::new(wx0, cy - half_h), Pos2::new(wx1, cy + half_h));
            tp.rect_filled(
                band,
                cr(3.0),
                Color32::from_rgba_unmultiplied(54, 108, 148, 72),
            );
            let hp = tp.with_clip_rect(band);
            let mut hx = band.left() - band.height();
            while hx < band.right() {
                hp.line_segment(
                    [
                        Pos2::new(hx, band.bottom()),
                        Pos2::new(hx + band.height(), band.top()),
                    ],
                    Stroke::new(0.8, SKY.gamma_multiply(0.24)),
                );
                hx += 6.0;
            }
            dashed_polyline(
                tp,
                &[
                    band.left_top(),
                    band.right_top(),
                    band.right_bottom(),
                    band.left_bottom(),
                ],
                true,
                Stroke::new(1.0, SKY.gamma_multiply(0.55)),
                3.0,
                2.5,
            );
            if band.width() >= 44.0 {
                text_center(
                    tp,
                    band,
                    &onset_label,
                    sans_font(10.0),
                    Color32::from_rgb(188, 224, 246),
                );
            }
            let tick_ms = 60_000.0 / (self.project_bpm() * 480.0);
            let pre_ms = (pre_e - pre_s) * tick_ms;
            let lead_ms = (note.start_tick as f64 - pre_s).max(0.0) * tick_ms;
            pre_tips.push((
                band.expand(3.0),
                format!("前发声「{onset_label}」时长约 {pre_ms:.0} ms，起点提前约 {lead_ms:.0} ms（拍点前唱）"),
            ));
        }

        pre_tips
    }
    pub(super) fn paint_explanation(&self, frame: CanvasFrame<'_>, ui: &egui::Ui) {
        let CanvasFrame {
            rect,
            geom,
            tp,
            top_pitch,
            row_h,
            roll_top,
            track_notes,
            ..
        } = frame;
        // 解释动画与音符高亮：同一 1.2s 生命周期，进度与 alpha 全部来自 explain_phase。
        let now_sec = self.now_seconds(ui.ctx());
        if let Some((hl_id, started_at)) = self.receipt.highlight_note.clone() {
            let (prog, alpha) = crate::explain_phase(now_sec - started_at);
            if alpha > 0.005
                && let Some(note) = track_notes.iter().find(|n| n.id == hl_id)
            {
                let r = note_rect(note, geom, roll_top, top_pitch, row_h).expand(2.5 + prog * 3.0);
                tp.rect_stroke(
                    r,
                    cr(5.0),
                    Stroke::new(1.8, HUMAN_GOLD.gamma_multiply(alpha * 0.9)),
                    StrokeKind::Outside,
                );
            }
        }

        if let Some(anim) = self.receipt.explain_anim.as_ref()
            && let Some(plan) = self.cache.receipt_plan.as_ref()
            && let Some(item) = plan.items.get(anim.item_index)
            && item.action == parhelion_app::RepatchAction::Redirect
            && let Some(note) = track_notes.iter().find(|n| n.id == item.note_id)
            && let Some(a) = item.duration_after.as_ref()
        {
            let (eased, alpha) = crate::explain_phase(now_sec - anim.started_at);
            if alpha > 0.005 {
                let tokens = self
                    .cache
                    .phoneme_cache
                    .get(&note.id)
                    .cloned()
                    .unwrap_or_else(|| phonetics::note_tokens(note));
                let span_pair = self
                    .cache
                    .token_timing_map
                    .get(&note.id)
                    .and_then(|ts| ts.iter().find(|t| t.index == a.index))
                    .map(|t| (t.t0_tick, t.t1_tick))
                    .or_else(|| {
                        phonetics::segment_tick_ranges_with_weights(
                            note.start_tick,
                            note.end_tick,
                            &tokens,
                            Some(&[(a.index, a.duration_tick)]),
                            self.cache.token_dur_map.get(&note.id).map(Vec::as_slice),
                        )
                        .get(a.index as usize)
                        .map(|(s, e)| (*s as f64, *e as f64))
                    });
                if let Some((seg_s, seg_e)) = span_pair
                    && seg_e > seg_s
                {
                    let r = note_rect(note, geom, roll_top, top_pitch, row_h);
                    let xs0 = geom.tick_to_x(seg_s);
                    let xs1 = geom.tick_to_x(seg_e);
                    let seg_rect = Rect::from_min_max(
                        Pos2::new(xs0, r.top()),
                        Pos2::new(xs1.max(xs0 + 4.0), r.bottom()),
                    );
                    tp.rect_filled(seg_rect, cr(2.0), HUMAN_GOLD.gamma_multiply(alpha * 0.16));
                    tp.rect_stroke(
                        seg_rect,
                        cr(2.0),
                        Stroke::new(1.4, HUMAN_GOLD.gamma_multiply(alpha * 0.85)),
                        StrokeKind::Inside,
                    );

                    let from_x = (r.right() - 6.0).min(geom.right - 6.0);
                    let to_x = ((xs0 + xs1) * 0.5).clamp(geom.left + 6.0, geom.right - 6.0);
                    let tag_y = (r.top() - 28.0).max(rect.top() + 12.0);
                    let base_y = tag_y + 12.0;
                    let target_y = (r.top() + r.bottom()) * 0.5 - 4.0;
                    let pos_at = |u: f32| {
                        Pos2::new(
                            from_x + (to_x - from_x) * u,
                            base_y + (target_y - base_y) * u - (4.0 * u * (1.0 - u)) * 24.0,
                        )
                    };
                    let steps = ((eased * 24.0).round() as usize).max(1);
                    let mut trail = Vec::with_capacity(steps + 1);
                    for k in 0..=steps {
                        trail.push(pos_at(eased * k as f32 / steps as f32));
                    }
                    tp.add(Shape::line(
                        trail,
                        Stroke::new(1.8, HUMAN_GOLD.gamma_multiply(alpha * 0.85)),
                    ));
                    let pos = pos_at(eased);
                    tp.circle_filled(pos, 4.0, HUMAN_GOLD.gamma_multiply(alpha));

                    let (phon_label, is_pre) = tokens
                        .get(a.index as usize)
                        .map(|t| {
                            let lbl = if self.panels.phoneme_ipa_mode {
                                t.ipa_label()
                            } else {
                                t.pinyin_label()
                            };
                            (lbl, t.role == SegmentRole::Onset)
                        })
                        .unwrap_or_else(|| (format!("#{}", a.index), false));
                    let ms = a.duration_tick as f64 * 60_000.0 / (self.project_bpm() * 480.0);
                    let tag_text = if is_pre {
                        format!("前发声 {phon_label} · 目标 {ms:.0} ms")
                    } else {
                        format!("{phon_label} · 目标 {ms:.0} ms")
                    };
                    let tag_rect = Rect::from_center_size(
                        Pos2::new(
                            pos.x
                                .clamp(geom.left + 70.0, (geom.right - 70.0).max(geom.left + 70.0)),
                            tag_y,
                        ),
                        Vec2::new(136.0, 21.0),
                    );
                    tp.rect_filled(tag_rect, cr(4.0), ELEVATED_BG.gamma_multiply(alpha));
                    tp.rect_stroke(
                        tag_rect,
                        cr(4.0),
                        Stroke::new(1.0, HUMAN_GOLD_DIM.gamma_multiply(alpha)),
                        StrokeKind::Inside,
                    );
                    text_center(
                        tp,
                        tag_rect,
                        &tag_text,
                        sans_font(10.5),
                        TEXT_PRIMARY.gamma_multiply(alpha),
                    );
                }
            }
        }
    }
    pub(super) fn paint_guides(
        &self,
        frame: CanvasFrame<'_>,
        hover_pos: Option<Pos2>,
        hit_list: &HitRegions,
    ) {
        let CanvasFrame {
            rect,
            geom,
            tp,
            timeline_rect,
            track_notes,
            ph_tick,
            ..
        } = frame;
        if self.preview_node.is_none()
            && self.panels.tool == ToolMode::Split
            && let Some(pos) = hover_pos.filter(|p| timeline_rect.contains(*p))
            && let Some((_, id)) = hit_list.iter().rev().find(|(r, _)| r.contains(pos))
            && let Some(note) = track_notes.iter().find(|n| &n.id == id)
        {
            let raw_t = geom
                .x_to_tick(pos.x)
                .clamp(note.start_tick as f64 + 1.0, note.end_tick as f64 - 1.0);
            let snap_tick = ((raw_t / self.view.snap as f64).round() * self.view.snap as f64)
                .clamp(note.start_tick as f64 + 12.0, note.end_tick as f64 - 12.0);
            let x = geom.tick_to_x(snap_tick).round();
            tp.line_segment(
                [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                Stroke::new(2.0, HUMAN_GOLD),
            );
            let label = format!("点击在 {} tick 拆分", snap_tick.round() as u64);
            let tag = Rect::from_center_size(
                Pos2::new(x + 76.0, rect.top() + 20.0),
                Vec2::new(160.0, 22.0),
            );
            tp.rect_filled(tag, cr(3.0), WELL_BG);
            tp.rect_stroke(
                tag,
                cr(3.0),
                Stroke::new(1.0, HUMAN_GOLD_DIM),
                StrokeKind::Inside,
            );
            text_center(tp, tag, &label, sans_font(11.0), HUMAN_GOLD);
        }

        // 播放头总线（覆盖曲线之上，深衬边 + 象牙白芯，0ms 跟随）
        let play_x = geom
            .tick_to_x(ph_tick.unwrap_or(self.playback.cursor_tick as f64))
            .round();
        if play_x >= geom.left && play_x <= geom.right {
            tp.line_segment(
                [
                    Pos2::new(play_x, rect.top()),
                    Pos2::new(play_x, rect.bottom()),
                ],
                Stroke::new(6.0, Color32::from_rgba_unmultiplied(120, 200, 255, 28)),
            );
            tp.line_segment(
                [
                    Pos2::new(play_x, rect.top()),
                    Pos2::new(play_x, rect.bottom()),
                ],
                Stroke::new(1.6, PLAYHEAD),
            );
        }
    }
}
