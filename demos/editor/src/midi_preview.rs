use super::*;

impl Editor {
    pub(super) fn draw_midi_preview(&mut self, ctx: &egui::Context) {
        let Some(preview) = &mut self.midi_preview else {
            return;
        };
        let mut cancel = false;
        let mut confirm = false;
        let path = PathBuf::from(self.file_path_input.trim());
        egui::Modal::new(egui::Id::new("midi_preview")).show(ctx, |ui| {
            ui.set_width((ctx.screen_rect().width() - 64.0).clamp(360.0, 760.0));
            ui.label(rich_semi("导入 MIDI · 选择音轨", 17.0, TEXT_PRIMARY));
            ui.add(
                egui::Label::new(rich(path.display().to_string(), 12.0, TEXT_SECONDARY)).truncate(),
            );
            ui.horizontal(|ui| {
                for (label, selected) in [("全选", true), ("全不选", false)] {
                    if small_button(ui, label, true).clicked() {
                        for track in &mut preview.tracks {
                            track.selected = selected;
                        }
                    }
                }
                ui.label(rich(
                    format!(
                        "{:.2} BPM · 单音轨预览 · 时间轴对齐",
                        preview.tempo_milli_bpm as f64 / 1000.0
                    ),
                    12.0,
                    SKY,
                ));
            });
            if preview.tempo_events > 1 {
                ui.label(rich(
                    format!(
                        "检测到 {} 个速度事件，仅采用最后读取的速度。",
                        preview.tempo_events
                    ),
                    12.0,
                    HUMAN_GOLD,
                ));
            }
            let end = preview
                .tracks
                .iter()
                .filter_map(|track| track.notes.last())
                .map(|note| note.end_tick)
                .max()
                .unwrap_or(1);
            egui::ScrollArea::vertical()
                .max_height(ctx.screen_rect().height() * 0.52)
                .show(ui, |ui| {
                    for track in &mut preview.tracks {
                        ui.separator();
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut track.selected, format!("{:02}", track.number));
                            ui.label(rich(
                                format!("{} 音符", track.notes.len()),
                                12.0,
                                TEXT_SECONDARY,
                            ));
                            if track.shortened + track.skipped > 0 {
                                ui.label(rich(
                                    format!("截短 {} · 跳过 {}", track.shortened, track.skipped),
                                    12.0,
                                    HUMAN_GOLD,
                                ));
                            }
                            ui.add(
                                egui::Label::new(rich(&track.name, 13.0, TEXT_PRIMARY)).truncate(),
                            )
                            .on_hover_text(&track.name);
                        });
                        draw_roll(ui, track, end);
                    }
                });
            ui.separator();
            ui.label(rich(
                "首条选中轨作为主旋律。导入将替换当前工程，未保存的修改会丢失。",
                12.0,
                HUMAN_GOLD,
            ));
            ui.horizontal(|ui| {
                let count = preview.tracks.iter().filter(|track| track.selected).count();
                confirm =
                    button_styled(ui, format!("导入 {count} 轨"), true, count > 0, true).clicked();
                cancel = small_button(ui, "取消", true).clicked();
                ui.label(rich(
                    format!("已选 {count} / {}", preview.tracks.len()),
                    12.0,
                    TEXT_SECONDARY,
                ));
            });
        });
        if cancel {
            self.midi_preview = None;
            self.file_modal = None;
        } else if confirm {
            let tempo = preview.tempo_milli_bpm;
            let tracks = preview.selected_tracks();
            let result = tracks.and_then(|tracks| {
                SvsSession::from_score(
                    "parhelion-midi",
                    tracks,
                    midi::TARGET_TPQN,
                    Some(u64::from(tempo)),
                    Vec::new(),
                    &self.pin_host(),
                )
                .map_err(|error| format!("构建会话失败：{error:?}"))
            });
            match result {
                Ok(session) => {
                    self.player.stop();
                    self.session = session;
                    self.track = "lead".to_owned();
                    self.selected.clear();
                    self.draft = None;
                    self.preview_node = None;
                    self.pending_gesture = None;
                    self.file_modal = None;
                    self.midi_preview = None;
                    self.project_path = path.with_extension("json").display().to_string();
                    self.displayed_pin = self.session.history_pin();
                    self.saved_history_pin = None;
                    self.score_cache_key = None;
                    self.curve_cache_key = None;
                    self.receipt_key = None;
                    self.scene = DemoScene::Studio;
                    self.select_first_note_or_clear();
                    self.refresh_caches();
                    self.flash(
                        "已导入 MIDI，请另存为 JSON 工程".to_owned(),
                        StatusKind::Good,
                        ctx,
                    );
                }
                Err(error) => self.flash(error, StatusKind::Error, ctx),
            }
        }
    }
}

fn draw_roll(ui: &mut egui::Ui, track: &mut midi::PreviewTrack, end: u64) {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 58.0), egui::Sense::click());
    if response.on_hover_text("点击切换此轨").clicked() {
        track.selected = !track.selected;
    }
    if !ui.is_rect_visible(rect) {
        return;
    }
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4, WELL_BG);
    let area = rect.shrink(5.0);
    let time_x = |tick: u64| area.left() + area.width() * (tick as f64 / end as f64) as f32;
    let mut step = midi::TARGET_TPQN;
    while end / step > 32 {
        step *= 2;
    }
    for index in 0..=end / step {
        painter.vline(
            time_x(index * step),
            rect.y_range(),
            Stroke::new(1.0, if index % 4 == 0 { GRID_BEAT } else { GRID_SUB }),
        );
    }
    let (low, high) = track.notes.iter().fold((127, 0), |(low, high), note| {
        (low.min(note.content.pitch), high.max(note.content.pitch))
    });
    let center = (high + low) as f32 * 0.5;
    let scale = area.height() / (high - low).max(12) as f32;
    for note in &track.notes {
        let left = time_x(note.start_tick);
        let width = (time_x(note.end_tick) - left - 1.0).max(1.5);
        let top = area.center().y - (note.content.pitch as f32 - center) * scale - 1.75;
        painter.rect_filled(
            Rect::from_min_size(Pos2::new(left, top), Vec2::new(width, 3.5)),
            1,
            if track.selected { SKY } else { TEXT_MUTED },
        );
    }
}
