use crate::*;

pub(crate) struct ChromeLayout {
    pub top: Rect,
    pub status: Rect,
    pub left: Rect,
    pub right: Rect,
    pub center: Rect,
}

pub(crate) fn compute_chrome_layout(screen: Rect, sequence_capture: bool) -> ChromeLayout {
    let top_h = 56.0;
    let status_h = if sequence_capture { 62.0 } else { 26.0 };
    let left_w = 214.0;
    let right_w = 340.0;
    let body_top = top_h;
    let body_bottom = screen.bottom() - status_h;
    let left = Rect::from_min_max(
        Pos2::new(screen.left(), body_top),
        Pos2::new(screen.left() + left_w, body_bottom),
    );
    let right = Rect::from_min_max(
        Pos2::new(screen.right() - right_w, body_top),
        Pos2::new(screen.right(), body_bottom),
    );
    ChromeLayout {
        top: Rect::from_min_max(screen.left_top(), Pos2::new(screen.right(), top_h)),
        status: Rect::from_min_max(Pos2::new(screen.left(), body_bottom), screen.right_bottom()),
        center: Rect::from_min_max(
            Pos2::new(left.right(), body_top),
            Pos2::new(right.left(), body_bottom),
        ),
        left,
        right,
    }
}

impl Editor {
    pub(crate) fn draw_top_bar(
        &mut self,
        parent: &mut egui::Ui,
        rect: Rect,
        ctx: &egui::Context,
        snapshot: &SessionSnapshot,
    ) {
        parent.painter().rect_filled(rect, 0.0, CHROME_BG);
        let mut ui = parent.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        ui.set_clip_rect(rect);
        let ui = &mut ui;
        let narrow = rect.width() < 1300.0;
        {
            ui.painter().line_segment(
                [
                    Pos2::new(ui.max_rect().left(), ui.max_rect().bottom() - 0.5),
                    Pos2::new(ui.max_rect().right(), ui.max_rect().bottom() - 0.5),
                ],
                Stroke::new(1.0, BORDER_SUBTLE),
            );
            ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    // 品牌符号与标题
                    let (logo_rect, _) = ui.allocate_exact_size(Vec2::new(30.0, 30.0), egui::Sense::hover());
                    draw_logo(ui.painter(), logo_rect);
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.add_space(5.0);
                        ui.label(rich_semi("Parhelion", 16.0, TEXT_PRIMARY));
                    });
                    if !narrow {
                        ui.label(rich("· 幻日调声台", 12.0, TEXT_SECONDARY));
                    }
                    ui.add_space(8.0);
                    ui.separator();

                    // 撤销 / 重做（带人类可读下一步说明）
                    let nodes = &self.cache.history;
                    let cursor_val = self.controller.session.history_pin().value();
                    let undo_tip = nodes
                        .node(cursor_val.saturating_sub(1))
                        .map(|n| format!("撤销回「{}」（Ctrl+Z）", history_label_zh(n.label.as_deref())))
                        .unwrap_or_else(|| "撤销（Ctrl+Z）".to_owned());
                    let redo_tip = if snapshot.can_redo {
                        let next_label = nodes
                            .node(cursor_val + 1)
                            .map(|n| history_label_zh(n.label.as_deref()));
                        format!("重做「{}」（Ctrl+Y）", next_label.unwrap_or("下一步"))
                    } else {
                        "没有可重做的记录".to_owned()
                    };
                    if icons::icon_button(ui, Icon::Undo, &undo_tip, snapshot.can_undo && self.preview_node.is_none(), false)
                        .clicked()
                    {
                        self.undo(ctx);
                    }
                    if icons::icon_button(ui, Icon::Redo, &redo_tip, snapshot.can_redo && self.preview_node.is_none(), false)
                        .clicked()
                    {
                        self.redo(ctx);
                    }

                    ui.separator();
                    // 走带：回到开头、播放/暂停、停止、时间码、工程速度
                    if icons::icon_button(ui, Icon::Reset, "回到乐句开头（播放起点归零）", true, false).clicked() {
                        self.playback.player.stop();
                        self.playback.cursor_tick = 0;
                        self.playback.was_playing = false;
                    }
                    let playing = self.playback.player.state() == PlaybackState::Playing;
                    let rendering = self.playback.player.state() == PlaybackState::Rendering;
                    let play_rect_size = Vec2::new(72.0, 32.0);
                    let (play_rect, play_resp) = ui.allocate_exact_size(play_rect_size, egui::Sense::click());
                    let fill = if playing {
                        Color32::from_rgb(62, 52, 32)
                    } else {
                        Color32::from_rgb(38, 46, 62)
                    };
                    let stroke = if playing {
                        Stroke::new(1.0, HUMAN_GOLD)
                    } else if play_resp.hovered() {
                        Stroke::new(1.0, HUMAN_GOLD_DIM)
                    } else {
                        Stroke::new(1.0, BORDER_CONTROL)
                    };
                    ui.painter().rect_filled(play_rect, CornerRadius::same(4), fill);
                    ui.painter().rect_stroke(play_rect, CornerRadius::same(4), stroke, StrokeKind::Inside);
                    let icon = if playing { Icon::Pause } else { Icon::Play };
                    icons::draw_icon(
                        ui.painter(),
                        Rect::from_center_size(Pos2::new(play_rect.left() + 16.0, play_rect.center().y), Vec2::splat(15.0)),
                        icon,
                        HUMAN_GOLD,
                    );
                    let label = if playing {
                        "暂停"
                    } else if rendering {
                        "取消"
                    } else {
                        "试听"
                    };
                    ui.painter().text(
                        Pos2::new(play_rect.left() + 30.0, play_rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        label,
                        semi_font(12.5),
                        if rendering { TEXT_SECONDARY } else { TEXT_PRIMARY },
                    );
                    if rendering {
                        // 1.4s 低对比斜纹细进度条：状态化区域指示，不弹模态遮罩。
                        let t = self.now_seconds(ctx);
                        let phase = ((t * 2.5) % 1.0) as f32;
                        let bar_w = play_rect.width() - 8.0;
                        let sx = play_rect.left() + 4.0 + phase * bar_w * 0.6;
                        ui.painter().line_segment(
                            [
                                Pos2::new(sx, play_rect.bottom() - 3.0),
                                Pos2::new((sx + 18.0).min(play_rect.right() - 4.0), play_rect.bottom() - 3.0),
                            ],
                            Stroke::new(2.0, HUMAN_GOLD_DIM),
                        );
                    }
                    self.ui_hit_rects.insert("play".to_owned(), play_rect);
                    if play_resp
                        .on_hover_text("试听 / 暂停（Space）· 播放起点为标尺处的象牙白播放线")
                        .clicked()
                    {
                        self.toggle_playback(ctx);
                    }
                    if icons::icon_button(ui, Icon::Stop, "停止并保留当前播放位置", playing || rendering, false).clicked() {
                        self.toggle_playback(ctx);
                    }

                    let playhead_ticks = self
                        .playhead_tick()
                        .unwrap_or(self.playback.cursor_tick as f64);
                    let view_timeline = &self.display_snapshot().timeline;
                    let meter = MeterMap::new(
                        view_timeline.tpqn.max(1),
                        &view_timeline.time_sigs,
                    )
                    .ok();
                    let (bar_no, beat_in_bar, sub_beats) = meter
                        .as_ref()
                        .map(|m| {
                            let pos = m.position_at_tick_f64(playhead_ticks);
                            (pos.bar, pos.beat, (pos.fraction * 100.0).floor() as u64)
                        })
                        .unwrap_or((1, 1, 0));
                    let current_sig = meter
                        .as_ref()
                        .map(|m| m.sig_at_bar(bar_no))
                        .unwrap_or((4, 4));
                    let timecode = format!("{bar_no:02}.{beat_in_bar:02}.{sub_beats:02}");
                    let (tc_rect, _) = ui.allocate_exact_size(Vec2::new(86.0, 30.0), egui::Sense::hover());
                    ui.painter().rect_filled(tc_rect, CornerRadius::same(4), WELL_BG);
                    ui.painter().rect_stroke(tc_rect, CornerRadius::same(4), Stroke::new(1.0, BORDER_SUBTLE), StrokeKind::Inside);
                    text_center(ui.painter(), tc_rect, &timecode, mono_font(14.0), TEXT_PRIMARY);

                    ui.add_space(6.0);
                    ui.label(rich("BPM", 11.0, TEXT_MUTED));
                    let mut bpm_val = self.playback.bpm_draft.unwrap_or_else(|| self.project_bpm());
                    let bpm_resp = ui.add_enabled(
                        self.preview_node.is_none(),
                        egui::DragValue::new(&mut bpm_val)
                            .range(40.0..=220.0)
                            .speed(0.5)
                            .max_decimals(1)
                            .min_decimals(0),
                    );
                    self.ui_hit_rects.insert("bpm_control".to_owned(), bpm_resp.rect);
                    let changed = bpm_resp.changed();
                    let commit_now = bpm_resp.drag_stopped()
                        || (changed && !bpm_resp.dragged())
                        || (bpm_resp.lost_focus() && self.playback.bpm_draft.is_some());
                    if changed {
                        self.playback.bpm_draft = Some(bpm_val);
                    }
                    if commit_now && let Some(val) = self.playback.bpm_draft.take() {
                        let milli = (val * 1000.0).round().max(1.0) as u64;
                        if milli != self.project_bpm_milli() {
                            let result = self
                                .controller
                                .session
                                .set_tempo_milli_bpm(self.displayed_pin, milli);
                            self.report_edit(
                                result,
                                format!("工程速度已设为 {val:.1} BPM（一次编辑记 1 步历史）"),
                                ctx,
                            );
                        }
                    }
                    bpm_resp.on_hover_text("初始工程速度（tick 0）：拖动时只预览数值，松手（或输入后回车/失焦）写入一次历史，可撤销；分段速度请点右侧拍号按钮");
                    let sig_btn = ui.button(rich(
                        format!("{}/{}", current_sig.0, current_sig.1),
                        12.0,
                        TEXT_SECONDARY,
                    ));
                    self.ui_hit_rects
                        .insert("time_sig_button".to_owned(), sig_btn.rect);
                    if sig_btn
                        .on_hover_text("当前位置拍号 · 点击编辑工程分段速度与拍号事件")
                        .clicked()
                    {
                        self.open_timeline_editor_synced();
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(10.0);
                        ui.menu_button("示例", |ui| {
                            for scene in DemoScene::ALL {
                                let label = match scene {
                                    DemoScene::Studio => "风吹过窗边的云（完整示例）",
                                    _ => scene.title(),
                                };
                                if ui.button(label).clicked() {
                                    self.load_scene(scene, ctx);
                                    ui.close_menu();
                                }
                            }
                        });
                        ui.menu_button("生成归档", |ui| self.generated_archive_menu(ui, ctx));
                        ui.menu_button("执行依赖", |ui| self.execution_dependencies_menu(ui, ctx));
                        // 最右侧：保存 / 打开 / 导出 WAV
                        let export_r = ui.add_enabled(
                            self.playback.player.has_rendered_audio(),
                            egui::Button::new(rich("导出 WAV", 12.0, TEXT_SECONDARY)),
                        );
                        let export_rect = export_r.rect;
                        if export_r
                            .on_hover_text("导出最近一次试听渲染的 48kHz 立体声 PCM WAV")
                            .clicked()
                        {
                            self.export_wav_now(ctx);
                        }
                        let open_r = ui.button(rich("打开", 12.0, TEXT_SECONDARY));
                        let open_rect = open_r.rect;
                        if open_r.clicked() {
                            self.files.file_path_input = self.files.project_path.clone();
                            self.files.file_modal = Some(FileModalMode::Open);
                        }
                        let save_r = ui
                            .button(rich("保存", 12.0, TEXT_SECONDARY))
                            .on_hover_text(format!("保存工程 JSON（含手调与冲突状态）· {}", self.files.project_path));
                        let save_rect = save_r.rect;
                        if save_r.clicked() {
                            self.save_project_now(ctx);
                        }
                        self.ui_hit_rects.insert("open_btn".to_owned(), open_rect);
                        self.ui_hit_rects.insert("save_btn".to_owned(), save_rect);
                        self.ui_hit_rects.insert("export_wav_btn".to_owned(), export_rect);
                        if ui
                            .button(rich("另存为", 12.0, TEXT_SECONDARY))
                            .on_hover_text("另存工程 JSON 路径或导出 MIDI…")
                            .clicked()
                        {
                            self.files.file_path_input = self.files.project_path.clone();
                            self.files.file_modal = Some(FileModalMode::SaveAs);
                        }

                        ui.separator();
                        // 音色与基底唱法：都走当前轨图参数/节点修改（G1 图历史，一次手势一条边）
                        let voice_body_change = {
                            let displayed = self.preview_node.as_ref().map_or(snapshot, |(_, preview)| preview);
                            displayed.track(&self.editing.track).and_then(|track| {
                                let current_body = self.controller.voice_body_for(track, self.playback.voice_body);
                                let mut selected_body = current_body;
                                ui.add_enabled_ui(self.preview_node.is_none(), |ui| {
                                    combo_box(ui, "top_voice_body", current_body.label(), 58.0, |ui| {
                                        for body in VoiceBody::ALL {
                                            ui.selectable_value(&mut selected_body, body, body.label());
                                        }
                                    });
                                });
                                if selected_body != current_body {
                                    Some((displayed.history_pin, track.id.clone(), selected_body))
                                } else {
                                    None
                                }
                            })
                        };
                        if let Some((pin, track_id, body)) = voice_body_change {
                            let result = self.controller.set_track_voice_body(pin, &track_id, body);
                            self.report_edit(result, "已更换当前轨的声道体格（一次编辑记 1 步历史）", ctx);
                        }
                        let displayed = self.preview_node.as_ref().map_or(snapshot, |(_, preview)| preview);
                        if let Some(track) = displayed.track(&self.editing.track) {
                            match self.controller.pitch_node(track, self.playback.pitch_engine) {
                                Ok((mut node, current)) => {
                                    let mut selected = current;
                                    ui.add_enabled_ui(self.preview_node.is_none(), |ui| {
                                        combo_box(ui, "top_pitch_engine", current.label(), 108.0, |ui| {
                                            for kind in PitchEngineKind::ALL {
                                                ui.selectable_value(&mut selected, kind, kind.label());
                                            }
                                        });
                                    });
                                    if selected != current {
                                        node.kind = match selected {
                                            PitchEngineKind::ChimeraDefault => "chimera.default",
                                            PitchEngineKind::Portamento => "chimera.portamento",
                                            PitchEngineKind::SteppedAutoTune => "chimera.stepped",
                                        }.into();
                                        let result = self.controller.edit_graph(displayed.history_pin, &track.id,
                                            vec![crate::adapter::graph::Edit::Replace(node)]);
                                        self.report_edit(result, "已更换当前轨的基底唱法", ctx);
                                    }
                                }
                                Err(error) => { ui.label("唱法不可选").on_hover_text(error); }
                            }
                        }
                        if !narrow {
                            // 外层已是 right_to_left，这里显式建 LTR 子 Ui，保证视觉顺序为 [试听倍率] [100%]。
                            let (r_box, _) =
                                ui.allocate_exact_size(Vec2::new(118.0, 30.0), egui::Sense::hover());
                            let mut cui = ui.new_child(
                                egui::UiBuilder::new()
                                    .max_rect(r_box)
                                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
                            );
                            cui.spacing_mut().item_spacing.x = 6.0;
                            cui.label(rich("试听倍率", 11.0, TEXT_MUTED));
                            let mut rate_pct = (self.playback.preview_rate * 100.0).round() as i32;
                            if cui
                                .add(egui::DragValue::new(&mut rate_pct).range(50..=150).suffix("%"))
                                .on_hover_text("试听倍率（仅改变即时试听速率，不改写工程速度轨）")
                                .changed()
                            {
                                self.playback.preview_rate = (rate_pct as f32 / 100.0).clamp(0.5, 1.5);
                            }
                        }
                    });
                });
        }
    }

    pub(crate) fn draw_status_bar(
        &mut self,
        parent: &mut egui::Ui,
        rect: Rect,
        ctx: &egui::Context,
        snapshot: &SessionSnapshot,
    ) {
        parent.painter().rect_filled(rect, 0.0, CHROME_BG);
        parent.painter().line_segment(
            [rect.left_top(), rect.right_top()],
            Stroke::new(1.0, BORDER_SUBTLE),
        );
        let mut ui = parent.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        ui.set_clip_rect(rect);
        let ui = &mut ui;
        ui.horizontal(|ui| {
            ui.add_space(10.0);
            let dot_c = Pos2::new(ui.cursor().left() + 3.0, ui.cursor().top() + 13.0);
            let is_preview = self.preview_node.is_some();
            ui.painter().circle_filled(
                dot_c,
                3.0,
                if is_preview {
                    SKY
                } else {
                    self.feedback.status_kind.color()
                },
            );
            ui.add_space(10.0);
            if is_preview {
                ui.label(rich(
                    "只读预览历史版本 · 当前工程未改动（Esc 退出预览）",
                    11.5,
                    SKY,
                ));
            } else {
                ui.label(rich(&self.feedback.status, 11.5, TEXT_SECONDARY));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(10.0);
                let dirty = if Some(snapshot.history_pin) == self.files.saved_history_pin
                    && !self.files.generated_dirty
                {
                    "已保存到本次打开状态"
                } else {
                    "有未存盘改动"
                };
                ui.label(rich(dirty, 11.0, TEXT_MUTED));
                ui.separator();
                let hint = if ctx.wants_keyboard_input() {
                    "正在文本输入（快捷键已隔离，支持中文输入法候选）"
                } else {
                    match self.panels.tool {
                        ToolMode::Select => {
                            "拖动框选 · Ctrl/Shift 加选 · Ctrl+A 全选 · 中键/Alt 拖动平移 · S 拆分工具 · 空格试听"
                        }
                        ToolMode::DrawPitch => {
                            "手绘音高：在音符上或下方偏移轨拖动绘制，松手一次提交"
                        }
                        ToolMode::Split => "拆分工具：移动到音符上查看切点与手调影响，点击切分",
                    }
                };
                ui.label(rich(hint, 11.0, TEXT_MUTED));
            });
        });
    }

    pub(crate) fn draw_toast(&self, ctx: &egui::Context) {
        let Some((msg, kind, born)) = &self.feedback.toast else {
            return;
        };
        let now = self.now_seconds(ctx);
        let age = (now - born).max(0.0);
        if age > 4.2 {
            return;
        }
        // 0ms 出现，最后 500ms 轻微淡出；从不抖动，也不挤动布局。
        let alpha = (if age > 3.7 {
            ((4.2 - age) / 0.5).clamp(0.0, 1.0)
        } else {
            1.0
        }) as f32;
        let font = sans_font(12.0);
        let tw = ctx.fonts(|f| {
            f.layout(msg.clone(), font.clone(), Color32::WHITE, f32::INFINITY)
                .size()
                .x
        });
        let outer_w = (tw + 30.0).clamp(90.0, 580.0);
        let toast_y = if self.editing.pending_gesture.is_some() {
            136.0
        } else {
            62.0
        };
        egui::Area::new(egui::Id::new("nonmodal_toast"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_TOP, Vec2::new(-63.0, toast_y))
            .interactable(false)
            .show(ctx, |ui| {
                let frame = egui::Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(
                        35,
                        42,
                        56,
                        (242.0 * alpha) as u8,
                    ))
                    .stroke(Stroke::new(1.0, kind.color().gamma_multiply(alpha)))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(egui::Margin::symmetric(14, 7));
                frame.show(ui, |ui| {
                    ui.set_width(outer_w - 28.0);
                    ui.add(
                        egui::Label::new(rich(msg, 12.0, TEXT_PRIMARY.gamma_multiply(alpha)))
                            .wrap(),
                    );
                });
            });
    }
}
pub(crate) fn pill_label(ui: &mut egui::Ui, text: &str, color: Color32, solid: bool) {
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(text.chars().count() as f32 * 11.0 + 18.0, 20.0),
        egui::Sense::hover(),
    );
    let bg = if solid {
        Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 28)
    } else {
        WELL_BG
    };
    ui.painter().rect_filled(rect, CornerRadius::same(10), bg);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(10),
        Stroke::new(1.0, color.gamma_multiply(0.7)),
        StrokeKind::Inside,
    );
    text_center(ui.painter(), rect, text, sans_font(10.5), color);
}

#[cfg(test)]
mod layout_tests {
    #[test]
    fn chrome_layout_matches_fixed_desktop_skeleton() {
        let screen = eframe::egui::Rect::from_min_max(
            eframe::egui::Pos2::ZERO,
            eframe::egui::Pos2::new(1600.0, 900.0),
        );
        let seq = super::compute_chrome_layout(screen, true);
        assert_eq!((seq.top.bottom(), seq.status.top()), (56.0, 838.0));
        assert_eq!((seq.left.right(), seq.right.left()), (214.0, 1260.0));
        assert_eq!(seq.center.width(), 1046.0);
        let normal = super::compute_chrome_layout(screen, false);
        assert_eq!(normal.status.top(), 874.0);
    }
}
