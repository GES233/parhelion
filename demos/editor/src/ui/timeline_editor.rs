use crate::*;

enum TimelineAction {
    ApplySig { bar: u64, sig: (u64, u64) },
    RemoveSig { bar: u64 },
    ApplyTempo { tick: u64, milli: u64 },
    RemoveTempo { tick: u64 },
}

fn milli_bpm_at(snap: &SessionSnapshot, tick: i64) -> u64 {
    parhelion_app::TempoMap::from_timeline(&snap.timeline, crate::DEFAULT_BPM_MILLI)
        .map(|map| map.milli_bpm_at(tick))
        .unwrap_or(crate::DEFAULT_BPM_MILLI)
}

impl Editor {
    pub fn open_timeline_editor_synced(&mut self) {
        if !self.panels.timeline.open {
            let snap = self.display_snapshot();
            let cursor = self
                .playhead_tick()
                .unwrap_or(self.playback.cursor_tick as f64);
            if let Ok(meter) = MeterMap::new(snap.timeline.tpqn.max(1), &snap.timeline.time_sigs) {
                let pos = meter.position_at_tick_f64(cursor.max(0.0));
                let sig = meter.sig_at_bar(pos.bar);
                self.panels.timeline.sig_bar = pos.bar;
                self.panels.timeline.sig_num = sig.0;
                self.panels.timeline.sig_den = sig.1;
                self.panels.timeline.tempo_bar = pos.bar;
                self.panels.timeline.tempo_tick =
                    meter.bar_start_tick_f64(pos.bar).round().max(0.0) as u64;
            }
            self.panels.timeline.tempo_bpm =
                milli_bpm_at(&snap, cursor.round().max(0.0) as i64) as f64 / 1000.0;
        }
        self.panels.timeline.open = !self.panels.timeline.open;
    }

    pub fn draw_timeline_editor(&mut self, ctx: &egui::Context) {
        if !self.panels.timeline.open {
            return;
        }
        let can_edit = self.preview_node.is_none();
        let snap = self.display_snapshot();
        let cursor = self
            .playhead_tick()
            .unwrap_or(self.playback.cursor_tick as f64)
            .max(0.0);
        let meter = MeterMap::new(snap.timeline.tpqn.max(1), &snap.timeline.time_sigs).ok();
        let (cursor_bar, cursor_sig) = meter
            .as_ref()
            .map(|m| {
                let pos = m.position_at_tick_f64(cursor);
                (pos.bar, m.sig_at_bar(pos.bar))
            })
            .unwrap_or((1, (4, 4)));
        let cursor_bpm = milli_bpm_at(&snap, cursor.round() as i64) as f64 / 1000.0;
        let sig_entries = snap.timeline.time_sigs.clone();
        let tempo_entries: Vec<(u64, u64)> = snap
            .timeline
            .tempo_events
            .iter()
            .map(|e| (e.tick, e.milli_bpm))
            .collect();

        let mut open = self.panels.timeline.open;
        let mut action: Option<TimelineAction> = None;
        egui::Window::new("速度与拍号 · 工程时间轴")
            .open(&mut open)
            .default_width(430.0)
            .show(ctx, |ui| {
                let draft = &mut self.panels.timeline;
                let pos = meter.as_ref().map(|m| m.position_at_tick_f64(cursor));
                let pos_text = pos
                    .map(|p| format!("第 {} 小节 第 {} 拍", p.bar, p.beat))
                    .unwrap_or_default();
                ui.label(rich(
                    format!(
                        "播放位置：{pos_text} · tick ≈ {}（预览工程时间轴，不随试听倍率改写）",
                        cursor.round()
                    ),
                    11.5,
                    TEXT_MUTED,
                ));
                if !can_edit {
                    ui.label(rich(
                        "当前处于历史只读预览，退出预览后才能修改时间轴",
                        11.5,
                        SAND,
                    ));
                }

                ui.separator();
                ui.label(rich("拍号（按从 1 开始的小节号）", 13.0, TEXT_PRIMARY));
                ui.horizontal(|ui| {
                    ui.label("小节");
                    ui.add(egui::DragValue::new(&mut draft.sig_bar).range(1..=100_000));
                    ui.add(egui::DragValue::new(&mut draft.sig_num).range(1..=32));
                    ui.label("/");
                    ui.add(egui::DragValue::new(&mut draft.sig_den).range(1..=32));
                    for den in [2u64, 4, 8, 16] {
                        if ui.small_button(den.to_string()).clicked() {
                            draft.sig_den = den;
                        }
                    }
                });
                ui.horizontal(|ui| {
                    let apply = ui.add_enabled(
                        can_edit,
                        egui::Button::new(rich("写入 / 修改拍号", 12.0, TEXT_PRIMARY)),
                    );
                    self.ui_hit_rects
                        .insert("timeline_apply_sig".to_owned(), apply.rect);
                    if apply.clicked() {
                        action = Some(TimelineAction::ApplySig {
                            bar: draft.sig_bar,
                            sig: (draft.sig_num, draft.sig_den),
                        });
                    }
                    if ui.button("填入当前位置").clicked() {
                        draft.sig_bar = cursor_bar;
                        draft.sig_num = cursor_sig.0;
                        draft.sig_den = cursor_sig.1;
                    }
                });
                egui::ScrollArea::vertical()
                    .max_height(110.0)
                    .show(ui, |ui| {
                        for (bar, (n, d)) in &sig_entries {
                            ui.horizontal(|ui| {
                                ui.label(format!("第 {bar} 小节：{n}/{d}"));
                                if ui.small_button("填入").clicked() {
                                    draft.sig_bar = *bar;
                                    draft.sig_num = *n;
                                    draft.sig_den = *d;
                                }
                                if *bar > 1 {
                                    let del = ui.add_enabled(can_edit, egui::Button::new("删除"));
                                    if del.clicked() {
                                        action = Some(TimelineAction::RemoveSig { bar: *bar });
                                    }
                                }
                            });
                        }
                    });

                ui.separator();
                ui.label(rich(
                    "速度事件（按乐谱 tick，120 BPM = 120_000）",
                    13.0,
                    TEXT_PRIMARY,
                ));
                ui.horizontal(|ui| {
                    ui.label("tick");
                    ui.add(egui::DragValue::new(&mut draft.tempo_tick).range(0..=100_000_000));
                    ui.label("BPM");
                    ui.add(
                        egui::DragValue::new(&mut draft.tempo_bpm)
                            .range(20.0..=300.0)
                            .speed(0.5)
                            .max_decimals(1),
                    );
                    let apply = ui.add_enabled(
                        can_edit,
                        egui::Button::new(rich("写入速度", 12.0, TEXT_PRIMARY)),
                    );
                    self.ui_hit_rects
                        .insert("timeline_apply_tempo".to_owned(), apply.rect);
                    if apply.clicked() {
                        let milli = (draft.tempo_bpm * 1000.0).round().max(1.0) as u64;
                        action = Some(TimelineAction::ApplyTempo {
                            tick: draft.tempo_tick,
                            milli,
                        });
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("第");
                    ui.add(egui::DragValue::new(&mut draft.tempo_bar).range(1..=100_000));
                    ui.label("小节");
                    if let Some(m) = &meter
                        && ui.button("取该小节起点 tick").clicked()
                    {
                        draft.tempo_tick =
                            m.bar_start_tick_f64(draft.tempo_bar).round().max(0.0) as u64;
                    }
                    if ui.button("取当前位置").clicked() {
                        draft.tempo_tick = cursor.round().max(0.0) as u64;
                        draft.tempo_bpm = cursor_bpm;
                    }
                });
                egui::ScrollArea::vertical()
                    .max_height(130.0)
                    .show(ui, |ui| {
                        for (tick, milli) in &tempo_entries {
                            let bar_hint = meter
                                .as_ref()
                                .map(|m| m.position_at_tick_f64(*tick as f64).bar)
                                .unwrap_or(1);
                            ui.horizontal(|ui| {
                                ui.label(format!(
                                    "tick {tick}（第 {bar_hint} 小节内）· {:.1} BPM",
                                    *milli as f64 / 1000.0
                                ));
                                if ui.small_button("填入").clicked() {
                                    draft.tempo_tick = *tick;
                                    draft.tempo_bpm = *milli as f64 / 1000.0;
                                }
                                if *tick > 0 {
                                    let del = ui.add_enabled(can_edit, egui::Button::new("删除"));
                                    if del.clicked() {
                                        action = Some(TimelineAction::RemoveTempo { tick: *tick });
                                    }
                                }
                            });
                        }
                    });
                ui.label(rich(
                    "tick 0 为初始速度（不可删除，只改数值）；音符 tick 不随变速/变拍重写。",
                    11.0,
                    TEXT_MUTED,
                ));
            });

        self.panels.timeline.open = open;
        if let Some(action) = action {
            self.apply_timeline_action(action, ctx);
        }
    }

    fn apply_timeline_action(&mut self, action: TimelineAction, ctx: &egui::Context) {
        if self.preview_node.is_some() {
            return;
        }
        let expected = self.displayed_pin;
        match action {
            TimelineAction::ApplySig { bar, sig } => {
                let label = format!("第 {bar} 小节拍号已设为 {}/{}", sig.0, sig.1);
                let result = self
                    .controller
                    .session
                    .set_time_sig_at_bar(expected, bar, sig);
                self.report_edit(result, label, ctx);
            }
            TimelineAction::RemoveSig { bar } => {
                let result = self
                    .controller
                    .session
                    .remove_time_sig_at_bar(expected, bar);
                self.report_edit(result, format!("已删除第 {bar} 小节拍号变更"), ctx);
            }
            TimelineAction::ApplyTempo { tick, milli } => {
                let label = format!("速度已设为 {} BPM（tick {tick}）", milli as f64 / 1000.0);
                let result = self
                    .controller
                    .session
                    .set_tempo_at_milli_bpm(expected, tick, milli);
                self.report_edit(result, label, ctx);
            }
            TimelineAction::RemoveTempo { tick } => {
                let result = self.controller.session.remove_tempo_at(expected, tick);
                self.report_edit(result, format!("已删除 tick {tick} 的速度事件"), ctx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(editor: &mut Editor, ctx: &egui::Context, events: Vec<egui::Event>) {
        editor.displayed_pin = editor.controller.session.history_pin();
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1600.0, 1000.0))),
                events,
                ..Default::default()
            },
            |ctx| {
                editor.ui_hit_rects.clear();
                editor.draw_timeline_editor(ctx);
            },
        );
    }

    fn click_key(editor: &mut Editor, ctx: &egui::Context, key: &str) {
        frame(editor, ctx, vec![]);
        let pos = editor.ui_hit_rects[key].center();
        for pressed in [true, false] {
            frame(
                editor,
                ctx,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
    }

    #[test]
    fn timeline_window_writes_time_sig_and_tempo_events_and_undo_restores() {
        let ctx = egui::Context::default();
        crate::theme::configure(&ctx);
        let mut editor = Editor::with_audio_mode(true);
        editor
            .controller
            .session
            .set_tempo_milli_bpm(editor.controller.session.history_pin(), 120_000)
            .unwrap();

        editor.open_timeline_editor_synced();
        assert!(editor.panels.timeline.open);
        frame(&mut editor, &ctx, vec![]);
        frame(&mut editor, &ctx, vec![]);

        editor.panels.timeline.sig_bar = 5;
        editor.panels.timeline.sig_num = 3;
        editor.panels.timeline.sig_den = 4;
        click_key(&mut editor, &ctx, "timeline_apply_sig");
        assert_eq!(
            editor.controller.session.snapshot().timeline.time_sigs,
            vec![(1, (4, 4)), (5, (3, 4))]
        );

        editor.panels.timeline.tempo_tick = 9120;
        editor.panels.timeline.tempo_bpm = 90.0;
        click_key(&mut editor, &ctx, "timeline_apply_tempo");
        let tempos: Vec<_> = editor
            .controller
            .session
            .snapshot()
            .timeline
            .tempo_events
            .iter()
            .map(|e| (e.tick, e.milli_bpm))
            .collect();
        assert_eq!(tempos, vec![(0, 120_000), (9120, 90_000)]);

        let session = &mut editor.controller.session;
        session.undo(session.history_pin()).unwrap();
        session.undo(session.history_pin()).unwrap();
        assert_eq!(
            editor.controller.session.snapshot().timeline.time_sigs,
            vec![(1, (4, 4))]
        );
        assert_eq!(
            editor
                .controller
                .session
                .snapshot()
                .timeline
                .tempo_events
                .len(),
            1
        );
    }
}
