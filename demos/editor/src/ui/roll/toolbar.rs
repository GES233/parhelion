use super::*;
use parhelion_app::MeterMap;

impl Editor {
    pub(super) fn draw_preview_banner(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        pin: parhelion_app::HistoryPin,
        snap: &SessionSnapshot,
        _ctx: &egui::Context,
    ) {
        let _ = snap;
        ui.painter().rect_filled(
            rect.translate(Vec2::new(0.0, 3.0)),
            cr(8.0),
            Color32::from_rgba_unmultiplied(0, 0, 0, 100),
        );
        ui.painter()
            .rect_filled(rect, cr(8.0), Color32::from_rgb(28, 35, 50));
        ui.painter().rect_stroke(
            rect,
            cr(8.0),
            Stroke::new(1.2, SKY.gamma_multiply(0.75)),
            StrokeKind::Inside,
        );
        let label = self
            .cache
            .history
            .node(pin.value())
            .map(|n| history_label_zh(n.label.as_deref()))
            .unwrap_or("历史节点");
        let text_rect = Rect::from_min_max(
            rect.left_top(),
            Pos2::new(rect.right() - 322.0, rect.bottom()),
        )
        .shrink2(Vec2::new(14.0, 0.0));
        let tp = ui.painter().with_clip_rect(text_rect);
        tp.text(
            Pos2::new(text_rect.left(), rect.top() + 17.0),
            Align2::LEFT_CENTER,
            format!("只读预览「{label}」"),
            semi_font(12.5),
            SKY,
        );
        tp.text(
            Pos2::new(text_rect.left(), rect.top() + 35.0),
            Align2::LEFT_CENTER,
            "正在查看历史快照，当前工程未改动",
            sans_font(10.5),
            TEXT_SECONDARY,
        );
        let mut ui_row = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(Rect::from_min_max(
                    Pos2::new(rect.right() - 314.0, rect.top()),
                    rect.right_bottom(),
                ))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        ui_row.spacing_mut().item_spacing.x = 8.0;
        let re = button_styled(&mut ui_row, "退出预览，回到现在 (Esc)", true, true, true);
        self.ui_hit_rects.insert("preview_exit".to_owned(), re.rect);
        if re.clicked() {
            self.preview_node = None;
        }
        if small_button(&mut ui_row, "跳到此版本编辑", true)
            .on_hover_text(
                "把编辑位置移动到此历史版本（不新增历史边）；只想看看请点左侧「退出预览」或 Esc",
            )
            .clicked()
        {
            let target = pin;
            self.preview_node = None;
            let result = self.controller.session.jump_to(self.displayed_pin, target);
            if result.is_ok() {
                self.displayed_pin = self.controller.session.history_pin();
                self.sync_after_history_change();
            }
            self.report_edit(result, "已跳到所选历史版本继续编辑（未新增历史边）");
        }
    }

    pub(super) fn draw_roll_toolbar(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        _ctx: &egui::Context,
    ) {
        ui.painter().rect_filled(rect, 0.0, PANEL_BG);
        ui.painter().line_segment(
            [
                Pos2::new(rect.left(), rect.bottom() - 0.5),
                Pos2::new(rect.right(), rect.bottom() - 0.5),
            ],
            Stroke::new(1.0, BORDER_SUBTLE),
        );
        // 三档宽度自适应，保证窗口最小宽度 1120（中央区 566 逻辑点）时仍不重叠：
        // full: >=800，compact: 660..800（去快捷键角标与「吸附」字样），tiny: <660（收起对半拆/合并小按钮）。
        let w = rect.width();
        let compact = w < 800.0;
        let tiny = w < 660.0;
        let margin_x = if compact { 5.0 } else { 8.0 };
        let gap = if compact { 4.0 } else { 5.0 };
        let mut row = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect.shrink2(Vec2::new(margin_x, 3.0)))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        row.spacing_mut().item_spacing.x = gap;

        for (tool, icon, label, shortcut, tip) in [
            (
                ToolMode::Select,
                Icon::Select,
                "选择",
                "V",
                "选择工具（V）· 拖动空白框选 · Ctrl/Shift 加选 · Ctrl+A 全选 · 中键或 Alt+拖动平移",
            ),
            (
                ToolMode::DrawPitch,
                Icon::Pencil,
                "手绘",
                "B",
                "手绘音高工具（B）· 在音符上拖动写出弯音",
            ),
            (
                ToolMode::Split,
                Icon::Split,
                "拆分",
                "S",
                "拆分工具（S）· 悬停看切点，点击拆分",
            ),
        ] {
            let tresp = tool_button(
                &mut row,
                icon,
                label,
                shortcut,
                self.panels.tool == tool,
                tip,
                !compact,
            );
            let key = match tool {
                ToolMode::Select => "tool_select",
                ToolMode::DrawPitch => "tool_draw",
                ToolMode::Split => "tool_split",
            };
            self.ui_hit_rects.insert(key.to_owned(), tresp.rect);
            if tresp.clicked() {
                self.panels.tool = tool;
            }
        }

        if !tiny {
            row.separator();
            let rs = small_button(
                &mut row,
                "对半拆",
                self.editing.selected.len() == 1 && self.preview_node.is_none(),
            )
            .on_hover_text("在选中音符中点直接拆分；若会导致手调暂停发声才先出预检");
            self.ui_hit_rects.insert("split_btn".to_owned(), rs.rect);
            if rs.clicked() {
                self.split_selected_midpoint();
            }
            let rm = small_button(
                &mut row,
                "合并",
                !self.editing.selected.is_empty() && self.preview_node.is_none(),
            )
            .on_hover_text("合并所选相邻音符；单选时与下一相邻音符合并（M）。仅影响发声时才先预检");
            self.ui_hit_rects.insert("merge_btn".to_owned(), rm.rect);
            if rm.clicked() {
                self.merge_selection_or_next();
            }
        }

        row.separator();
        if !compact {
            row.label(rich("吸附", 11.0, TEXT_MUTED));
        }
        egui::ComboBox::from_id_salt("snap_combo")
            .selected_text(rich(snap_label(self.view.snap), 11.5, TEXT_PRIMARY))
            .width(if compact { 52.0 } else { 58.0 })
            .show_ui(&mut row, |ui| {
                for tick in [60u64, 120, 240, 480] {
                    ui.selectable_value(&mut self.view.snap, tick, snap_label(tick));
                }
            });

        let eye = icons::icon_button(
            &mut row,
            if self.view.show_other_tracks {
                Icon::Eye
            } else {
                Icon::EyeOff
            },
            if self.view.show_other_tracks {
                "隐藏其他轨道的参考音符（仅作对照，不可在此轨编辑）"
            } else {
                "显示其他轨道的参考音符（仅作对照，不可在此轨编辑）"
            },
            true,
            self.view.show_other_tracks,
        );
        self.ui_hit_rects
            .insert("view_other_tracks".to_owned(), eye.rect);
        if eye.clicked() {
            self.view.show_other_tracks = !self.view.show_other_tracks;
        }

        row.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = gap;
            let hbtn = button_styled(
                ui,
                if compact {
                    "历史".to_owned()
                } else {
                    format!("历史 ({})", self.cache.history.len())
                },
                self.panels.history_open,
                true,
                false,
            )
            .on_hover_text(format!(
                "打开/收起历史分支（共 {} 个版本）",
                self.cache.history.len()
            ));
            self.ui_hit_rects
                .insert("history_btn".to_owned(), hbtn.rect);
            if hbtn.clicked() {
                self.panels.history_open = !self.panels.history_open;
                if self.panels.history_open {
                    self.cache.history.focus_current();
                }
            }
            if button_styled(ui, "诊断", self.panels.developer_mode, true, false)
                .on_hover_text("显示手调摘要短码、版本编号与原始校验计数（开发者诊断）")
                .clicked()
            {
                self.panels.developer_mode = !self.panels.developer_mode;
            }
            if small_button(ui, "+", true)
                .on_hover_text("放大横向时间轴（也可 Ctrl+滚轮）")
                .clicked()
            {
                self.view.auto_fit_view = false;
                self.view.px_per_beat =
                    (self.view.px_per_beat * 1.18).clamp(PX_PER_BEAT_MIN, PX_PER_BEAT_MAX);
            }
            ui.label(rich(
                format!(
                    "{}%",
                    (self.view.px_per_beat / PX_PER_BEAT_DEFAULT * 100.0).round() as i32
                ),
                11.0,
                TEXT_MUTED,
            ))
            .on_hover_text("横向缩放百分比（Ctrl+滚轮围绕鼠标位置缩放）");
            if small_button(ui, "-", true)
                .on_hover_text("缩小横向时间轴（也可 Ctrl+滚轮）")
                .clicked()
            {
                self.view.auto_fit_view = false;
                self.view.px_per_beat =
                    (self.view.px_per_beat / 1.18).clamp(PX_PER_BEAT_MIN, PX_PER_BEAT_MAX);
            }
            if icons::icon_button(ui, Icon::Fit, "适应乐句宽度与音高范围", true, false).clicked()
            {
                self.view.auto_fit_view = true;
            }
        });
    }

    pub(super) fn draw_gesture_banner(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        _ctx: &egui::Context,
    ) {
        let Some(pending) = &self.editing.pending_gesture else {
            return;
        };
        let risky = pending.preview.non_effective_pins_after > 0;
        let accent = if risky { HUMAN_GOLD } else { SKY };
        let p = ui.painter();
        p.rect_filled(
            rect.translate(Vec2::new(0.0, 4.0)),
            cr(8.0),
            Color32::from_rgba_unmultiplied(0, 0, 0, 110),
        );
        p.rect_filled(rect, cr(8.0), Color32::from_rgb(28, 35, 50));
        p.rect_stroke(rect, cr(8.0), Stroke::new(1.2, accent), StrokeKind::Inside);
        p.rect_filled(
            Rect::from_min_max(
                Pos2::new(rect.left() + 1.0, rect.top() + 8.0),
                Pos2::new(rect.left() + 4.0, rect.bottom() - 8.0),
            ),
            0.0,
            accent,
        );

        let text_rect = Rect::from_min_max(
            rect.left_top(),
            Pos2::new(rect.right() - 228.0, rect.bottom()),
        )
        .shrink2(Vec2::new(14.0, 0.0));
        let tp = p.with_clip_rect(text_rect);
        tp.text(
            Pos2::new(text_rect.left(), rect.top() + 16.0),
            Align2::LEFT_CENTER,
            format!("操作影响预览 · 尚未修改乐谱（{}）", pending.title),
            semi_font(12.0),
            accent,
        );
        let summary = if pending.preview.pins_before == 0 {
            "当前轨道还没有手调 · 确认后仅记录结构修改".to_owned()
        } else {
            let total = pending.preview.pins_before;
            let paused = pending.preview.non_effective_pins_after.min(total);
            let ok = total - paused;
            format!("共 {total} 笔手调：{ok} 笔不受影响，{paused} 笔将暂停发声")
        };
        tp.text(
            Pos2::new(text_rect.left(), rect.top() + 38.0),
            Align2::LEFT_CENTER,
            summary,
            semi_font(12.5),
            TEXT_PRIMARY,
        );
        tp.text(
            Pos2::new(text_rect.left(), rect.top() + 57.0),
            Align2::LEFT_CENTER,
            if risky {
                "原数据不截断、不删除；执行后可在对账单逐项确认"
            } else {
                "纯函数预演结果，点确认后才会写入乐谱"
            },
            sans_font(11.0),
            TEXT_SECONDARY,
        );

        let confirm_label = match &pending.request {
            parhelion_app::GestureRequest::Merge { .. } => {
                if risky {
                    "仍要合并并查看对账"
                } else {
                    "确认合并"
                }
            }
            parhelion_app::GestureRequest::Split { .. } => {
                if risky {
                    "仍要拆分并查看影响"
                } else {
                    "确认拆分"
                }
            }
            parhelion_app::GestureRequest::DragAcross { .. } => "确认移动",
        };
        let btn_rect = Rect::from_min_max(
            Pos2::new(rect.right() - 220.0, rect.top()),
            rect.right_bottom(),
        );
        let mut row = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(btn_rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        row.set_clip_rect(btn_rect);
        row.spacing_mut().item_spacing.x = 8.0;
        let rc = button_styled(&mut row, confirm_label, true, true, true);
        self.ui_hit_rects
            .insert("preflight_confirm".to_owned(), rc.rect);
        if rc.clicked() {
            self.confirm_pending_gesture();
        }
        let rx = small_button(&mut row, "取消", true);
        self.ui_hit_rects
            .insert("preflight_cancel".to_owned(), rx.rect);
        if rx.clicked() {
            self.editing.pending_gesture = None;
        }
    }

    pub(super) fn draw_ruler(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        geom: &TimelineGeom,
        _ctx: &egui::Context,
        snap: &SessionSnapshot,
    ) {
        let painter = ui.painter().clone();
        painter.rect_filled(rect, 0.0, PANEL_BG);
        painter.line_segment(
            [
                Pos2::new(rect.left(), rect.bottom() - 0.5),
                Pos2::new(rect.right(), rect.bottom() - 0.5),
            ],
            Stroke::new(1.0, BORDER_SUBTLE),
        );
        let gutter = Rect::from_min_max(rect.left_top(), Pos2::new(geom.left, rect.bottom()));
        painter.rect_filled(gutter, 0.0, PANEL_BG);
        painter.line_segment(
            [
                Pos2::new(geom.left - 0.5, rect.top()),
                Pos2::new(geom.left - 0.5, rect.bottom()),
            ],
            Stroke::new(1.0, BORDER_SUBTLE),
        );
        // 卷帘内直接标出当前编辑轨（与侧栏同一强调色），避免把其他轨的参考音符当成可编辑对象。
        let accent = track_accent_for(snap, &self.editing.track);
        let gp = painter.with_clip_rect(gutter);
        gp.circle_filled(
            Pos2::new(gutter.left() + 8.0, rect.top() + 11.0),
            2.2,
            accent,
        );
        gp.text(
            Pos2::new(gutter.left() + 13.0, rect.top() + 11.0),
            Align2::LEFT_CENTER,
            track_display_name(snap, &self.editing.track),
            semi_font(9.5),
            TEXT_PRIMARY,
        );
        gp.text(
            Pos2::new(gutter.left() + 8.0, rect.bottom() - 9.0),
            Align2::LEFT_CENTER,
            "小节 · 拍",
            sans_font(9.0),
            TEXT_MUTED,
        );

        let clip = Rect::from_min_max(
            Pos2::new(geom.left, rect.top()),
            Pos2::new(geom.right, rect.bottom()),
        );
        let p = painter.with_clip_rect(clip);
        let tick_start = geom.x_to_tick(geom.left).floor() as i64;
        let tick_end = geom.x_to_tick(geom.right).ceil() as i64;

        // 小节线与拍刻度来自当前工程拍号事件，小节号随变拍累计，不再固定 4/4。
        let meter = MeterMap::new(snap.timeline.tpqn.max(1), &snap.timeline.time_sigs).ok();
        if let Some(meter) = &meter {
            let include_beats = geom.px_per_tick * 480.0 >= 30.0;
            let lines = meter.lines_in_range(
                tick_start.max(0) as f64,
                tick_end.max(0) as f64,
                include_beats,
                4096,
            );
            for (tick, bar_line, bar_no) in lines {
                let x = geom.tick_to_x(tick).round();
                p.line_segment(
                    [
                        Pos2::new(
                            x,
                            if bar_line {
                                rect.top() + 20.0
                            } else {
                                rect.bottom() - 7.0
                            },
                        ),
                        Pos2::new(x, rect.bottom()),
                    ],
                    Stroke::new(1.0, if bar_line { GRID_BAR } else { GRID_BEAT }),
                );
                if bar_line {
                    let label = bar_no.to_string();
                    let sig_offset = 6.0 + label.len() as f32 * 8.0 + 4.0;
                    p.text(
                        Pos2::new(x + 6.0, rect.top() + 14.0),
                        Align2::LEFT_CENTER,
                        &label,
                        semi_font(12.5),
                        TEXT_PRIMARY,
                    );
                    let next_t = meter.bar_start_tick_f64(bar_no.saturating_add(1));
                    let next_x = geom.tick_to_x(next_t);
                    if geom.px_per_tick * 480.0 >= 22.0
                        && next_x - x >= sig_offset + 40.0
                        && let Some((_, sig)) =
                            snap.timeline.time_sigs.iter().find(|(b, _)| *b == bar_no)
                    {
                        p.text(
                            Pos2::new(x + sig_offset, rect.top() + 14.0),
                            Align2::LEFT_CENTER,
                            format!("{}/{}", sig.0, sig.1),
                            sans_font(11.0),
                            SKY,
                        );
                    }
                }
            }
        }

        if geom.px_per_tick * self.view.snap as f32 >= 14.0 {
            let sub = self.view.snap.max(60) as i64;
            let start_sub = (tick_start.max(0) / sub) * sub;
            for tick in (start_sub..=tick_end.max(0)).step_by(sub as usize) {
                if tick % 480 == 0 {
                    continue;
                }
                let x = geom.tick_to_x(tick as f64).round();
                p.line_segment(
                    [
                        Pos2::new(x, rect.bottom() - 4.0),
                        Pos2::new(x, rect.bottom()),
                    ],
                    Stroke::new(1.0, BORDER_CONTROL.gamma_multiply(0.5)),
                );
            }
        }

        // 全局 tempo 事件只在标尺下缘画小菱形标记，不压小节与拍数字。
        for event in &snap.timeline.tempo_events {
            let x = geom.tick_to_x(event.tick as f64).round();
            if x < geom.left - 6.0 || x > geom.right + 6.0 {
                continue;
            }
            let cy = rect.bottom() - 5.0;
            let diamond = vec![
                Pos2::new(x, cy - 3.5),
                Pos2::new(x + 3.5, cy),
                Pos2::new(x, cy + 3.5),
                Pos2::new(x - 3.5, cy),
            ];
            p.add(Shape::convex_polygon(diamond, SKY, Stroke::NONE));
        }

        let hit_rect = Rect::from_min_max(
            Pos2::new(geom.left, rect.top()),
            Pos2::new(geom.right, rect.bottom()),
        );
        let hit = ui.interact(
            hit_rect,
            ui.id().with("ruler_seek"),
            Sense::click_and_drag(),
        );
        let hover_text = if hit.hovered()
            && let Some(pos) = ui.input(|i| i.pointer.hover_pos())
        {
            let t = geom.x_to_tick(pos.x).max(0.0);
            meter.as_ref().map(|m| {
                let p = m.position_at_tick_f64(t);
                let sig = m.sig_at_bar(p.bar);
                let bpm_text = parhelion_app::TempoMap::from_timeline(
                    &snap.timeline,
                    crate::DEFAULT_BPM_MILLI,
                )
                .map(|tm| {
                    format!(
                        "{:.1} BPM",
                        tm.milli_bpm_at(t.round() as i64) as f64 / 1000.0
                    )
                })
                .unwrap_or_else(|_| "未设置".to_owned());
                format!(
                    "第 {} 小节 第 {} 拍 · 拍号 {}/{} · 速度 {bpm_text} · tick ≈ {}",
                    p.bar,
                    p.beat,
                    sig.0,
                    sig.1,
                    t.round()
                )
            })
        } else {
            None
        };
        let hit = if let Some(text) = hover_text {
            hit.on_hover_text(text)
        } else {
            hit
        };
        if (hit.clicked() || hit.dragged())
            && let Some(pos) = ui.input(|i| i.pointer.interact_pos())
        {
            let tick = (geom.x_to_tick(pos.x) / 60.0).round().max(0.0) * 60.0;
            self.playback.cursor_tick = tick as u64;
            if self.playback.player.state() != PlaybackState::Idle {
                self.playback.player.stop();
                self.playback.was_playing = false;
                self.toggle_playback();
            }
        }

        let play_tick = self
            .playhead_tick()
            .unwrap_or(self.playback.cursor_tick as f64);
        let px = geom.tick_to_x(play_tick).round();
        if px >= geom.left && px <= geom.right {
            painter.line_segment(
                [
                    Pos2::new(px, rect.top() + 5.0),
                    Pos2::new(px, rect.bottom()),
                ],
                Stroke::new(1.4, PLAYHEAD),
            );
            let tri = vec![
                Pos2::new(px - 4.5, rect.top()),
                Pos2::new(px + 4.5, rect.top()),
                Pos2::new(px, rect.top() + 5.5),
            ];
            painter.add(Shape::convex_polygon(tri, PLAYHEAD, Stroke::NONE));
        }
    }
}
