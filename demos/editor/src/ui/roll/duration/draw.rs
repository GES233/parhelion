use super::*;

impl Editor {
    pub(super) fn draw_duration_lyric_rows(
        &self,
        dp: &egui::Painter,
        notes: &[NoteView],
        check: &parhelion_app::PinCheckReport,
        geom: &TimelineGeom,
        lyric_row: Rect,
    ) {
        for note in notes {
            let x0 = geom.tick_to_x(note.start_tick as f64);
            let x1 = geom.tick_to_x(note.end_tick as f64);
            if x1 < geom.left || x0 > geom.right {
                continue;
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
                let ltext = note_lyric_text(note);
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
        }
    }

    pub(super) fn draw_duration_beat_ticks(
        &self,
        dp: &egui::Painter,
        note_beat_xs: &[f32],
        pre_row: Rect,
        main_row: Rect,
    ) {
        // 字首拍点虚线先画（置于横条与标签背板之下，绝不穿过文字）：位置与标尺音符起点精确一致。
        for x0 in note_beat_xs {
            dashed_line(
                dp,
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
    }

    pub(super) fn draw_duration_pre_bars(
        &mut self,
        dp: &egui::Painter,
        body: Rect,
        geom: &TimelineGeom,
        blocks: &[LaneBlock],
        boundary_hits: &mut Vec<BoundaryHit>,
    ) -> Vec<(usize, f32, f32)> {
        // 前发声行三段顺序：① 拍点线 → ② 全部横条/左缘短竖手柄/目标底纹 → ③ 独立标签带内保序标签 + 引线。
        // 标签带与横条 y 区间完全分离，标签永不压条、不被后画的条盖住，也不会串到邻字黄条旁。
        let cy_bar = body.top() + 33.0;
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
                    dp,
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
                    dp,
                    Pos2::new(gx, cy_bar - 6.5),
                    Pos2::new(gx, cy_bar + 6.5),
                    Stroke::new(1.3, SAND),
                    3.0,
                    2.5,
                );
            }

            if self.preview_node.is_none() {
                let (min_d, max_d) = crate::pipeline::token_duration_limits_ticks(
                    blk.min_dur_tick,
                    blk.max_dur_tick,
                );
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
        pre_vis
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_duration_pre_labels(
        &self,
        dp: &egui::Painter,
        body: Rect,
        geom: &TimelineGeom,
        blocks: &[LaneBlock],
        pre_vis: &[(usize, f32, f32)],
        tick_ms: f64,
        ipa_mode: bool,
    ) {
        let cy_bar = body.top() + 33.0;
        let label_y = body.top() + 50.5;
        // 标签带内按 s_tick 顺序排版：默认居中于自己的条，冲突时最小右移并始终画引线连回自己的条。
        // 绝不丢标签、绝不向右盲扫造成串字。
        let mut last_right = geom.left - 10.0;
        for (bi, bx0_raw, bx1_raw) in pre_vis {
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
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_duration_main_blocks(
        &self,
        dp: &egui::Painter,
        geom: &TimelineGeom,
        main_row: Rect,
        blocks: &[LaneBlock],
        tick_ms: f64,
        ipa_mode: bool,
        boundary_hits: &mut Vec<BoundaryHit>,
        all_callouts: &mut Vec<(f32, String, Color32)>,
    ) {
        // 第二遍画音素主块行（韵母与韵尾，不与前发声声母挤一行）。
        for blk in blocks {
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
                    dp,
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
                    dp,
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
                    let (min_d, max_d) = crate::pipeline::token_duration_limits_ticks(
                        blk.min_dur_tick,
                        blk.max_dur_tick,
                    );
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
    }

    pub(super) fn draw_duration_callouts(
        dp: &egui::Painter,
        geom: &TimelineGeom,
        main_row: Rect,
        all_callouts: &mut [(f32, String, Color32)],
    ) {
        // 窄韵尾引线标签：绝大多数只占一行、直落到块正下方。
        all_callouts.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut row_last_right = [-1e9f32; 2];
        for (cx, text, col) in all_callouts.iter() {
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
    }
}
