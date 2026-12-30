use crate::*;

impl Editor {
    pub(crate) fn install_project(
        &mut self,
        session: SvsSession,
        track: String,
        path: String,
        saved: bool,
    ) {
        self.playback.player.clear_project();
        self.files.generated = project::generated::GeneratedArchive::default();
        self.files.generated_dirty = false;
        self.playback.cursor_tick = 0;
        self.playback.was_playing = false;
        self.playback.solo_tracks.clear();
        self.playback.bpm_draft = None;
        self.controller.session = session;
        self.controller.track_graphs.clear();
        self.displayed_pin = self.controller.session.history_pin();
        self.preview_node = None;
        self.editing = EditingState {
            track,
            ..EditingState::new()
        };
        self.drags = DragState::new();
        self.receipt = ReceiptState::new();
        self.cache = ProjectionCache::new();
        self.files.file_modal = None;
        self.files.midi_preview = None;
        self.files.project_path = path;
        self.files.saved_history_pin = saved.then_some(self.displayed_pin);
        self.files.saved_flash_at = None;
        self.scene = DemoScene::Studio;
        self.view.view_start_tick = 0.0;
        self.view.auto_fit_view = true;
        self.select_first_note_or_clear();
        self.refresh_caches();
    }

    pub fn save_project_now(&mut self, ctx: &egui::Context) {
        if self.files.saved_history_pin.is_none() {
            self.files.file_path_input = self.files.project_path.clone();
            self.files.file_modal = Some(FileModalMode::SaveAs);
            return;
        }
        self.save_to(ctx, self.files.project_path.clone());
    }

    pub(crate) fn save_to(&mut self, ctx: &egui::Context, target: String) {
        let path = PathBuf::from(target.trim());
        if target.trim().is_empty() {
            self.flash("请填写工程文件路径", StatusKind::Warn, ctx);
            return;
        }
        let is_midi = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("mid") || e.eq_ignore_ascii_case("midi"));
        if is_midi {
            let snap = self.controller.session.snapshot();
            match midi::export_midi(&snap).and_then(|bytes| {
                std::fs::write(&path, bytes).map_err(|e| format!("写入 MIDI 失败：{e}"))
            }) {
                Ok(()) => {
                    self.files.file_modal = None;
                    self.flash(
                        format!(
                            "已导出标准 MIDI 至 {}（{} 轨）",
                            path.display(),
                            snap.tracks.len()
                        ),
                        StatusKind::Good,
                        ctx,
                    );
                }
                Err(error) => self.flash(error, StatusKind::Error, ctx),
            }
            return;
        }
        match project::save_project(
            &path,
            &self.controller.session,
            &self.controller.track_graphs,
            &self.files.generated,
            self.playback.voice_body,
            self.playback.pitch_engine,
            &self.pin_host(),
        ) {
            Ok(()) => {
                self.files.generated_dirty = false;
                self.files.project_path = target.trim().to_owned();
                self.files.saved_history_pin = Some(self.controller.session.history_pin());
                self.files.saved_flash_at = Some(self.now_seconds(ctx));
                self.files.file_modal = None;
                self.flash(
                    format!("已保存工程至 {}（含手调与未解决状态）", path.display()),
                    StatusKind::Good,
                    ctx,
                );
            }
            Err(error) => {
                self.files.file_path_input = target;
                self.files.file_modal = Some(FileModalMode::SaveAs);
                self.flash(error, StatusKind::Error, ctx);
            }
        }
    }

    pub fn load_project_now(&mut self, ctx: &egui::Context) {
        let path = PathBuf::from(self.files.file_path_input.trim());
        let is_midi = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("mid") || e.eq_ignore_ascii_case("midi"));
        if is_midi {
            let result = std::fs::read(&path)
                .map_err(|e| format!("读取 MIDI 失败：{e}"))
                .and_then(|bytes| midi::import_midi(&bytes));
            match result {
                Ok(preview) => self.files.midi_preview = Some(preview),
                Err(error) => self.flash(error, StatusKind::Error, ctx),
            }
            return;
        }
        match project::load_project(&path, &self.pin_host()) {
            Ok(loaded) => {
                self.playback.voice_body = loaded.voice_body;
                self.playback.pitch_engine = loaded.pitch_engine;
                self.install_project(
                    loaded.session,
                    loaded.initial_track,
                    self.files.file_path_input.trim().to_owned(),
                    true,
                );
                self.controller.track_graphs = loaded.graphs;
                self.files.generated = loaded.generated;
                let extra =
                    if let Some(count) = loaded.non_effective_pins.filter(|count| *count > 0) {
                        format!(" · {} 处手调保持原冲突状态待处理", count)
                    } else if loaded.non_effective_pins.is_none() {
                        " · 手调原签名已保留，待检查".to_owned()
                    } else {
                        String::new()
                    };
                self.flash(
                    format!(
                        "已打开 {} · 工程速度 {:.1} BPM{extra}",
                        path.display(),
                        loaded.project_tempo_milli_bpm as f64 / 1000.0
                    ),
                    StatusKind::Good,
                    ctx,
                );
            }
            Err(error) => self.flash(error, StatusKind::Error, ctx),
        }
    }

    pub(crate) fn select_first_note_or_clear(&mut self) {
        let snap = self.controller.session.snapshot();
        let first_note = snap.track(&self.editing.track).and_then(|t| {
            t.notes
                .iter()
                .min_by_key(|n| n.start_tick)
                .map(|n| n.id.clone())
        });
        if let Some(id) = first_note {
            self.select_single(&id);
        } else {
            self.editing.draft = None;
        }
    }

    pub(crate) fn draw_modals(&mut self, ctx: &egui::Context) {
        if self.files.midi_preview.is_some() {
            self.draw_midi_preview(ctx);
            return;
        }
        if let Some(mode) = self.files.file_modal {
            let mut open = true;
            egui::Window::new(match mode {
                FileModalMode::Open => "打开工程 JSON / 导入 MIDI",
                FileModalMode::SaveAs => "另存工程 JSON / 导出 MIDI",
            })
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .frame(
                egui::Frame::new()
                    .fill(PANEL_BG)
                    .stroke(Stroke::new(1.0, ELEVATED_BORDER))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::symmetric(16, 14)),
            )
            .show(ctx, |ui| {
                ui.set_width(420.0);
                ui.label(rich("文件路径（相对路径相对于程序工作目录）", 12.0, TEXT_SECONDARY));
                ui.add_space(6.0);
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.files.file_path_input)
                        .font(sans_font(13.0))
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(6.0);
                ui.label(rich(
                    "支持 .json 工程（保留历史分支、手调与生成归档）及标准 .mid MIDI 导入导出；导入 MIDI 会新建工程历史。",
                    11.0,
                    TEXT_MUTED,
                ));
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let label = match mode {
                            FileModalMode::Open => "打开",
                            FileModalMode::SaveAs => "保存",
                        };
                        if button_styled(ui, label, true, true, true).clicked()
                            || (resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                        {
                            match mode {
                                FileModalMode::Open => self.load_project_now(ctx),
                                FileModalMode::SaveAs => {
                                    self.save_to(ctx, self.files.file_path_input.clone());
                                }
                            }
                        }
                        if small_button(ui, "取消", true).clicked() {
                            self.files.file_modal = None;
                        }
                        if mode == FileModalMode::SaveAs
                            && let Ok(dir) = std::env::current_dir()
                            && let Some(name) = std::path::Path::new(self.files.file_path_input.trim()).file_name()
                        {
                            let destination = dir.join(name);
                            if small_button(ui, "改存到工作目录", true)
                                .on_hover_text(destination.display().to_string())
                                .clicked()
                            {
                                self.files.file_path_input = destination.display().to_string();
                            }
                        }
                    });
                });
            });
            if !open {
                self.files.file_modal = None;
            }
        }
    }
}
