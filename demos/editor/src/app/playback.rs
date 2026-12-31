use crate::*;

impl Editor {
    pub(crate) fn synchronize_render_context(&mut self) {
        let current = self.controller.session.snapshot();
        let preview = self
            .preview_node
            .as_ref()
            .map(|(_, snapshot)| snapshot.clone());
        let viewed = preview.as_ref().unwrap_or(&current);
        let graphs = viewed
            .tracks
            .iter()
            .map(|track| {
                (
                    track.id.clone(),
                    self.controller
                        .graph_for(track)
                        .map(|graph| graph.map(|g| g.spec().clone())),
                )
            })
            .collect();
        self.playback
            .player
            .synchronize(crate::synth::RenderContext {
                current,
                preview,
                graphs,
                body: self.playback.voice_body,
                pitch: self.playback.pitch_engine,
                rate_bits: self.playback.preview_rate.to_bits(),
            });
    }

    pub fn build_track_jobs(
        &self,
        snap: &SessionSnapshot,
        pin_for_pins: Option<HistoryPin>,
        base_only: bool,
        start_tick: u64,
    ) -> Result<Vec<(String, RenderJob)>, String> {
        let tpqn = snap.timeline.tpqn;
        let bpm = self.playback_bpm_for(snap);
        let mut track_ids: Vec<String> = snap
            .tracks
            .iter()
            .filter(|t| {
                !t.notes.is_empty()
                    && (self.playback.solo_tracks.is_empty()
                        || self.playback.solo_tracks.contains(&t.id))
            })
            .map(|t| t.id.clone())
            .collect();
        track_ids.sort();
        track_ids.sort_by_key(|id| if id == "lead" { 0 } else { 1 });
        let host = self.pin_host();
        let mut jobs = Vec::new();
        for tid in &track_ids {
            let Some(tr) = snap.track(tid) else { continue };
            if base_only {
                jobs.push((
                    tid.clone(),
                    RenderJob {
                        graph: None,
                        notes: tr.notes.clone(),
                        tpqn,
                        bpm,
                        body: self.playback.voice_body,
                        pitch_engine: self.playback.pitch_engine,
                        pitch_offsets: Vec::new(),
                        score_pitches: Vec::new(),
                        duration_overrides: Vec::new(),
                        start_tick,
                    },
                ));
            } else {
                let check = if let Some(pin) = pin_for_pins {
                    self.controller
                        .session
                        .inspect_pins_at(pin, tid, &host)
                        .ok()
                } else {
                    self.controller.session.inspect_pins(tid, &host).ok()
                }
                .unwrap_or_default();
                jobs.push((
                    tid.clone(),
                    crate::audio::job_for_track(
                        &tr.notes,
                        &check,
                        tpqn,
                        bpm,
                        self.playback.voice_body,
                        self.playback.pitch_engine,
                        start_tick,
                    ),
                ));
            }
        }
        for (track, job) in &mut jobs {
            job.graph = self
                .controller
                .graph_for(snap.track(track).ok_or("试听轨道不存在")?)?;
        }
        Ok(jobs)
    }

    pub fn start_audition_tracks(
        &mut self,
        jobs: Result<Vec<(String, RenderJob)>, String>,
        start_tick: u64,
        snapshot: Option<SessionSnapshot>,
        ctx: &egui::Context,
    ) {
        self.synchronize_render_context();
        let jobs = match jobs {
            Ok(jobs) => jobs,
            Err(error) => return self.flash(error, StatusKind::Error, ctx),
        };
        if jobs.is_empty() || jobs.iter().all(|(_, j)| j.notes.is_empty()) {
            self.flash("当前没有可播放的音符", StatusKind::Warn, ctx);
            return;
        }
        let play_bpm = jobs.first().map(|(_, j)| j.bpm);
        if let Err(error) = self.playback.player.start_render_tracks(jobs, snapshot) {
            self.playback.audition_bpm = None;
            self.flash(error, StatusKind::Error, ctx);
            return;
        }
        self.playback.audition_bpm = play_bpm;
        self.playback.cursor_tick = start_tick;
        self.playback.was_playing = true;
        self.flash("Chimera 物理建模合成中（后台线程）…", StatusKind::Info, ctx);
    }

    pub fn audition_mode_at(&mut self, mode: AuditionMode, start_tick: u64, ctx: &egui::Context) {
        match mode {
            AuditionMode::ConflictReference => {
                if let Some(reference) = self.receipt.conflict_reference.clone() {
                    let mut jobs = reference.jobs;
                    for (_, j) in &mut jobs {
                        j.start_tick = start_tick;
                    }
                    self.start_audition_tracks(Ok(jobs), start_tick, None, ctx);
                    return;
                }
                let snap = self.controller.session.snapshot();
                let jobs = self.build_track_jobs(&snap, None, false, start_tick);
                self.start_audition_tracks(jobs, start_tick, Some(snap), ctx);
            }
            AuditionMode::CurrentProjectNow => {
                let snap = self.controller.session.snapshot();
                let jobs = self.build_track_jobs(&snap, None, false, start_tick);
                self.start_audition_tracks(jobs, start_tick, Some(snap), ctx);
            }
            AuditionMode::CurrentPins => {
                let (snap, pin) = if let Some((p, s)) = &self.preview_node {
                    (s.clone(), Some(*p))
                } else {
                    (self.controller.session.snapshot(), None)
                };
                let jobs = self.build_track_jobs(&snap, pin, false, start_tick);
                self.start_audition_tracks(jobs, start_tick, Some(snap), ctx);
            }
            AuditionMode::BaseOnly => {
                let (snap, _) = if let Some((_, s)) = &self.preview_node {
                    (s.clone(), ())
                } else {
                    (self.controller.session.snapshot(), ())
                };
                let jobs = self.build_track_jobs(&snap, None, true, start_tick);
                self.start_audition_tracks(jobs, start_tick, Some(snap), ctx);
            }
        }
    }

    pub fn toggle_playback(&mut self, ctx: &egui::Context) {
        match self.playback.player.state() {
            PlaybackState::Idle => {
                let (snap, preview_pin) = if let Some((pin, snap)) = &self.preview_node {
                    (snap.clone(), Some(*pin))
                } else {
                    (self.controller.session.snapshot(), None)
                };
                let max_end = snap
                    .tracks
                    .iter()
                    .flat_map(|t| t.notes.iter().map(|n| n.end_tick))
                    .max()
                    .unwrap_or(0);
                let start_tick = if self.playback.cursor_tick >= max_end {
                    self.playback.cursor_tick = 0;
                    0
                } else {
                    self.playback.cursor_tick
                };
                let jobs = self.build_track_jobs(&snap, preview_pin, false, start_tick);
                self.start_audition_tracks(jobs, start_tick, Some(snap), ctx);
            }
            PlaybackState::Rendering => {
                self.playback.player.stop();
                self.playback.was_playing = false;
                self.flash("已取消本次合成，工程未改动", StatusKind::Info, ctx);
            }
            PlaybackState::Playing => {
                if !self.playback.player.is_archived_playback()
                    && let Some(secs) = self.playback.player.playback_seconds()
                {
                    let song_sec = (secs - pipeline::LEAD_IN_SEC).max(0.0);
                    let tick = self.playback.player.last_start_tick() as f64
                        + song_sec
                            * self
                                .playback
                                .audition_bpm
                                .unwrap_or_else(|| self.playback_bpm())
                            / 60.0
                            * TPQN_DEFAULT as f64;
                    self.playback.cursor_tick = tick.max(0.0) as u64;
                }
                self.playback.player.stop();
                self.playback.was_playing = false;
                self.flash("已暂停试听 · 空格从当前播放位置继续", StatusKind::Info, ctx);
            }
        }
    }

    pub fn playhead_tick(&self) -> Option<f64> {
        if self.playback.player.is_archived_playback() {
            return None;
        }
        if let Some(tick) = self.guide.virtual_playhead_tick {
            return Some(tick);
        }
        if let Some(secs) = self.playback.player.playback_seconds() {
            let song_sec = (secs - pipeline::LEAD_IN_SEC).max(0.0);
            let tick = self.playback.player.last_start_tick() as f64
                + song_sec
                    * self
                        .playback
                        .audition_bpm
                        .unwrap_or_else(|| self.playback_bpm())
                    / 60.0
                    * TPQN_DEFAULT as f64;
            return Some(tick.max(0.0));
        }
        None
    }

    pub fn export_wav_now(&mut self, ctx: &egui::Context) {
        self.synchronize_render_context();
        let path = PathBuf::from(self.files.wav_path.trim());
        match self.playback.player.export_last_wav(&path) {
            Ok(secs) => self.flash(
                format!("已导出 {secs:.2}s 48kHz 立体声 WAV 至 {}", path.display()),
                StatusKind::Good,
                ctx,
            ),
            Err(error) => self.flash(error, StatusKind::Warn, ctx),
        }
    }
}
