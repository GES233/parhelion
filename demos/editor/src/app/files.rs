use crate::*;

impl EditorApp {
    pub(crate) fn install_project(
        &mut self,
        session: SvsSession,
        track: String,
        path: String,
        saved: bool,
    ) {
        self.install_project_with_graphs(
            session,
            track,
            path,
            saved,
            project::TrackGraphs::default(),
            project::generated::GeneratedArchive::default(),
        );
    }

    pub(crate) fn install_project_with_graphs(
        &mut self,
        session: SvsSession,
        track: String,
        path: String,
        saved: bool,
        track_graphs: project::TrackGraphs,
        generated: project::generated::GeneratedArchive,
    ) {
        self.playback.player.clear_project();
        self.files.generated = generated;
        self.files.generated_dirty = false;
        self.reset_transient_session_state();
        self.controller.session = session;
        if let Err(error) = self.restore_custom_curve_channels() {
            self.set_status(error, StatusKind::Error);
        }
        self.controller.track_graphs = track_graphs;
        self.displayed_pin = self.controller.session.history_pin();
        self.editing = EditingState {
            track,
            ..EditingState::new()
        };
        self.receipt = ReceiptState::new();
        self.files.file_modal = None;
        self.files.midi_preview = None;
        self.files.project_path = path;
        self.files.saved_history_pin = saved.then_some(self.displayed_pin);
        self.files.saved_flash_at = None;
        self.scene = DemoScene::Studio;
        self.select_first_note_or_clear();
        self.refresh_caches();
    }

    pub fn save_project_now(&mut self) {
        if self.files.saved_history_pin.is_none() {
            self.files.file_path_input = self.files.project_path.clone();
            self.files.file_modal = Some(FileModalMode::SaveAs);
            return;
        }
        self.save_to(self.files.project_path.clone());
    }

    pub(crate) fn save_to(&mut self, target: String) {
        let path = PathBuf::from(target.trim());
        if target.trim().is_empty() {
            self.flash("请填写工程文件路径", StatusKind::Warn);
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
                    );
                }
                Err(error) => self.flash(error, StatusKind::Error),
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
                self.files.saved_flash_at = Some(self.now_seconds());
                self.files.file_modal = None;
                self.flash(
                    format!("已保存工程至 {}（含手调与未解决状态）", path.display()),
                    StatusKind::Good,
                );
            }
            Err(error) => {
                self.files.file_path_input = target;
                self.files.file_modal = Some(FileModalMode::SaveAs);
                self.flash(error, StatusKind::Error);
            }
        }
    }

    pub fn load_project_now(&mut self) {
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
                Err(error) => self.flash(error, StatusKind::Error),
            }
            return;
        }
        match project::load_project(&path, &self.pin_host()) {
            Ok(loaded) => {
                self.playback.voice_body = loaded.voice_body;
                self.playback.pitch_engine = loaded.pitch_engine;
                self.install_project_with_graphs(
                    loaded.session,
                    loaded.initial_track,
                    self.files.file_path_input.trim().to_owned(),
                    true,
                    loaded.graphs,
                    loaded.generated,
                );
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
                );
            }
            Err(error) => self.flash(error, StatusKind::Error),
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
}
