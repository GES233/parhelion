use super::*;

impl Editor {
    pub(super) fn draw_left_panel(
        &mut self,
        parent: &mut egui::Ui,
        rect: Rect,
        ctx: &egui::Context,
        _snapshot: &SessionSnapshot,
    ) {
        parent.painter().rect_filled(rect, 0.0, PANEL_BG);
        let mut ui = parent.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        ui.set_clip_rect(rect);
        let ui = &mut ui;
        {
            ui.painter().line_segment(
                [
                    Pos2::new(ui.max_rect().right() - 0.5, ui.max_rect().top()),
                    Pos2::new(ui.max_rect().right() - 0.5, ui.max_rect().bottom()),
                ],
                Stroke::new(1.0, BORDER_SUBTLE),
            );
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                ui.label(rich_semi("声乐轨", 13.0, TEXT_PRIMARY));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(10.0);
                    if self.preview_node.is_some() {
                        ui.label(rich("预览中", 11.0, SKY));
                    } else if icons::icon_button(
                        ui,
                        Icon::Plus,
                        "添加一条声乐轨（同一 History，可撤销）",
                        true,
                        false,
                    )
                    .clicked()
                        && self.preview_node.is_none()
                    {
                        let id = self.controller.session.next_available_track_id("vocal");
                        let result = self
                            .controller
                            .session
                            .add_vocal_track(self.displayed_pin, &id);
                        if result.is_ok() {
                            self.editing.track = id;
                            self.editing.selected.clear();
                            self.editing.draft = None;
                            self.sync_after_history_change();
                        }
                        self.report_edit(result, "已添加声乐轨", ctx);
                    }
                });
            });
            ui.add_space(6.0);

            let track_colors = [
                SKY,
                HARMONY_ACCENT,
                HUMAN_GOLD,
                Color32::from_rgb(116, 224, 198),
            ];
            let display_snap = self.display_snapshot();
            for (idx, track) in display_snap.tracks.iter().enumerate() {
                let is_active = track.id == self.editing.track;
                let color = track_colors[idx % track_colors.len()];
                let (rect, resp) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), 45.0),
                    egui::Sense::click(),
                );
                ui.painter().rect_filled(
                    rect,
                    CornerRadius::ZERO,
                    if is_active {
                        Color32::from_rgb(24, 31, 46)
                    } else {
                        PANEL_BG
                    },
                );
                ui.painter().rect_filled(
                    Rect::from_min_size(
                        rect.min,
                        Vec2::new(if is_active { 3.5 } else { 2.0 }, rect.height()),
                    ),
                    0.0,
                    if is_active {
                        color
                    } else {
                        color.gamma_multiply(0.38)
                    },
                );
                ui.painter().text(
                    rect.left_top() + Vec2::new(12.0, 10.0),
                    egui::Align2::LEFT_TOP,
                    track_display_name(&track.id),
                    semi_font(12.5),
                    if is_active {
                        TEXT_PRIMARY
                    } else {
                        TEXT_SECONDARY
                    },
                );
                ui.painter().text(
                    rect.left_top() + Vec2::new(12.0, 26.0),
                    egui::Align2::LEFT_TOP,
                    format!(
                        "{} 个音符 · {}",
                        track.notes.len(),
                        if track.id == "lead" {
                            "主唱声部"
                        } else {
                            "和声声部"
                        }
                    ),
                    sans_font(11.0),
                    TEXT_MUTED,
                );
                // 轨道迷你音高轮廓 sparkline（真实音高数据）
                if !track.notes.is_empty() {
                    let min_p = track
                        .notes
                        .iter()
                        .map(|n| n.content.pitch)
                        .min()
                        .unwrap_or(60) as f32;
                    let max_p = track
                        .notes
                        .iter()
                        .map(|n| n.content.pitch)
                        .max()
                        .unwrap_or(67) as f32;
                    let min_t = track.notes.iter().map(|n| n.start_tick).min().unwrap_or(0) as f32;
                    let max_t = track.notes.iter().map(|n| n.end_tick).max().unwrap_or(480) as f32;
                    let mut pts = Vec::new();
                    for n in &track.notes {
                        let x = rect.right() - 66.0
                            + (n.start_tick as f32 - min_t) / (max_t - min_t).max(1.0) * 54.0;
                        let y = rect.top() + 29.0
                            - ((n.content.pitch as f32 - min_p) / (max_p - min_p).max(1.0)) * 14.0;
                        pts.push(Pos2::new(x, y));
                    }
                    if pts.len() > 1 {
                        draw_glow_polyline(
                            ui.painter(),
                            &pts,
                            color.gamma_multiply(if is_active { 1.0 } else { 0.55 }),
                            1.5,
                            if is_active { 56 } else { 22 },
                        );
                    }
                }
                if resp.clicked() && self.preview_node.is_none() {
                    self.editing.track = track.id.clone();
                    self.editing.selected.clear();
                    self.editing.draft = None;
                    self.preview_node = None;
                    self.cache.score_cache_key = None;
                    self.cache.curve_cache_key = None;
                    self.cache.receipt_key = None;
                    self.select_first_note_or_clear();
                }
            }

            ui.add_space(6.0);
            ui.painter().line_segment(
                [
                    Pos2::new(ui.max_rect().left() + 12.0, ui.cursor().top()),
                    Pos2::new(ui.max_rect().right() - 12.0, ui.cursor().top()),
                ],
                Stroke::new(1.0, BORDER_SUBTLE),
            );
            ui.add_space(6.0);

            // 手调状态概览：预览时读预览快照的手调检查；图标统一用 draw_glyph 矢量绘制。
            let check = if let Some((pin, _)) = &self.preview_node {
                self.controller
                    .session
                    .inspect_pins_at(*pin, &self.editing.track, &self.pin_host())
                    .unwrap_or_default()
            } else {
                self.cache.check_cache.clone().unwrap_or_default()
            };
            let eff = check
                .pins
                .iter()
                .filter(|p| p.status == PinStatus::Effective)
                .count();
            let review = check
                .pins
                .iter()
                .filter(|p| p.status == PinStatus::NeedsReview)
                .count();
            let inapp = check
                .pins
                .iter()
                .filter(|p| p.status != PinStatus::Effective && p.status != PinStatus::NeedsReview)
                .count();
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                ui.label(rich_semi("本轨手调", 12.5, TEXT_PRIMARY));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(10.0);
                    if check.pins.is_empty() {
                        pill_label(ui, "暂无手调", TEXT_MUTED, false);
                    } else if eff == check.pins.len() {
                        pill_label(ui, "全部生效", GOOD_GREEN_LEFT, true);
                    } else if inapp > 0 {
                        pill_label(ui, "含超范围项", CORAL, false);
                    } else if eff == 0 {
                        pill_label(ui, "全部待确认", SAND, false);
                    } else {
                        pill_label(ui, "部分生效", SAND, false);
                    }
                });
            });
            ui.add_space(6.0);
            for (glyph, col, label, count) in [
                (Glyph::Keep, GOOD_GREEN_LEFT, "生效中 · 参与试听", eff),
                (Glyph::Pending, SAND, "待确认 · 暂停发声", review),
                (Glyph::Degrade, CORAL, "超范围 · 暂停发声", inapp),
            ] {
                ui.horizontal(|ui| {
                    ui.add_space(14.0);
                    let (r, _) =
                        ui.allocate_exact_size(Vec2::new(20.0, 18.0), egui::Sense::hover());
                    draw_glyph(ui.painter(), r.center(), 3.6, glyph, col);
                    ui.label(rich(
                        label,
                        11.5,
                        if count > 0 { TEXT_PRIMARY } else { TEXT_MUTED },
                    ));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(16.0);
                        ui.label(rich(
                            count.to_string(),
                            11.5,
                            if count > 0 { col } else { TEXT_MUTED },
                        ));
                    });
                });
            }
            if !check.track_passed && !check.pins.is_empty() {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    if small_button(ui, "查看手调对账单 →", true).clicked() {
                        self.panels.inspector_tab = InspectorTab::Receipt;
                    }
                });
            }

            ui.add_space(6.0);
            ui.painter().line_segment(
                [
                    Pos2::new(ui.max_rect().left() + 12.0, ui.cursor().top()),
                    Pos2::new(ui.max_rect().right() - 12.0, ui.cursor().top()),
                ],
                Stroke::new(1.0, BORDER_SUBTLE),
            );
            ui.add_space(6.0);

            if self.guide.guide_panel_visible {
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    ui.label(rich_semi("示范切片", 12.5, TEXT_PRIMARY));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(10.0);
                        ui.label(rich("真实内核调用", 10.5, TEXT_MUTED));
                    });
                });
                ui.add_space(6.0);

                egui::ScrollArea::vertical()
                    .id_salt("scene_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for (scene_idx, scene) in DemoScene::ALL.into_iter().enumerate() {
                            let active = self.scene == scene;
                            let (rect, resp) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width(), 39.0),
                                egui::Sense::click(),
                            );
                            let bg = if active {
                                Color32::from_rgb(38, 46, 62)
                            } else if resp.hovered() {
                                Color32::from_rgb(33, 39, 53)
                            } else {
                                PANEL_BG
                            };
                            ui.painter().rect_filled(rect, CornerRadius::same(4), bg);
                            if active {
                                ui.painter().rect_filled(
                                    Rect::from_min_size(
                                        rect.left_top(),
                                        Vec2::new(2.5, rect.height()),
                                    ),
                                    0.0,
                                    HUMAN_GOLD,
                                );
                            }
                            ui.painter().text(
                                rect.left_top() + Vec2::new(12.0, 3.0),
                                egui::Align2::LEFT_TOP,
                                scene.title(),
                                semi_font(12.0),
                                if active { HUMAN_GOLD } else { TEXT_PRIMARY },
                            );
                            ui.painter().text(
                                rect.left_top() + Vec2::new(12.0, 21.0),
                                egui::Align2::LEFT_TOP,
                                scene.subtitle(),
                                sans_font(10.0),
                                TEXT_MUTED,
                            );
                            self.ui_hit_rects
                                .insert(format!("scene_card_{scene_idx}"), rect);
                            if resp.clicked() {
                                self.load_scene(scene, ctx);
                            }
                        }

                        ui.add_space(6.0);
                        self.draw_scene_actions(ui, ctx);
                    });
            } else {
                // 成片导览态：左栏保持干净产品面板，显示符号图例与核心价值说明，不出现脚本测试说明书。
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    ui.label(rich_semi("符号图例", 12.5, TEXT_PRIMARY));
                });
                ui.add_space(6.0);
                for (glyph, col, text) in [
                    (Glyph::Keep, SKY, "保留局部参数"),
                    (Glyph::Redirect, AMBER_ORANGE, "重新挂到目标位置"),
                    (Glyph::Pending, SAND, "待确认 · 暂停发声"),
                    (Glyph::Degrade, CORAL, "暂不生效，原样保留"),
                ] {
                    ui.horizontal(|ui| {
                        ui.add_space(14.0);
                        let (r, _) =
                            ui.allocate_exact_size(Vec2::new(18.0, 24.0), egui::Sense::hover());
                        draw_glyph(ui.painter(), r.center(), 3.8, glyph, col);
                        ui.label(rich(text, 11.0, TEXT_SECONDARY));
                    });
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    let frame_w = (ui.available_width() - 12.0).max(140.0);
                    egui::Frame::new()
                        .fill(WELL_BG)
                        .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                        .corner_radius(CornerRadius::same(5))
                        .inner_margin(egui::Margin::symmetric(10, 9))
                        .show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.set_width((frame_w - 22.0).max(120.0));
                                ui.label(rich("对账单不替你做主", 12.0, HUMAN_GOLD));
                                ui.add_space(3.0);
                                ui.add(egui::Label::new(rich(
                                    "每一笔手调挂在哪、改了什么、为什么暂停，都摆在明面上；只有你点确认，改动才落进乐谱。",
                                    11.0,
                                    TEXT_SECONDARY,
                                )).wrap());
                            });
                        });
                });
            }
        }
    }

    pub(super) fn draw_scene_actions(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            ui.label(rich_semi("分步演示", 12.0, TEXT_SECONDARY));
        });
        ui.add_space(4.0);
        match self.scene {
            DemoScene::Studio => {
                scene_tip(
                    ui,
                    "双击空白加音符；双击歌词原位改词；B 手绘音高；Delete 删除。",
                );
                self.action_row(
                    ui,
                    "试听当前乐句（Space）",
                    true,
                    |s, ctx| s.toggle_playback(ctx),
                    ctx,
                );
                self.action_row(
                    ui,
                    "选中音符「尾音上挑」",
                    self.editing.selected.len() == 1,
                    |s, ctx| s.apply_pitch_preset("lift", ctx),
                    ctx,
                );
                self.action_row(
                    ui,
                    "拆分选中音符",
                    self.editing.selected.len() == 1,
                    |s, ctx| s.split_selected_midpoint(ctx),
                    ctx,
                );
                self.action_row(
                    ui,
                    "合并相邻音符（M）",
                    !self.editing.selected.is_empty(),
                    |s, ctx| s.merge_selection_or_next(ctx),
                    ctx,
                );
            }
            DemoScene::Follow => {
                scene_tip(
                    ui,
                    "弯音只认音符身份，横移跟走；声母时长看字音，改词后先待确认。",
                );
                self.action_row(
                    ui,
                    "「云」横移 +1 拍",
                    true,
                    |s, ctx| s.follow_slice_move(ctx),
                    ctx,
                );
                let cur_n_chuang_lyric = self
                    .controller
                    .session
                    .snapshot()
                    .note("lead", "n_chuang")
                    .and_then(|n| n.content.lyric.clone())
                    .unwrap_or_default();
                let change_btn_label = if cur_n_chuang_lyric == "长" {
                    "把「长」改回「窗」"
                } else {
                    "「窗」改词为「长」"
                };
                self.action_row(
                    ui,
                    change_btn_label,
                    true,
                    |s, ctx| s.follow_slice_change_lyric(ctx),
                    ctx,
                );
                let note_long = self
                    .controller
                    .session
                    .snapshot()
                    .note("lead", "n_chuang")
                    .is_some();
                self.action_row(
                    ui,
                    "「长」读 cháng（长短）",
                    note_long,
                    |s, ctx| {
                        s.select_single("n_chuang");
                        s.apply_pronunciation("chang2", ctx);
                    },
                    ctx,
                );
                self.action_row(
                    ui,
                    "「长」读 zhǎng（生长）",
                    note_long,
                    |s, ctx| {
                        s.select_single("n_chuang");
                        s.apply_pronunciation("zhang3", ctx);
                    },
                    ctx,
                );
            }
            DemoScene::SplitMerge => {
                let snap = self.controller.session.snapshot();
                let has_split = self.find_right_chuang_id() != "";
                let merged = !has_split
                    && snap
                        .track("lead")
                        .and_then(|t| t.notes.iter().find(|n| n.id == "n_chuang"))
                        .is_some_and(|n| n.end_tick == 1680);
                let check_ok = self
                    .cache
                    .check_cache
                    .as_ref()
                    .is_some_and(|c| c.track_passed);
                let pin_count = self.cache.check_cache.as_ref().map_or(0, |c| c.pins.len());
                let right_id = self.find_right_chuang_id();
                let right_pins = if right_id.is_empty() {
                    0
                } else {
                    self.cache
                        .check_cache
                        .as_ref()
                        .map_or(0, |c| c.pins_for_note(&right_id).len())
                };
                let healed = merged && check_ok && pin_count >= 2;

                let steps = [
                    ("拆分「窗」为两半", !has_split, has_split || merged),
                    (
                        "画右半弯音与韵母时长",
                        has_split,
                        (has_split && right_pins >= 2) || (merged && pin_count >= 2),
                    ),
                    (
                        "合回「窗」（先看预检）",
                        has_split && right_pins >= 2,
                        merged,
                    ),
                    ("对账单确认恢复手调", merged && !check_ok, healed),
                ];
                for (idx, (label, enabled, done)) in steps.into_iter().enumerate() {
                    let num = (idx + 1) as u32;
                    self.step_action_row(ui, label, done, enabled, num, ctx);
                }
            }
            DemoScene::OutOfRange => {
                scene_tip(ui, "超范围的手调不截断、不删除，原始数据完整保留。");
                let shortened = self
                    .controller
                    .session
                    .snapshot()
                    .note("lead", "n_chuang")
                    .is_some_and(|n| n.end_tick == 1440);
                let track_ok = self
                    .cache
                    .check_cache
                    .as_ref()
                    .is_some_and(|c| c.track_passed);
                let verified = self.receipt.last_degraded_run.is_some();
                let all_degraded = self
                    .cache
                    .receipt_plan
                    .as_ref()
                    .is_some_and(|p| p.applicable_count == 0 && p.degraded_count > 0);
                self.step_action_row(
                    ui,
                    "在中点拆分「窗」，看超出的点",
                    shortened,
                    !shortened,
                    101,
                    ctx,
                );
                self.step_action_row(
                    ui,
                    "验证不缩放（不改数据）",
                    verified,
                    all_degraded,
                    102,
                    ctx,
                );
                self.step_action_row(
                    ui,
                    "按比例收进音符时长",
                    shortened && track_ok,
                    shortened && !track_ok,
                    103,
                    ctx,
                );
            }
        }
    }

    pub(super) fn action_row(
        &mut self,
        ui: &mut egui::Ui,
        label: &str,
        enabled: bool,
        action: impl FnOnce(&mut Self, &egui::Context),
        ctx: &egui::Context,
    ) {
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            let w = (ui.available_width() - 24.0).max(120.0);
            let (rect, resp) = ui.allocate_exact_size(
                Vec2::new(w, 28.0),
                if enabled {
                    egui::Sense::click()
                } else {
                    egui::Sense::hover()
                },
            );
            let (fill, stroke, txt_col) = if !enabled {
                (
                    Color32::from_rgb(25, 30, 40),
                    Color32::from_rgb(46, 54, 70),
                    Color32::from_rgb(124, 135, 156),
                )
            } else if resp.hovered() {
                (Color32::from_rgb(40, 48, 64), BORDER_CONTROL, TEXT_PRIMARY)
            } else {
                (Color32::from_rgb(30, 37, 51), BORDER_SUBTLE, TEXT_PRIMARY)
            };
            ui.painter().rect_filled(rect, CornerRadius::same(4), fill);
            ui.painter().rect_stroke(
                rect,
                CornerRadius::same(4),
                Stroke::new(1.0, stroke),
                StrokeKind::Inside,
            );
            ui.painter()
                .with_clip_rect(rect.shrink2(Vec2::new(8.0, 0.0)))
                .text(
                    Pos2::new(rect.left() + 10.0, rect.center().y),
                    Align2::LEFT_CENTER,
                    label,
                    sans_font(11.5),
                    txt_col,
                );
            if enabled && resp.clicked() {
                action(self, ctx);
            }
        });
        ui.add_space(4.0);
    }

    pub(super) fn step_action_row(
        &mut self,
        ui: &mut egui::Ui,
        label: &str,
        done: bool,
        enabled: bool,
        step_id: u32,
        ctx: &egui::Context,
    ) {
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            let w = (ui.available_width() - 12.0).max(120.0);
            let (rect, resp) = ui.allocate_exact_size(
                Vec2::new(w, 27.0),
                if enabled && !done {
                    egui::Sense::click()
                } else {
                    egui::Sense::hover()
                },
            );
            self.ui_hit_rects.insert(format!("step_{step_id}"), rect);
            // 三态严格区分：✓ 已完成（低亮灰金）/ ▸ 当前可做（亮金细边）/ ○ 未解锁（灰边灰字）
            let (fill, stroke, txt_col, icon_col) = if done {
                (
                    Color32::from_rgb(32, 36, 44),
                    Color32::from_rgb(78, 72, 50),
                    Color32::from_rgb(182, 174, 148),
                    HUMAN_GOLD.gamma_multiply(0.8),
                )
            } else if enabled {
                (
                    Color32::from_rgb(40, 42, 44),
                    HUMAN_GOLD_DIM,
                    TEXT_PRIMARY,
                    HUMAN_GOLD,
                )
            } else {
                (
                    Color32::from_rgb(24, 29, 39),
                    Color32::from_rgb(46, 54, 70),
                    Color32::from_rgb(128, 139, 160),
                    Color32::from_rgb(110, 121, 142),
                )
            };
            ui.painter().rect_filled(rect, CornerRadius::same(5), fill);
            ui.painter().rect_stroke(
                rect,
                CornerRadius::same(5),
                Stroke::new(if !done && enabled { 1.3 } else { 1.0 }, stroke),
                StrokeKind::Inside,
            );
            let ic = Pos2::new(rect.left() + 14.0, rect.center().y);
            if done {
                ui.painter().add(egui::Shape::line(
                    vec![
                        Pos2::new(ic.x - 4.5, ic.y + 0.5),
                        Pos2::new(ic.x - 1.2, ic.y + 3.8),
                        Pos2::new(ic.x + 5.0, ic.y - 3.5),
                    ],
                    Stroke::new(1.8, icon_col),
                ));
            } else if enabled {
                ui.painter().add(egui::Shape::convex_polygon(
                    vec![
                        Pos2::new(ic.x - 2.5, ic.y - 4.5),
                        Pos2::new(ic.x + 3.5, ic.y),
                        Pos2::new(ic.x - 2.5, ic.y + 4.5),
                    ],
                    icon_col,
                    Stroke::NONE,
                ));
            } else {
                ui.painter()
                    .circle_stroke(ic, 3.6, Stroke::new(1.2, icon_col));
            }
            let text_x = rect.left() + 27.0;
            ui.painter()
                .with_clip_rect(Rect::from_min_max(
                    Pos2::new(text_x, rect.top()),
                    Pos2::new(rect.right() - 4.0, rect.bottom()),
                ))
                .text(
                    Pos2::new(text_x, rect.center().y),
                    Align2::LEFT_CENTER,
                    label,
                    sans_font(11.5),
                    txt_col,
                );
            if enabled && !done && resp.clicked() {
                match (self.scene, step_id) {
                    (DemoScene::SplitMerge, 1..=4) => self.split_merge_scene_action(step_id, ctx),
                    (DemoScene::OutOfRange, 101) => self.out_of_range_split(ctx),
                    (DemoScene::OutOfRange, 102) => self.run_all_degraded_to_prove_zero_edge(ctx),
                    (DemoScene::OutOfRange, 103) => self.rescale_all_degraded(ctx),
                    _ => {}
                }
            }
        });
        ui.add_space(4.0);
    }
}
fn scene_tip(ui: &mut egui::Ui, text: &str) {
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        let w = (ui.available_width() - 14.0).max(110.0);
        ui.vertical(|ui| {
            ui.set_width(w);
            ui.add(egui::Label::new(rich(text, 11.0, TEXT_MUTED)).wrap());
        });
    });
    ui.add_space(6.0);
}
