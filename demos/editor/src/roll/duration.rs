use super::*;

impl Editor {
    pub fn duration_row_layout(body: Rect) -> (Rect, Rect, Rect) {
        let lyric = Rect::from_min_max(
            Pos2::new(body.left(), body.top() + 1.0),
            Pos2::new(body.right(), body.top() + 21.0),
        );
        // 前发声行分上下两带：上方横条（中心 body.top()+33，条高 11px），下方独立标签带（中心 body.top()+50.5）。
        let pre = Rect::from_min_max(
            Pos2::new(body.left(), body.top() + 23.0),
            Pos2::new(body.right(), body.top() + 60.0),
        );
        let main_blocks = Rect::from_min_max(
            Pos2::new(body.left(), body.top() + 64.0),
            Pos2::new(body.right(), body.bottom() - 32.0),
        );
        (lyric, pre, main_blocks)
    }

    pub(super) fn draw_duration_lane(
        &mut self,
        ui: &mut egui::Ui,
        body: Rect,
        geom: &TimelineGeom,
        ctx: &egui::Context,
        notes: &[NoteView],
        check: &parhelion_app::PinCheckReport,
    ) {
        self.ui_hit_rects
            .insert("duration_lane_body".to_owned(), body);
        let painter = ui.painter().clone();
        let dp = painter.with_clip_rect(Rect::from_min_max(
            Pos2::new(geom.left, body.top()),
            Pos2::new(geom.right, body.bottom()),
        ));
        let (lyric_row, pre_row, main_row) = Self::duration_row_layout(body);

        let gutter = Rect::from_min_max(
            Pos2::new(body.left(), body.top()),
            Pos2::new(geom.left, body.bottom()),
        );
        painter.rect_filled(gutter, 0.0, WELL_BG);
        for (lbl, cy) in [
            ("歌词", lyric_row.center().y),
            ("前发声", body.top() + 33.0),
            ("音素", main_row.center().y),
        ] {
            painter.text(
                Pos2::new(geom.left - 6.0, cy),
                Align2::RIGHT_CENTER,
                lbl,
                sans_font(10.0),
                if lbl == "前发声" { SKY } else { TEXT_MUTED },
            );
        }

        let tick_start = geom.x_to_tick(geom.left).floor() as i64;
        let tick_end = geom.x_to_tick(geom.right).ceil() as i64;
        let b0 = (tick_start.max(0) / 480) * 480;
        for t in (b0..=tick_end.max(0)).step_by(480usize) {
            let x = geom.tick_to_x(t as f64).round();
            dp.line_segment(
                [Pos2::new(x, body.top()), Pos2::new(x, body.bottom())],
                Stroke::new(
                    1.0,
                    if t % 1920 == 0 {
                        GRID_BAR.gamma_multiply(0.8)
                    } else {
                        GRID_BEAT.gamma_multiply(0.55)
                    },
                ),
            );
        }

        let mut boundary_hits: Vec<BoundaryHit> = Vec::new();
        let mut all_callouts: Vec<(f32, String, Color32)> = Vec::new();
        let tick_ms = 60_000.0 / (self.project_bpm() * 480.0);
        let ipa_mode = self.panels.phoneme_ipa_mode;

        struct LaneBlock {
            note_id: String,
            index: usize,
            role: SegmentRole,
            ipa_text: String,
            py_text: String,
            s_tick: f64,
            e_tick: f64,
            note_start_tick: i64,
            min_dur_tick: i64,
            max_dur_tick: i64,
            in_pre_row: bool,
            pinned_eff: bool,
            pin_pending: bool,
            is_inapplicable: bool,
            pin_dur_tick: Option<i64>,
        }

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

            // 歌词行：音符本身区间细底条 + 歌词 + 状态圆点（不挤文字）。
            let note_bar = Rect::from_min_max(
                Pos2::new(x0.max(geom.left), lyric_row.bottom() - 3.0),
                Pos2::new(x1.min(geom.right), lyric_row.bottom() - 0.5),
            );
            if note_bar.width() > 1.0 {
                dp.rect_filled(note_bar, 0.0, SKY.gamma_multiply(0.24));
            }
            let lc_left = x0.max(geom.left) + 4.0;
            let lc_right = (x1.min(geom.right) - 4.0).max(lc_left + 6.0);
            let dot_col = duration_pin.as_ref().map(|p| match p.status {
                PinStatus::Effective => HUMAN_GOLD,
                PinStatus::NeedsReview => SAND,
                _ => CORAL,
            });
            let dot_reserve = if dot_col.is_some() { 12.0 } else { 0.0 };
            if lc_right - lc_left > 8.0 {
                let ltext = if note.content.melisma_flag {
                    "–".to_owned()
                } else {
                    note.content.lyric.as_deref().unwrap_or("—").to_owned()
                };
                dp.with_clip_rect(Rect::from_min_max(
                    Pos2::new(lc_left, lyric_row.top()),
                    Pos2::new(
                        (lc_right - dot_reserve).max(lc_left + 8.0),
                        lyric_row.bottom(),
                    ),
                ))
                .text(
                    Pos2::new(lc_left, lyric_row.center().y - 0.5),
                    Align2::LEFT_CENTER,
                    ltext,
                    lyric_font(12.0),
                    TEXT_SECONDARY,
                );
            }
            if let Some(sc) = dot_col {
                dp.circle_filled(
                    Pos2::new(lc_right - 5.0, lyric_row.center().y - 0.5),
                    3.0,
                    sc,
                );
            }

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
                        (span / 3).max(12),
                        (span * 4).max(span + 16),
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

        // 字首拍点虚线先画（置于横条与标签背板之下，绝不穿过文字）：位置与标尺音符起点精确一致。
        for x0 in &note_beat_xs {
            dashed_line(
                &dp,
                Pos2::new(x0.round(), pre_row.top()),
                Pos2::new(x0.round(), main_row.bottom() + 1.0),
                Stroke::new(1.2, Color32::from_rgba_unmultiplied(230, 236, 248, 115)),
                4.0,
                3.5,
            );
            dp.add(Shape::convex_polygon(
                vec![
                    Pos2::new(x0.round() - 3.2, pre_row.top() + 0.5),
                    Pos2::new(x0.round() + 3.2, pre_row.top() + 0.5),
                    Pos2::new(x0.round(), pre_row.top() + 4.2),
                ],
                Color32::from_rgba_unmultiplied(230, 236, 248, 185),
                Stroke::NONE,
            ));
        }

        // 前发声行三段顺序：① 拍点线 → ② 全部横条/左缘短竖手柄/目标底纹 → ③ 独立标签带内保序标签 + 引线。
        // 标签带与横条 y 区间完全分离，标签永不压条、不被后画的条盖住，也不会串到邻字黄条旁。
        let cy_bar = body.top() + 33.0;
        let label_y = body.top() + 50.5;
        let mut pre_vis: Vec<(usize, f32, f32)> = Vec::new();
        for (blk_idx, blk) in blocks.iter().enumerate() {
            if !blk.in_pre_row {
                continue;
            }
            let bx0_raw = geom.tick_to_x(blk.s_tick);
            let bx1_raw = geom.tick_to_x(blk.e_tick);
            if bx1_raw < geom.left || bx0_raw > geom.right {
                continue;
            }
            let bx0 = bx0_raw.max(geom.left + 1.0);
            let bx1 = (bx1_raw.round() - 0.5).max(bx0 + 5.0).min(geom.right - 0.5);
            let rect =
                Rect::from_min_max(Pos2::new(bx0, cy_bar - 5.5), Pos2::new(bx1, cy_bar + 5.5));
            pre_vis.push((blk_idx, bx0_raw, bx1_raw));
            let (fill_c, border_c) = if blk.pinned_eff {
                (Color32::from_rgb(74, 59, 28), HUMAN_GOLD)
            } else if blk.pin_pending && blk.is_inapplicable {
                (Color32::from_rgb(56, 32, 34), CORAL)
            } else if blk.pin_pending {
                (Color32::from_rgb(58, 48, 30), SAND)
            } else {
                (Color32::from_rgb(30, 62, 86), SKY.gamma_multiply(0.85))
            };
            dp.rect_filled(rect, cr(4.0), fill_c);
            if blk.pin_pending {
                dashed_polyline(
                    &dp,
                    &[
                        rect.left_top(),
                        rect.right_top(),
                        rect.right_bottom(),
                        rect.left_bottom(),
                    ],
                    true,
                    Stroke::new(1.2, border_c),
                    4.0,
                    3.0,
                );
            } else {
                dp.rect_stroke(
                    rect,
                    cr(4.0),
                    Stroke::new(1.1, border_c),
                    StrokeKind::Inside,
                );
            }
            // 左缘 2.4px 短竖手柄（不再用圆点，窄条不堆叠）。
            let hx = bx0_raw.clamp(geom.left + 1.2, geom.right - 1.2);
            dp.rect_filled(
                Rect::from_center_size(Pos2::new(hx, cy_bar), Vec2::new(2.4, 11.0)),
                cr(1.0),
                border_c,
            );

            if blk.pin_pending
                && let Some(pdur) = blk.pin_dur_tick
            {
                let target_a_tick = blk.e_tick - pdur as f64;
                let gx = geom.tick_to_x(target_a_tick);
                let zx0 = gx.min(bx0_raw);
                let zx1 = gx.max(bx0_raw);
                if zx1 > zx0 {
                    dp.rect_filled(
                        Rect::from_min_max(
                            Pos2::new(zx0, cy_bar - 5.5),
                            Pos2::new(zx1, cy_bar + 5.5),
                        ),
                        0.0,
                        SAND.gamma_multiply(0.14),
                    );
                }
                dashed_line(
                    &dp,
                    Pos2::new(gx, cy_bar - 6.5),
                    Pos2::new(gx, cy_bar + 6.5),
                    Stroke::new(1.3, SAND),
                    3.0,
                    2.5,
                );
            }

            if self.preview_node.is_none() {
                let min_d = blk.min_dur_tick.clamp(12, 7600);
                let max_d = blk.max_dur_tick.clamp(min_d, 7680);
                let cur_d = (blk.e_tick - blk.s_tick).round() as i64;
                boundary_hits.push(BoundaryHit {
                    x: bx0_raw,
                    y: cy_bar,
                    note_id: blk.note_id.clone(),
                    index: blk.index as u64,
                    fixed_abs_tick: blk.e_tick,
                    drag_left_edge: true,
                    duration_tick: cur_d.clamp(min_d, max_d),
                    min_dur_tick: min_d,
                    max_dur_tick: max_d,
                });
            }
            self.ui_hit_rects.insert(
                format!("pre_handle_{}_{}", blk.note_id, blk.index),
                Rect::from_center_size(Pos2::new(hx, cy_bar), Vec2::new(14.0, 15.0)),
            );
        }

        // 标签带内按 s_tick 顺序排版：默认居中于自己的条，冲突时最小右移并始终画引线连回自己的条。
        // 绝不丢标签、绝不向右盲扫造成串字。
        let mut last_right = geom.left - 10.0;
        for (bi, bx0_raw, bx1_raw) in &pre_vis {
            let blk = &blocks[*bi];
            let cx = (bx0_raw + bx1_raw) * 0.5;
            let cur_ms = (blk.e_tick - blk.s_tick) * tick_ms;
            let label = if ipa_mode {
                blk.ipa_text.clone()
            } else {
                blk.py_text.clone()
            };
            let (txt_full, txt_compact, txt_col) = if blk.pin_pending
                && let Some(pdur) = blk.pin_dur_tick
            {
                let pms = pdur as f64 * tick_ms;
                (
                    format!("{label} {cur_ms:.0}→{pms:.0} ms"),
                    format!("{label} {cur_ms:.0}→{pms:.0}"),
                    SAND,
                )
            } else {
                (
                    format!("{label} {cur_ms:.0} ms"),
                    format!("{label} {cur_ms:.0}"),
                    if blk.pinned_eff {
                        HUMAN_GOLD
                    } else {
                        TEXT_PRIMARY
                    },
                )
            };
            let font = sans_font(10.0);
            let full_tw = dp
                .layout_no_wrap(txt_full.clone(), font.clone(), txt_col)
                .size()
                .x;
            let mut txt = txt_full;
            let mut tw = full_tw;
            let min_left = geom.left + 2.0;
            let place = |w: f32, last_r: f32| {
                let ideal = cx - w * 0.5;
                let hi = (geom.right - w - 2.0).max(min_left);
                ideal.max(last_r + 5.0).clamp(min_left, hi)
            };
            let mut left = place(tw, last_right);
            if left - (cx - tw * 0.5) > 36.0 {
                let compact_tw = dp
                    .layout_no_wrap(txt_compact.clone(), font.clone(), txt_col)
                    .size()
                    .x;
                let compact_left = place(compact_tw, last_right);
                if compact_left - (cx - compact_tw * 0.5) < left - (cx - tw * 0.5) {
                    txt = txt_compact;
                    tw = compact_tw;
                    left = compact_left;
                }
            }
            if left + tw > geom.right - 2.0 {
                left = (geom.right - tw - 2.0).max(min_left);
            }
            let anchor_x = cx.clamp(left + 4.0, (left + tw - 4.0).max(left + 4.0));
            let chip = Rect::from_center_size(
                Pos2::new(left + tw * 0.5, label_y),
                Vec2::new(tw + 6.0, 14.0),
            );
            dp.line_segment(
                [
                    Pos2::new(cx, cy_bar + 5.5),
                    Pos2::new(anchor_x, chip.top() + 0.5),
                ],
                Stroke::new(0.95, txt_col.gamma_multiply(0.72)),
            );
            dp.rect_filled(
                chip,
                cr(3.0),
                Color32::from_rgba_unmultiplied(18, 26, 38, 232),
            );
            dp.text(
                Pos2::new(left + 3.0, label_y),
                Align2::LEFT_CENTER,
                &txt,
                font,
                txt_col,
            );
            last_right = (left + tw + 6.0).max(last_right);
        }

        // 第二遍画音素主块行（韵母与韵尾，不与前发声声母挤一行）。
        for blk in &blocks {
            if blk.in_pre_row {
                continue;
            }
            let bx0_raw = geom.tick_to_x(blk.s_tick);
            let bx1_raw = geom.tick_to_x(blk.e_tick);
            if bx1_raw < geom.left || bx0_raw > geom.right {
                continue;
            }
            let bx0 = bx0_raw.round() + 0.75;
            let bx1 = (bx1_raw.round() - 0.75).max(bx0 + 2.0);
            let rect = Rect::from_min_max(
                Pos2::new(bx0, main_row.top()),
                Pos2::new(bx1.max(bx0 + 2.0).min(geom.right), main_row.bottom()),
            );
            let (base_fill, border_col, border_w, label_col, role_strip) = if blk.pinned_eff {
                (
                    Color32::from_rgb(74, 59, 28),
                    HUMAN_GOLD,
                    1.5,
                    HUMAN_GOLD,
                    HUMAN_GOLD,
                )
            } else if blk.pin_pending && blk.is_inapplicable {
                (Color32::from_rgb(56, 32, 34), CORAL, 1.4, CORAL, CORAL)
            } else if blk.pin_pending {
                (Color32::from_rgb(54, 47, 34), SAND, 1.4, SAND, SAND)
            } else {
                match blk.role {
                    SegmentRole::Nucleus => (
                        Color32::from_rgb(48, 68, 100),
                        BORDER_CONTROL.gamma_multiply(0.85),
                        1.0,
                        TEXT_PRIMARY,
                        Color32::from_rgb(112, 158, 214),
                    ),
                    _ => (
                        Color32::from_rgb(36, 44, 60),
                        BORDER_CONTROL.gamma_multiply(0.65),
                        1.0,
                        TEXT_SECONDARY,
                        Color32::from_rgb(126, 138, 162),
                    ),
                }
            };
            dp.rect_filled(rect, cr(3.0), base_fill);
            // Nucleus 块左端早于字首拍点的部分（onglide/voice_lag 拍前过渡）铺浅青色层，与图例一致。
            if blk.role == SegmentRole::Nucleus && blk.s_tick < blk.note_start_tick as f64 {
                let nx = geom
                    .tick_to_x(blk.note_start_tick as f64)
                    .min(rect.right() - 1.0);
                if nx > rect.left() + 0.5 {
                    dp.rect_filled(
                        Rect::from_min_max(
                            Pos2::new(rect.left() + 0.5, rect.top() + 1.0),
                            Pos2::new(nx, rect.bottom() - 1.0),
                        ),
                        0.0,
                        Color32::from_rgba_unmultiplied(140, 205, 245, 28),
                    );
                }
            }
            dp.rect_filled(
                Rect::from_min_max(
                    Pos2::new(rect.left() + 3.0, rect.top()),
                    Pos2::new(
                        (rect.right() - 3.0).max(rect.left() + 3.0),
                        rect.top() + 3.0,
                    ),
                ),
                0.0,
                role_strip,
            );
            if blk.pin_pending {
                dashed_polyline(
                    &dp,
                    &[
                        rect.left_top(),
                        rect.right_top(),
                        rect.right_bottom(),
                        rect.left_bottom(),
                    ],
                    true,
                    Stroke::new(1.3, border_col),
                    4.0,
                    3.0,
                );
            } else {
                dp.rect_stroke(
                    rect,
                    cr(3.0),
                    Stroke::new(border_w, border_col),
                    StrokeKind::Inside,
                );
            }

            let cur_ms = (blk.e_tick - blk.s_tick) * tick_ms;
            let label = if ipa_mode {
                blk.ipa_text.clone()
            } else {
                blk.py_text.clone()
            };
            let ms_text = if blk.pin_pending
                && let Some(pdur) = blk.pin_dur_tick
            {
                let pms = pdur as f64 * tick_ms;
                if rect.width() >= 62.0 {
                    format!("{cur_ms:.0}→{pms:.0}ms")
                } else {
                    format!("{pms:.0}ms")
                }
            } else {
                format!("{cur_ms:.0} ms")
            };
            let label_font = sans_font(13.0);
            let label_w = dp
                .layout_no_wrap(label.clone(), label_font.clone(), label_col)
                .size()
                .x;
            // 标签与 ms 按块在视口内的可见段居中与判断宽度：靠边被裁一半的块不会把字切残成别的字母。
            let vis_l = rect.left().max(geom.left);
            let vis_r = rect.right().min(geom.right);
            let vis_w = vis_r - vis_l;
            let label_cx = (vis_l + vis_r) * 0.5;
            let co_cx = label_cx.clamp(geom.left + 4.0, (geom.right - 4.0).max(geom.left + 4.0));
            if vis_w >= label_w + 6.0 {
                let cp = dp.with_clip_rect(Rect::from_min_max(
                    Pos2::new(vis_l + 1.0, rect.top() + 2.0),
                    Pos2::new((vis_r - 1.0).max(vis_l + 2.0), rect.bottom() - 2.0),
                ));
                cp.text(
                    Pos2::new(label_cx, rect.center().y - 10.0),
                    Align2::CENTER_CENTER,
                    &label,
                    label_font,
                    label_col,
                );
                let ms_col = if blk.pinned_eff {
                    HUMAN_GOLD
                } else if blk.pin_pending {
                    SAND
                } else {
                    TEXT_MUTED
                };
                let ms_w = cp
                    .layout_no_wrap(ms_text.clone(), mono_font(10.0), ms_col)
                    .size()
                    .x;
                if vis_w >= ms_w + 5.0 {
                    cp.text(
                        Pos2::new(label_cx, rect.center().y + 12.0),
                        Align2::CENTER_CENTER,
                        &ms_text,
                        mono_font(10.0),
                        ms_col,
                    );
                } else {
                    // 可见段放得下名字但放不下 ms 时，ms 带名字走块外引线，不能凭空消失或切半。
                    all_callouts.push((co_cx, format!("{label} {ms_text}"), ms_col));
                }
            } else {
                let cx = co_cx;
                let co_ms = if blk.pin_pending
                    && let Some(pdur) = blk.pin_dur_tick
                {
                    format!("{label}→{:.0}ms", pdur as f64 * tick_ms)
                } else {
                    format!("{label} {cur_ms:.0} ms")
                };
                all_callouts.push((cx, co_ms, if blk.pin_pending { SAND } else { label_col }));
            }

            if blk.pin_pending
                && let Some(pdur) = blk.pin_dur_tick
            {
                let target_b_tick = blk.s_tick + pdur as f64;
                let gx = geom.tick_to_x(target_b_tick);
                let ghost_col = if blk.is_inapplicable { CORAL } else { SAND };
                dashed_line(
                    &dp,
                    Pos2::new(gx, main_row.top() - 2.0),
                    Pos2::new(gx, main_row.bottom() + 2.0),
                    Stroke::new(1.4, ghost_col),
                    3.5,
                    3.0,
                );
            }

            if self.preview_node.is_none() {
                let hx = geom.tick_to_x(blk.e_tick);
                if !boundary_hits
                    .iter()
                    .any(|h| (h.x - hx).abs() < 1.0 && (h.y - main_row.center().y).abs() < 2.0)
                {
                    let min_d = blk.min_dur_tick.clamp(12, 7600);
                    let max_d = blk.max_dur_tick.clamp(min_d, 7680);
                    let cur_d = (blk.e_tick - blk.s_tick).round() as i64;
                    boundary_hits.push(BoundaryHit {
                        x: hx,
                        y: main_row.center().y,
                        note_id: blk.note_id.clone(),
                        index: blk.index as u64,
                        fixed_abs_tick: blk.s_tick,
                        drag_left_edge: false,
                        duration_tick: cur_d.clamp(min_d, max_d),
                        min_dur_tick: min_d,
                        max_dur_tick: max_d,
                    });
                    let grip_c = if blk.pinned_eff {
                        HUMAN_GOLD
                    } else if blk.pin_pending {
                        SAND
                    } else {
                        BORDER_CONTROL
                    };
                    dp.rect_filled(
                        Rect::from_center_size(
                            Pos2::new(hx, main_row.center().y),
                            Vec2::new(2.2, 16.0),
                        ),
                        cr(1.0),
                        grip_c.gamma_multiply(0.85),
                    );
                }
            }
        }

        // 窄韵尾引线标签：绝大多数只占一行、直落到块正下方。
        all_callouts.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut row_last_right = [-1e9f32; 2];
        for (cx, text, col) in &all_callouts {
            let font = sans_font(10.5);
            let tw = dp.layout_no_wrap(text.clone(), font.clone(), *col).size().x;
            let mut best_row = 0usize;
            let mut best_left = 0.0f32;
            let mut best_cost = f32::INFINITY;
            for (row, last_r) in row_last_right.iter().enumerate() {
                let left = (cx - tw * 0.5)
                    .max(*last_r + 6.0)
                    .max(geom.left + 2.0)
                    .min((geom.right - tw - 2.0).max(geom.left + 2.0));
                let cost = (left - (cx - tw * 0.5)).abs() + (row as f32) * 30.0;
                if left + tw <= geom.right - 1.0 && cost < best_cost {
                    best_cost = cost;
                    best_row = row;
                    best_left = left;
                }
            }
            if !best_cost.is_finite() {
                best_left = row_last_right[0].max(geom.left + 2.0);
            }
            let left_x = best_left;
            let ty = main_row.bottom() + 10.5 + (best_row as f32) * 14.5;
            let anchor_x = (left_x + tw * 0.5).clamp(left_x + 2.0, left_x + tw - 2.0);
            dp.line_segment(
                [
                    Pos2::new(*cx, main_row.bottom() + 0.5),
                    Pos2::new(anchor_x, ty - 5.0),
                ],
                Stroke::new(0.9, col.gamma_multiply(0.65)),
            );
            dp.text(Pos2::new(left_x, ty), Align2::LEFT_CENTER, text, font, *col);
            row_last_right[best_row] = left_x + tw;
        }

        self.handle_duration_drag(ui, body, geom, notes, &boundary_hits, ctx);
    }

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
                    let lo = drag.min_dur_tick.max(12);
                    let hi = drag.max_dur_tick.max(lo);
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
