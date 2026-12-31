use super::*;

impl Editor {
    pub(super) fn draw_receipt_content(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let check = self.cache.check_cache.clone().unwrap_or_default();
        let plan = self.cache.receipt_plan.clone();
        if let Some(plan) = plan.filter(|p| !p.items.is_empty()) {
            well_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    draw_glyph(
                        ui.painter(),
                        Pos2::new(ui.cursor().left() + 8.0, ui.cursor().center().y + 2.0),
                        5.0,
                        Glyph::Pending,
                        SAND,
                    );
                    ui.add_space(20.0);
                    ui.label(rich_semi(
                        format!("{} 笔手调等待确认", plan.items.len()),
                        15.0,
                        TEXT_PRIMARY,
                    ));
                });
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(rich(
                        "原手调完整保留；待确认项暂停发声，其余照常唱。",
                        12.0,
                        TEXT_SECONDARY,
                    ))
                    .wrap(),
                );
                ui.add_space(4.0);
                ui.label(rich(
                    format!(
                        "当前生效 {} / {} 笔手调",
                        check.effective_count(),
                        check.pins.len()
                    ),
                    12.0,
                    TEXT_PRIMARY,
                ));
                ui.add_space(4.0);
                let has_checkable = plan
                    .items
                    .iter()
                    .any(|i| i.action != RepatchAction::Degrade);
                let has_deg = plan
                    .items
                    .iter()
                    .any(|i| i.action == RepatchAction::Degrade);
                let has_rescalable_deg = plan.items.iter().any(|i| {
                    i.action == RepatchAction::Degrade
                        && check
                            .pin(&i.old_patch_id)
                            .is_some_and(|p| p.channel == pin_channel::PITCH_OFFSET)
                });
                let tip = if !has_checkable && has_rescalable_deg {
                    "超范围项无勾选，点下方主按钮收进即可。"
                } else if !has_checkable {
                    "自定义曲线超范围不自动截断，可在卡片中移除该手调。"
                } else if has_deg {
                    if has_rescalable_deg {
                        "上方勾选后一起确认；超范围项点下方收进。"
                    } else {
                        "上方勾选后一起确认；自定义超范围项可在卡片中移除。"
                    }
                } else {
                    "勾选的项一起确认；未勾选不动，可撤销。"
                };
                ui.add(egui::Label::new(rich(tip, 11.5, SAND)).wrap());
            });

            ui.add_space(8.0);
            for (idx, item) in plan.items.iter().enumerate() {
                self.draw_receipt_item(ui, ctx, idx, item);
                ui.add_space(6.0);
            }

            if let Some(run) = &self.receipt.last_degraded_run {
                let box_frame = egui::Frame::new()
                    .fill(Color32::from_rgb(24, 36, 50))
                    .stroke(Stroke::new(1.0, SKY.gamma_multiply(0.65)))
                    .corner_radius(cr(6.0))
                    .inner_margin(egui::Margin::symmetric(11, 9));
                box_frame.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(rich_semi("已验证：不缩放就放不下", 12.5, SKY));
                    ui.add_space(2.0);
                    ui.add(
                        egui::Label::new(rich(
                            "乐谱与手调数据都没改动，原手调完整保留。",
                            11.5,
                            TEXT_PRIMARY,
                        ))
                        .wrap(),
                    );
                    ui.label(rich_mono(
                        format!(
                            "历史版本数 {} → {}（未变）",
                            run.node_count_before, run.node_count_after
                        ),
                        10.5,
                        TEXT_MUTED,
                    ));
                    if self.panels.developer_mode {
                        ui.label(rich_mono(
                            format!(
                                "before={} after={} nodes {}→{}",
                                run.history_pin_before.value(),
                                run.history_pin_after.value(),
                                run.node_count_before,
                                run.node_count_after
                            ),
                            10.0,
                            TEXT_MUTED,
                        ));
                    }
                });
            }
            return;
        }

        if check.track_passed && !check.pins.is_empty() {
            let ok_frame = egui::Frame::new()
                .fill(Color32::from_rgb(24, 40, 38))
                .stroke(Stroke::new(1.0, GOOD_GREEN.gamma_multiply(0.55)))
                .corner_radius(cr(6.0))
                .inner_margin(egui::Margin::symmetric(12, 11));
            ok_frame.show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    draw_glyph(
                        ui.painter(),
                        Pos2::new(ui.cursor().left() + 8.0, ui.cursor().center().y + 2.0),
                        4.5,
                        Glyph::Keep,
                        GOOD_GREEN,
                    );
                    ui.add_space(20.0);
                    ui.label(rich_semi("全部手调已生效", 14.5, TEXT_PRIMARY));
                });
                ui.add_space(5.0);
                ui.add(
                    egui::Label::new(rich(
                        format!(
                            "{} 笔手调全部通过检查、参与试听。位置与参数见下方卡片。",
                            check.pins.len()
                        ),
                        12.0,
                        TEXT_SECONDARY,
                    ))
                    .wrap(),
                );
                if let Some(last) = self
                    .receipt
                    .last_repatch_done
                    .as_ref()
                    .filter(|l| l.cursor_after == self.controller.session.history_pin())
                {
                    ui.add_space(4.0);
                    ui.add(
                        egui::Label::new(rich(
                            format!(
                                "刚刚经勾选确认应用 {} 笔（含改挂项），记入 1 条历史、可整组撤销。",
                                last.applied_count
                            ),
                            11.5,
                            GOOD_GREEN,
                        ))
                        .wrap(),
                    );
                }
            });

            ui.add_space(8.0);
            well_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(rich_semi("A/B 对比试听（同一乐句）", 12.5, TEXT_PRIMARY));
                ui.add_space(5.0);
                let has_ref = self.receipt.conflict_reference.is_some();
                if button_styled(ui, "A · 调整前（手调暂停）", false, has_ref, false)
                    .on_hover_text(if has_ref {
                        "播放刚才手调暂停时的状态"
                    } else {
                        "本次尚未捕获到暂停参照"
                    })
                    .clicked()
                {
                    self.audition_mode_at(AuditionMode::ConflictReference, 0, ctx);
                }
                ui.add_space(4.0);
                if button_styled(ui, "B · 现在（手调生效）", false, true, false)
                    .on_hover_text("播放当前全部生效手调的状态")
                    .clicked()
                {
                    self.audition_mode_at(AuditionMode::CurrentPins, 0, ctx);
                }
                ui.add_space(4.0);
                if button_styled(ui, "试听纯基底（无手调）", false, true, false).clicked()
                {
                    self.audition_mode_at(AuditionMode::BaseOnly, 0, ctx);
                }
                if !has_ref {
                    ui.label(rich(
                        "未捕获到调整前音频，可先撤销一次听暂停态。",
                        10.5,
                        TEXT_MUTED,
                    ));
                }
            });

            ui.add_space(10.0);
            ui.label(rich_semi("生效中的手调", 13.0, TEXT_PRIMARY));
            ui.add_space(4.0);
            for pin in &check.pins {
                self.draw_effective_pin_row(ui, pin);
                ui.add_space(6.0);
            }
            if self.panels.developer_mode {
                let fallback_note = NoteView {
                    id: String::new(),
                    start_tick: 0,
                    end_tick: 0,
                    content: parhelion_app::NoteContent::new(60),
                };
                let target = self.editing.selected.first().and_then(|id| {
                    self.controller
                        .session
                        .snapshot()
                        .note(&self.editing.track.clone(), id)
                        .cloned()
                });
                self.draw_developer_block(ui, target.as_ref().unwrap_or(&fallback_note));
            }
            return;
        }

        well_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let (rect, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 64.0), Sense::hover());
            let c = rect.center();
            ui.painter().circle_stroke(
                c + Vec2::new(-10.0, 0.0),
                10.0,
                Stroke::new(1.4, BORDER_CONTROL),
            );
            ui.painter()
                .circle_filled(c + Vec2::new(14.0, -4.0), 6.5, HUMAN_GOLD);
            ui.vertical_centered(|ui| {
                ui.label(rich_semi("这条轨道还没有手调", 13.0, TEXT_PRIMARY));
            });
        });
        ui.add_space(8.0);
        ui.add(egui::Label::new(rich(
            "机器先把歌唱出来，你负责改到心动。每一道手调都会记住自己绑在哪个音、哪个字音上；乐谱变了，它会告诉你哪笔跟得上、哪笔需要确认、哪笔放不下。",
            12.5,
            TEXT_SECONDARY,
        )).wrap());
        ui.add_space(10.0);
        if button_styled(
            ui,
            "给选中音符写「尾音上挑」",
            false,
            self.editing.selected.len() == 1,
            true,
        )
        .clicked()
        {
            self.apply_pitch_preset("lift", ctx);
        }
        ui.add_space(4.0);
        if small_button(ui, "开启开发者诊断信息", true).clicked() {
            self.panels.developer_mode = !self.panels.developer_mode;
        }
    }
}
