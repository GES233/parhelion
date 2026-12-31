use super::*;

impl Editor {
    pub(super) fn draw_receipt_item(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        idx: usize,
        item: &RepatchItemView,
    ) {
        let (accent, glyph, plan_label) = match item.action {
            RepatchAction::Keep => (SKY, Glyph::Keep, "方案：保留局部参数"),
            RepatchAction::Redirect => (AMBER_ORANGE, Glyph::Redirect, "方案：重新挂到目标位置"),
            RepatchAction::Degrade => (CORAL, Glyph::Degrade, "方案：暂不生效，原样保留"),
        };
        let bg = if item.action == RepatchAction::Degrade {
            CORAL_BG
        } else {
            WELL_BG
        };
        let bpm = self.project_bpm();
        let check = self.cache.check_cache.clone().unwrap_or_default();
        let pin_view = check.pin(&item.old_patch_id).cloned();
        let frame = egui::Frame::new()
            .fill(bg)
            .stroke(Stroke::new(
                1.0,
                if item.action == RepatchAction::Degrade {
                    CORAL.gamma_multiply(0.55)
                } else {
                    BORDER_SUBTLE
                },
            ))
            .corner_radius(cr(6.0))
            .inner_margin(egui::Margin::symmetric(10, 8));

        let custom_pv = pin_view
            .as_ref()
            .filter(|p| is_custom_scalar_pin(p))
            .cloned();
        let mut toggle_clicked = false;
        let mut start_explain = false;
        let mut remove_custom_clicked = false;
        let mut target_note_id = item.note_id.clone();
        let shown = frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            let target_lyric = self
                .controller.session
                .snapshot()
                .note(&self.editing.track, &item.note_id)
                .and_then(|n| n.content.lyric.clone())
                .unwrap_or_else(|| "目标音符".to_owned());

            // 第一行：勾选框 + 手调类型与归属音符
            ui.horizontal(|ui| {
                let checked = !self.receipt.receipt_unchecked.contains(&item.old_patch_id);
                if item.action != RepatchAction::Degrade {
                    let cb_rect = Rect::from_min_size(ui.cursor().min, Vec2::new(22.0, 24.0));
                    self.ui_hit_rects.insert(format!("receipt_check_{idx}"), cb_rect);
                    toggle_clicked = draw_checkbox(
                        ui,
                        checked,
                        true,
                        "勾选后包含在本次恢复调整中（多笔一次写入，可整组撤销）",
                    );
                } else {
                    ui.allocate_exact_size(Vec2::new(22.0, 20.0), Sense::hover());
                }
                let item_channel = pin_view.as_ref().map(|p| p.channel.as_str()).unwrap_or("");
                ui.label(rich_semi(
                    format!(
                        "{} · 「{target_lyric}」",
                        self.pin_display_label(item_channel, item.kind)
                    ),
                    13.0,
                    TEXT_PRIMARY,
                ));
            });
            // 第二行：左方案（蓝/橙/红几何图标+文字），右当前状态胶囊（几何图标+状态字），一眼区分「方案 vs 现状」。
            let cur_status = pin_view.as_ref().map(|p| p.status).unwrap_or(PinStatus::NeedsReview);
            let (sglyph, scol, _slbl) = pin_status_style(cur_status);
            let full_stext = crate::ui::theme::pin_status_full_label(cur_status);
            ui.horizontal(|ui| {
                let (gr, _) = ui.allocate_exact_size(Vec2::new(18.0, 20.0), Sense::hover());
                draw_glyph(ui.painter(), gr.center(), 3.8, glyph, accent);
                ui.label(rich(plan_label, 11.5, accent));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let tw = ui.painter().layout_no_wrap(full_stext.to_owned(), sans_font(10.0), scol).size().x;
                    let (r, _) = ui.allocate_exact_size(Vec2::new(tw + 25.0, 20.0), Sense::hover());
                    ui.painter().rect_filled(r, cr(10.0), scol.gamma_multiply(0.14));
                    ui.painter().rect_stroke(r, cr(10.0), Stroke::new(1.0, scol.gamma_multiply(0.6)), StrokeKind::Inside);
                    draw_glyph(ui.painter(), Pos2::new(r.left() + 9.5, r.center().y), 2.7, sglyph, scol);
                    ui.painter().text(Pos2::new(r.left() + 17.5, r.center().y), Align2::LEFT_CENTER, full_stext, sans_font(10.0), scol);
                });
            });

            if let Some(pv) = &pin_view
                && !pv.reasons.is_empty()
            {
                let why = pv
                    .reasons
                    .iter()
                    .map(|r| reason_short_zh(r, &pv.channel))
                    .collect::<Vec<_>>()
                    .join("；");
                ui.add(egui::Label::new(rich(format!("原因：{why}"), 11.0, TEXT_SECONDARY)).wrap());
            }

            if self.panels.developer_mode {
                ui.label(rich_mono(
                    format!("patch {}… · {}", short_id(&item.old_patch_id), item.note_id),
                    9.5,
                    TEXT_MUTED,
                ));
            }

            ui.add_space(3.0);

            if let Some(pv) = &custom_pv {
                    ui.label(rich_mono(format!("通道：{}", pv.channel), 10.5, TEXT_SECONDARY));
                    ui.label(rich(
                        format!("{} 个控制点 · 字内偏移", pv.scalar_points.len()),
                        11.5,
                        TEXT_PRIMARY,
                    ));
                    match item.action {
                        RepatchAction::Keep => {
                            if !pv.scalar_points.is_empty() {
                                let mut offs: Vec<String> = pv
                                    .scalar_points
                                    .iter()
                                    .take(4)
                                    .map(|(off, _)| off.to_string())
                                    .collect();
                                if pv.scalar_points.len() > 4 {
                                    offs.push(format!("…共{}点", pv.scalar_points.len()));
                                }
                                ui.label(rich(
                                    format!("位置：{} tick", offs.join(" / ")),
                                    11.5,
                                    TEXT_PRIMARY,
                                ));
                            }
                            ui.add(egui::Label::new(rich(
                                "精确数值与字内偏移不变，随字首位置对齐。",
                                11.5,
                                TEXT_SECONDARY,
                            )).wrap());
                        }
                        RepatchAction::Redirect => {
                            ui.add(egui::Label::new(rich(
                                "按内核重定向结果改挂，字内偏移与数值不变。",
                                11.5,
                                TEXT_SECONDARY,
                            )).wrap());
                        }
                        RepatchAction::Degrade => {
                            if let Some(reason) = &item.reason {
                                ui.add(egui::Label::new(rich(
                                    reason_text_zh(reason, &pv.channel),
                                    12.0,
                                    TEXT_PRIMARY,
                                )).wrap());
                            }
                            if self.panels.developer_mode {
                                ui.label(rich_mono(
                                    format!("原始手调：{} 个点未删改", pv.scalar_points.len()),
                                    10.0,
                                    TEXT_MUTED,
                                ));
                            }
                            ui.add_space(3.0);
                            ui.add(egui::Label::new(rich(
                                "不可按比例收进，可移除该手调。",
                                11.0,
                                TEXT_SECONDARY,
                            )).wrap());
                            let rm = small_button(ui, "移除该手调", self.preview_node.is_none());
                            self.ui_hit_rects
                                .insert(format!("receipt_remove_custom_{idx}"), rm.rect);
                            if rm.clicked() {
                                remove_custom_clicked = true;
                            }
                        }
                    }
                    if !curve_channel_consumed(
                        &pv.channel,
                        &self.current_engine_supported_curve_channels(),
                    ) {
                        ui.label(rich(CURVE_NOT_CONSUMED_HINT, 10.5, TEXT_MUTED));
                    }
            } else {
                match item.action {
                RepatchAction::Keep => {
                    if !item.points.is_empty() {
                        let (line_pos, line_val) = points_summary_lines(&item.points);
                        ui.horizontal(|ui| {
                            let (rect, _) = ui.allocate_exact_size(Vec2::new(88.0, 42.0), Sense::hover());
                            draw_mini_curve(ui.painter(), rect, &item.points, HUMAN_GOLD);
                            ui.add_space(8.0);
                            ui.vertical(|ui| {
                                ui.label(rich(line_pos, 11.5, TEXT_PRIMARY));
                                ui.label(rich(line_val, 11.5, HUMAN_GOLD));
                            });
                        });
                        ui.add_space(2.0);
                        ui.add(egui::Label::new(rich(
                            "半音偏移数值不变，随字首位置对齐。",
                            11.5,
                            TEXT_SECONDARY,
                        )).wrap());
                    } else {
                        let info = item.duration_after.as_ref().or(item.duration_before.as_ref());
                        if let Some(d) = info {
                            let tok_label = self
                                .cache.phoneme_cache
                                .get(&item.note_id)
                                .and_then(|ts| ts.get(d.index as usize))
                                .map(|t| {
                                    t.label(self.panels.phoneme_ipa_mode)
                                })
                                .unwrap_or_else(|| format!("#{}", d.index));
                            let ms = d.duration_tick as f64 * tick_ms_at(bpm);
                            ui.label(rich(
                                format!("音素 {tok_label} 目标 {ms:.0} ms 不变，确认后恢复发声。"),
                                12.0,
                                TEXT_PRIMARY,
                            ));
                        }
                    }
                }
                RepatchAction::Redirect => {
                    if let (Some(b), Some(a)) = (&item.duration_before, &item.duration_after) {
                        // after 音素：从当前合并后音符的真实 token 表取 a.index
                        let tokens_after = self
                            .cache.phoneme_cache
                            .get(&item.note_id)
                            .cloned()
                            .unwrap_or_default();
                        let (after_label, after_role) = tokens_after
                            .get(a.index as usize)
                            .map(|t| {
                                let role = t.role.label_zh();
                                let lbl = t.label(self.panels.phoneme_ipa_mode);
                                (lbl, role)
                            })
                            .unwrap_or_else(|| (format!("#{}", a.index), "音素"));

                        // before 音素：从合并前按 member 缓存的音素表取 b.index（真实拆分前快照）
                        let (before_desc, before_label, before_role) = self
                            .receipt.member_labels_before
                            .get(&b.member)
                            .map(|(desc, toks)| {
                                let d = if desc.starts_with("右半") { "右半".to_owned() } else { desc.clone() };
                                toks.get(b.index as usize)
                                    .map(|(ipa, py, r)| {
                                        let lbl = if self.panels.phoneme_ipa_mode { ipa.clone() } else { py.clone() };
                                        (d.clone(), lbl, r.clone())
                                    })
                                    .unwrap_or_else(|| (d, format!("#{}", b.index), "音素".to_owned()))
                            })
                            .unwrap_or_else(|| {
                                (format!("成员 {}", b.member), format!("#{}", b.index), "音素".to_owned())
                            });

                        let ms = b.duration_tick as f64 * tick_ms_at(bpm);
                        ui.label(rich(
                            format!("{before_role} {before_label}  →  {after_role} {after_label}"),
                            14.0,
                            TEXT_PRIMARY,
                        ));
                        if self.redirect_cross_role(item) {
                            ui.add(egui::Label::new(rich(
                                format!("改挂后作用于{after_role} {after_label}，不再是{before_role}调法，听感不同。"),
                                11.5,
                                AMBER_ORANGE,
                            )).wrap());
                        } else if before_role != after_role {
                            ui.add(egui::Label::new(rich(
                                format!("作用音素改变（{before_role}→{after_role}）；时长参数 {ms:.0} ms 不变。"),
                                11.5,
                                AMBER_ORANGE,
                            )).wrap());
                        } else {
                            ui.label(rich(
                                format!("音素角色不变（{after_role}），时长保持 {ms:.0} ms 不变。"),
                                11.5,
                                TEXT_SECONDARY,
                            ));
                        }

                        // 左右槽位图：左 = 合并前归属，右 = 合回后归属；箭头左→右，动画 dot 也左→右移动并同步渐隐。
                        let (rect, _) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 56.0),
                            Sense::hover(),
                        );
                        ui.painter().rect_filled(rect, cr(5.0), PANEL_BG);
                        let gap_w = 42.0f32;
                        let box_w = ((rect.width() - gap_w - 20.0) * 0.5).max(48.0);
                        let slot_l = Rect::from_min_size(
                            Pos2::new(rect.left() + 10.0, rect.top() + 19.0),
                            Vec2::new(box_w, 28.0),
                        );
                        let slot_r = Rect::from_min_size(
                            Pos2::new(rect.right() - box_w - 10.0, rect.top() + 19.0),
                            Vec2::new(box_w, 28.0),
                        );
                        ui.painter().with_clip_rect(Rect::from_min_max(
                            Pos2::new(rect.left() + 2.0, rect.top()),
                            Pos2::new(slot_l.right() + 2.0, rect.top() + 20.0),
                        )).text(
                            Pos2::new(slot_l.center().x, rect.top() + 8.5),
                            Align2::CENTER_CENTER,
                            format!("合并前 · {before_desc}"),
                            sans_font(10.0),
                            TEXT_MUTED,
                        );
                        ui.painter().text(
                            Pos2::new(slot_r.center().x, rect.top() + 8.5),
                            Align2::CENTER_CENTER,
                            format!("合回后「{target_lyric}」"),
                            sans_font(10.0),
                            TEXT_MUTED,
                        );
                        let l_text = format!("{before_role} {before_label}");
                        let r_text = format!("{after_role} {after_label}");
                        for (sr, txt, hot) in [(slot_l, l_text, false), (slot_r, r_text, true)] {
                            ui.painter().rect_filled(
                                sr,
                                cr(4.0),
                                if hot { Color32::from_rgb(48, 38, 24) } else { WELL_BG },
                            );
                            ui.painter().rect_stroke(
                                sr,
                                cr(4.0),
                                Stroke::new(1.1, if hot { AMBER_ORANGE.gamma_multiply(0.85) } else { BORDER_CONTROL.gamma_multiply(0.8) }),
                                StrokeKind::Inside,
                            );
                            ui.painter().with_clip_rect(sr.shrink(2.0)).text(
                                sr.center(),
                                Align2::CENTER_CENTER,
                                txt,
                                sans_font(11.0),
                                if hot { TEXT_PRIMARY } else { TEXT_SECONDARY },
                            );
                        }

                        // 常驻方向箭头（静态也指明左→右）
                        let ax0 = slot_l.right() + 4.0;
                        let ax1 = slot_r.left() - 4.0;
                        let ay = slot_l.center().y;
                        ui.painter().line_segment(
                            [Pos2::new(ax0, ay), Pos2::new(ax1, ay)],
                            Stroke::new(1.2, BORDER_CONTROL),
                        );
                        ui.painter().add(Shape::convex_polygon(
                            vec![
                                Pos2::new(ax1 + 1.5, ay),
                                Pos2::new(ax1 - 3.0, ay - 2.8),
                                Pos2::new(ax1 - 3.0, ay + 2.8),
                            ],
                            BORDER_CONTROL,
                            Stroke::NONE,
                        ));

                        // 解释动画：同一生命周期 alpha 渐隐，绝不在绘制中途清状态跳没
                        if let Some(anim) = self.receipt.explain_anim.as_ref().filter(|a| a.item_index == idx) {
                            let (progress, alpha) = crate::explain_phase(now_elapsed(self, ctx, anim.started_at));
                            if alpha > 0.005 {
                                let from_c = Pos2::new(ax0, ay);
                                let to_c = Pos2::new(ax1, ay);
                                let eased = progress;
                                let mut arc_pts = Vec::new();
                                let steps = ((eased * 20.0).round() as usize).max(1);
                                for k in 0..=steps {
                                    let u = eased * (k as f32 / steps as f32);
                                    arc_pts.push(Pos2::new(
                                        from_c.x + (to_c.x - from_c.x) * u,
                                        ay - (4.0 * u * (1.0 - u)) * 14.0,
                                    ));
                                }
                                ui.painter().add(Shape::line(
                                    arc_pts,
                                    Stroke::new(2.0, HUMAN_GOLD.gamma_multiply(alpha * 0.9)),
                                ));
                                let pos = Pos2::new(
                                    from_c.x + (to_c.x - from_c.x) * eased,
                                    ay - (4.0 * eased * (1.0 - eased)) * 14.0,
                                );
                                ui.painter().circle_filled(pos, 7.5, Color32::from_rgba_unmultiplied(255, 217, 112, (60.0 * alpha) as u8));
                                ui.painter().circle_filled(pos, 4.5, HUMAN_GOLD.gamma_multiply(alpha));
                            }
                        }

                        ui.add_space(2.0);
                        ui.add(egui::Label::new(rich(
                            if self.redirect_cross_role(item) {
                                "内核按音素序号给方案；跨角色改挂由你勾选决定。"
                            } else {
                                "参数数值不变，只调整引用的位置。"
                            },
                            11.0,
                            TEXT_SECONDARY,
                        )).wrap());
                        ui.add_space(3.0);
                        let rex = small_button(ui, "演示移动过程", true);
                        self.ui_hit_rects.insert(format!("explain_{idx}"), rex.rect);
                        if rex.clicked() {
                            start_explain = true;
                            target_note_id = item.note_id.clone();
                        }
                    }
                }
                RepatchAction::Degrade => {
                    if let Some(reason) = &item.reason {
                        ui.add(egui::Label::new(rich(
                            reason_text_zh(reason, pin_view.as_ref().map_or(pin_channel::PITCH_OFFSET, |p| p.channel.as_str())),
                            12.0,
                            TEXT_PRIMARY,
                        )).wrap());
                    }
                    if self.panels.developer_mode {
                        ui.label(rich_mono(
                            format!("原始手调：{} 个点未删改", item.points.len()),
                            10.0,
                            TEXT_MUTED,
                        ));
                    }
                    if !item.points.is_empty() {
                        let span = reason_span(item.reason.as_ref()).max(1) as f32;
                        let cont_ticks = {
                            let snap = self.controller.session.snapshot();
                            snap.note(&self.editing.track, &item.note_id)
                                .and_then(|n| {
                                    snap.track(&self.editing.track).and_then(|t| {
                                        t.notes
                                            .iter()
                                            .find(|m| m.start_tick == n.end_tick)
                                            .map(|m| (m.end_tick - m.start_tick) as f32)
                                    })
                                })
                                .unwrap_or(0.0)
                        };
                        let max_off = item
                            .points
                            .iter()
                            .map(|p| p.offset_tick.max(0) as f32)
                            .fold(0.0f32, f32::max);
                        let rect_w = ui.available_width().max(180.0);
                        let (rect, _) = ui.allocate_exact_size(Vec2::new(rect_w, 124.0), Sense::hover());
                        ui.painter().rect_filled(rect, cr(5.0), PANEL_BG);

                        let usable_w = rect.width() - 28.0;
                        let domain = (span + cont_ticks)
                            .max(span * 1.36)
                            .max(max_off * 1.14)
                            .max(1.0);
                        let scale = usable_w / domain;
                        let bar_left = rect.left() + 12.0;
                        let bar_w = span * scale;
                        let bar_top = rect.top() + 58.0;
                        let bar = Rect::from_min_size(Pos2::new(bar_left, bar_top), Vec2::new(bar_w, 18.0));
                        let over_tick = (max_off as i64 - span as i64).max(0);
                        let over_ms = over_tick as f64 * tick_ms_at(bpm);
                        let span_ms = span as f64 * tick_ms_at(bpm);

                        // 顶部小标题：音符长度与净超出量（不再把 300 点位置当成超出量）
                        ui.painter().text(
                            Pos2::new(bar_left, rect.top() + 12.0),
                            Align2::LEFT_CENTER,
                            format!("当前绑定段 {span_ms:.0} ms"),
                            sans_font(10.5),
                            TEXT_SECONDARY,
                        );
                        ui.painter().text(
                            Pos2::new(rect.right() - 10.0, rect.top() + 12.0),
                            Align2::RIGHT_CENTER,
                            format!("超出 {over_ms:.0} ms"),
                            sans_font(10.5),
                            CORAL,
                        );

                        // 音符条
                        ui.painter().rect_filled(bar, cr(3.0), NOTE_FILL);
                        ui.painter().rect_stroke(bar, cr(3.0), Stroke::new(1.0, NOTE_BORDER), StrokeKind::Inside);
                        if bar.width() > 44.0 {
                            ui.painter().text(
                                Pos2::new(bar.left() + 7.0, bar.center().y),
                                Align2::LEFT_CENTER,
                                &target_lyric,
                                lyric_font(11.0),
                                TEXT_PRIMARY,
                            );
                        }
                        // 右半延续音符（只作空间参照，当前 pin 未绑在它上面）
                        if cont_ticks > 0.0 {
                            let ext_x0 = bar.right() + 1.5;
                            let ext_w = (cont_ticks * scale - 1.5).max(4.0);
                            let ext_r = Rect::from_min_max(
                                Pos2::new(ext_x0, bar_top),
                                Pos2::new((ext_x0 + ext_w).min(rect.right() - 8.0), bar_top + 18.0),
                            );
                            ui.painter().rect_filled(ext_r, cr(3.0), Color32::from_rgb(36, 46, 64));
                            ui.painter().rect_stroke(ext_r, cr(3.0), Stroke::new(1.0, BORDER_CONTROL.gamma_multiply(0.7)), StrokeKind::Inside);
                            if ext_r.width() > 16.0 {
                                text_center(ui.painter(), ext_r, "–", sans_font(11.0), TEXT_MUTED);
                            }
                        }
                        // 当前绑定段末尾红线
                        ui.painter().line_segment(
                            [Pos2::new(bar.right(), rect.top() + 20.0), Pos2::new(bar.right(), bar.bottom() + 4.0)],
                            Stroke::new(1.6, CORAL),
                        );

                        // 控制点真实比例绘制：曲线路径在上方，界内金点、界外空心珊瑚圈
                        let min_v = item.points.iter().map(crate::pitch_support::local_milli).min().unwrap_or(0) as f32;
                        let max_v = item.points.iter().map(crate::pitch_support::local_milli).max().unwrap_or(1000) as f32;
                        let dv = (max_v - min_v).max(600.0);
                        let curve_pts: Vec<Pos2> = item.points.iter().map(|p| {
                            let px = bar_left + (p.offset_tick.max(0) as f32) * scale;
                            let py = rect.top() + 46.0 - ((crate::pitch_support::local_milli(p) as f32 - min_v) / dv) * 22.0;
                            Pos2::new(px, py)
                        }).collect();
                        if curve_pts.len() >= 2 {
                            ui.painter().add(Shape::line(curve_pts.clone(), Stroke::new(1.8, HUMAN_GOLD.gamma_multiply(0.85))));
                        }
                        let mut out_px = bar.right();
                        for (i, p) in item.points.iter().enumerate() {
                            let pc = curve_pts[i];
                            if (p.offset_tick as f32) >= span {
                                ui.painter().circle_filled(pc, 5.0, PANEL_BG);
                                ui.painter().circle_stroke(pc, 4.2, Stroke::new(1.8, CORAL));
                                ui.painter().line_segment(
                                    [Pos2::new(pc.x, pc.y + 5.0), Pos2::new(pc.x, rect.top() + 88.0)],
                                    Stroke::new(1.0, CORAL.gamma_multiply(0.7)),
                                );
                                out_px = pc.x.max(out_px);
                            } else {
                                ui.painter().circle_filled(pc, 3.2, HUMAN_GOLD);
                            }
                        }

                        // 下方尺寸双箭头（字尾 → 最远越界点）与 ms 标签（单独一行居中，不压线）
                        let y_dim = rect.top() + 88.0;
                        if out_px > bar.right() + 4.0 {
                            ui.painter().line_segment(
                                [Pos2::new(bar.right(), y_dim), Pos2::new(out_px, y_dim)],
                                Stroke::new(1.4, CORAL),
                            );
                            for x in [bar.right(), out_px] {
                                ui.painter().line_segment(
                                    [Pos2::new(x, y_dim - 4.0), Pos2::new(x, y_dim + 4.0)],
                                    Stroke::new(1.2, CORAL),
                                );
                            }
                            let label_cx = ((bar.right() + out_px) * 0.5)
                                .max(rect.left() + 64.0)
                                .min((rect.right() - 64.0).max(rect.left() + 64.0));
                            ui.painter().text(
                                Pos2::new(label_cx, rect.top() + 108.0),
                                Align2::CENTER_CENTER,
                                format!("超出绑定段 {over_tick} tick（{over_ms:.0} ms）"),
                                sans_font(10.5),
                                CORAL,
                            );
                        }
                    }
                    ui.add_space(3.0);
                    ui.add(egui::Label::new(rich(
                        "不会自动截断；点下方「按比例收进」恢复发声。",
                        11.0,
                        TEXT_SECONDARY,
                    )).wrap());
                }
                }
            }
        });

        if remove_custom_clicked && let Some(pv) = &custom_pv {
            self.discard_channel_pin(&self.editing.track.clone(), &pv.note_id, &pv.channel, ctx);
        }

        // 卡片外高亮：spotlight 与 explain 共用平滑渐隐 alpha，绝不瞬跳
        let now = self.now_seconds(ctx);
        let mut glow_alpha = 0.0f32;
        for (ci, at) in &self.guide.card_spotlight {
            if *ci == idx {
                glow_alpha = glow_alpha.max(crate::explain_phase(now - *at).1);
            }
        }
        if let Some(anim) = self
            .receipt
            .explain_anim
            .as_ref()
            .filter(|a| a.item_index == idx)
        {
            glow_alpha = glow_alpha.max(crate::explain_phase(now - anim.started_at).1 * 0.8);
        }
        if self
            .receipt
            .explain_anim
            .as_ref()
            .is_some_and(|a| a.item_index == idx)
        {
            ui.scroll_to_rect(shown.response.rect, Some(egui::Align::Center));
        }
        if glow_alpha > 0.01 {
            let r = shown.response.rect;
            ui.painter().rect_stroke(
                r.expand(1.5),
                cr(7.0),
                Stroke::new(1.8, accent.gamma_multiply(glow_alpha * 0.85)),
                StrokeKind::Outside,
            );
        }

        if toggle_clicked {
            if self.receipt.receipt_unchecked.contains(&item.old_patch_id) {
                self.receipt.receipt_unchecked.remove(&item.old_patch_id);
            } else {
                self.receipt
                    .receipt_unchecked
                    .insert(item.old_patch_id.clone());
            }
        }
        if start_explain {
            self.receipt.explain_anim = Some(crate::ExplainAnim {
                item_index: idx,
                started_at: now,
            });
            self.receipt.highlight_note = Some((target_note_id, now));
            self.panels.bottom_lane = BottomLane::Duration;
        }
    }
}
