use super::*;

impl Editor {
    pub(super) fn draw_effective_pin_row(&self, ui: &mut egui::Ui, pin: &PinView) {
        well_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    let lyric = self
                        .display_snapshot()
                        .note(&self.editing.track, &pin.note_id)
                        .and_then(|n| n.content.lyric.clone())
                        .unwrap_or_else(|| "音符".to_owned());
                    ui.label(rich_semi(
                        format!(
                            "{} · 「{lyric}」",
                            self.pin_display_label(&pin.channel, pin.kind)
                        ),
                        12.5,
                        TEXT_PRIMARY,
                    ));
                    let summary_color = if pin.status == PinStatus::Effective {
                        GOOD_GREEN
                    } else {
                        SAND
                    };
                    ui.label(rich(self.pin_summary_text(pin), 11.5, summary_color));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if pin.points.is_empty() {
                        // 目标 ms 已写在左侧摘要中，不重复打印。
                    } else {
                        let (rect, _) =
                            ui.allocate_exact_size(Vec2::new(84.0, 28.0), Sense::hover());
                        draw_mini_curve(ui.painter(), rect, &pin.points, HUMAN_GOLD);
                    }
                });
            });
        });
    }

    pub(crate) fn pin_summary_text(&self, pin: &PinView) -> String {
        if is_custom_scalar_pin(pin) {
            let status_label = crate::ui::theme::pin_status_short_label(pin.status);
            return format!(
                "{} · {} 个控制点 · 通道 {}",
                status_label,
                pin.scalar_points.len(),
                pin.channel
            );
        }
        match pin.kind {
            PinKind::PitchOffset => format!("{} 个控制点 · 相对基准半音偏移", pin.points.len()),
            PinKind::ScorePitch => format!("{} 个控制点 · 绝对音高", pin.points.len()),
            PinKind::Duration => {
                pin.durations
                    .first()
                    .map_or("音素时长手调".to_owned(), |d| {
                        let tok_info = self
                            .cache
                            .phoneme_cache
                            .get(&pin.note_id)
                            .and_then(|ts| ts.get(d.index as usize))
                            .map(|t| {
                                let role = match t.role {
                                    phonetics::SegmentRole::Onset => "前发声",
                                    phonetics::SegmentRole::Nucleus => "韵母",
                                    phonetics::SegmentRole::Coda => "韵尾",
                                };
                                let lbl = t.label(self.panels.phoneme_ipa_mode);
                                format!("{role} {lbl}")
                            })
                            .unwrap_or_else(|| format!("第 {} 音素", d.index));
                        let ms = d.duration_tick as f64 * tick_ms_at(self.project_bpm());
                        format!("{tok_info} · 目标 {ms:.0} ms")
                    })
            }
            PinKind::PitchCurve => format!("{} 个曲线控制点", pin.points.len()),
            PinKind::ModelOutput => "模型输出手调".to_owned(),
        }
    }

    pub(super) fn draw_receipt_footer(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        healed_undo_available: bool,
    ) {
        if let Some(plan) = self
            .cache
            .receipt_plan
            .as_ref()
            .filter(|p| !p.items.is_empty())
        {
            let selected_count = plan
                .items
                .iter()
                .filter(|i| {
                    i.action != RepatchAction::Degrade
                        && !self.receipt.receipt_unchecked.contains(&i.old_patch_id)
                })
                .count();
            let has_degrade = plan
                .items
                .iter()
                .any(|i| i.action == RepatchAction::Degrade);
            let has_rescalable_degrade = plan.items.iter().any(|i| {
                i.action == RepatchAction::Degrade
                    && self
                        .cache
                        .check_cache
                        .as_ref()
                        .and_then(|c| c.pin(&i.old_patch_id))
                        .is_some_and(|p| p.channel == pin_channel::PITCH_OFFSET)
            });
            let can_click = self.preview_node.is_none();

            if selected_count > 0 {
                let btn = egui::Button::new(rich_semi(
                    format!("确认应用 {selected_count} 笔调整"),
                    13.5,
                    TEXT_ON_AMBER,
                ))
                .fill(HUMAN_GOLD)
                .stroke(Stroke::new(1.0, HUMAN_GOLD))
                .corner_radius(cr(5.0))
                .min_size(Vec2::new(ui.available_width(), 34.0));
                let ra = add_plain_button(ui, btn, can_click);
                self.ui_hit_rects
                    .insert("receipt_apply".to_owned(), ra.rect);
                if ra.clicked() {
                    self.apply_repatch_checked(ctx);
                }
                ui.add_space(3.0);
                ui.label(rich(
                    "未勾选的不动 · 记入 1 条记录 · 可 Ctrl+Z 撤销",
                    10.5,
                    TEXT_SECONDARY,
                ));
                if has_rescalable_degrade {
                    ui.add_space(4.0);
                    let rsub = button_styled(ui, "把放不下的点按比例收进", false, can_click, false);
                    self.ui_hit_rects
                        .insert("receipt_rescale_secondary".to_owned(), rsub.rect);
                    if rsub.clicked() {
                        self.rescale_all_degraded(ctx);
                    }
                }
            } else if has_degrade {
                if has_rescalable_degrade {
                    // 纯越界（Degrade）场景：主按钮解决问题（比例收进），辅助按钮只验证不改数据，主次分明。
                    let btn =
                        egui::Button::new(rich_semi("按比例收进音符时长", 13.5, TEXT_ON_AMBER))
                            .fill(HUMAN_GOLD)
                            .stroke(Stroke::new(1.0, HUMAN_GOLD))
                            .corner_radius(cr(5.0))
                            .min_size(Vec2::new(ui.available_width(), 34.0));
                    let rr = add_plain_button(ui, btn, can_click);
                    self.ui_hit_rects
                        .insert("receipt_rescale".to_owned(), rr.rect);
                    if rr.clicked() {
                        self.rescale_all_degraded(ctx);
                    }
                    ui.label(rich(
                        "按手调形状缩进当前绑定段并恢复发声（可撤销）",
                        10.5,
                        TEXT_SECONDARY,
                    ));
                } else {
                    ui.label(rich(
                        "自定义曲线不支持按比例收进，可在对应卡片移除该手调。",
                        11.0,
                        TEXT_SECONDARY,
                    ));
                }
                ui.add_space(4.0);
                let verify_label = if self.receipt.last_degraded_run.is_some() {
                    "已验证零改动 · 再验一次"
                } else {
                    "验证不缩放（不改数据）"
                };
                let rv = small_button(ui, verify_label, can_click);
                self.ui_hit_rects
                    .insert("receipt_verify".to_owned(), rv.rect);
                if rv.clicked() {
                    self.run_all_degraded_to_prove_zero_edge(ctx);
                }
            } else {
                ui.label(rich("未勾选任何调整 · 本次不会改动乐谱", 11.5, TEXT_MUTED));
            }
            return;
        }

        if healed_undo_available && let Some(last) = &self.receipt.last_repatch_done {
            let n = last.applied_count;
            let label = if n > 1 {
                format!("撤销这 {n} 笔调整（恢复调整前）")
            } else {
                "撤销这次调整（恢复调整前）".to_owned()
            };
            let btn = egui::Button::new(rich_semi(label, 12.5, TEXT_PRIMARY))
                .fill(Color32::from_rgb(36, 44, 60))
                .stroke(Stroke::new(1.0, BORDER_CONTROL))
                .corner_radius(cr(5.0))
                .min_size(Vec2::new(ui.available_width(), 30.0));
            let ru = ui.add(btn);
            self.ui_hit_rects.insert("receipt_undo".to_owned(), ru.rect);
            if ru.clicked() {
                self.undo(ctx);
            }
            ui.add_space(2.0);
            ui.label(rich(
                "回到确认前的状态（也可以按 Ctrl+Z）",
                10.5,
                TEXT_MUTED,
            ));
        }
    }
}
