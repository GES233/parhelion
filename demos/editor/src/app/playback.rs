use crate::*;

impl EditorApp {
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
        let tempo = self.playback_tempo_map_for(snap, start_tick);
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
            let graph = self.controller.graph_for(tr)?;
            let body = self.controller.voice_body_for(tr, self.playback.voice_body);
            if base_only {
                jobs.push((
                    tid.clone(),
                    RenderJob {
                        graph,
                        notes: tr.notes.clone(),
                        tpqn,
                        bpm,
                        tempo: tempo.clone(),
                        body,
                        pitch_engine: self.playback.pitch_engine,
                        pitch_offsets: Vec::new(),
                        score_pitches: Vec::new(),
                        duration_overrides: Vec::new(),
                        start_tick,
                        port_deliveries: None,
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
                let mut job = crate::audio::job_for_track(
                    &tr.notes,
                    &check,
                    tpqn,
                    bpm,
                    body,
                    self.playback.pitch_engine,
                    start_tick,
                )
                .with_tempo_map(tempo.clone());
                if tr.seam.is_some() {
                    if graph.as_ref().is_some_and(|g| g.spec().seam.is_some()) {
                        let projection = self.controller.seam_delivery_projection(tr, &check);
                        job.pitch_offsets = projection.pitch_offsets;
                        job.score_pitches = projection.score_pitches;
                        job.duration_overrides = projection.duration_overrides;
                        job.port_deliveries = Some(projection.deliveries);
                    } else {
                        job.pitch_offsets = Vec::new();
                        job.score_pitches = Vec::new();
                        job.duration_overrides = Vec::new();
                        job.port_deliveries = Some(Vec::new());
                    }
                }
                job.graph = graph;
                jobs.push((tid.clone(), job));
            }
        }
        Ok(jobs)
    }

    pub fn start_audition_tracks(
        &mut self,
        jobs: Result<Vec<(String, RenderJob)>, String>,
        start_tick: u64,
        snapshot: Option<SessionSnapshot>,
    ) {
        self.synchronize_render_context();
        let jobs = match jobs {
            Ok(jobs) => jobs,
            Err(error) => return self.flash(error, StatusKind::Error),
        };
        if jobs.is_empty() || jobs.iter().all(|(_, j)| j.notes.is_empty()) {
            self.flash("当前没有可播放的音符", StatusKind::Warn);
            return;
        }
        let play_tempo = jobs.first().map(|(_, j)| j.tempo.clone());
        if let Err(error) = self.playback.player.start_render_tracks(jobs, snapshot) {
            self.playback.audition_tempo = None;
            self.flash(error, StatusKind::Error);
            return;
        }
        self.playback.audition_tempo = play_tempo;
        self.playback.cursor_tick = start_tick;
        self.playback.was_playing = true;
        self.flash("Chimera 物理建模合成中（后台线程）…", StatusKind::Info);
    }

    pub fn audition_mode_at(&mut self, mode: AuditionMode, start_tick: u64) {
        match mode {
            AuditionMode::ConflictReference => {
                if let Some(reference) = self.receipt.conflict_reference.clone() {
                    let mut jobs = reference.jobs;
                    for (_, j) in &mut jobs {
                        j.start_tick = start_tick;
                    }
                    self.start_audition_tracks(Ok(jobs), start_tick, None);
                    return;
                }
                let snap = self.controller.session.snapshot();
                let jobs = self.build_track_jobs(&snap, None, false, start_tick);
                self.start_audition_tracks(jobs, start_tick, Some(snap));
            }
            AuditionMode::CurrentProjectNow => {
                let snap = self.controller.session.snapshot();
                let jobs = self.build_track_jobs(&snap, None, false, start_tick);
                self.start_audition_tracks(jobs, start_tick, Some(snap));
            }
            AuditionMode::CurrentPins => {
                let (snap, pin) = if let Some((p, s)) = &self.preview_node {
                    (s.clone(), Some(*p))
                } else {
                    (self.controller.session.snapshot(), None)
                };
                let jobs = self.build_track_jobs(&snap, pin, false, start_tick);
                self.start_audition_tracks(jobs, start_tick, Some(snap));
            }
            AuditionMode::BaseOnly => {
                let (snap, _) = if let Some((_, s)) = &self.preview_node {
                    (s.clone(), ())
                } else {
                    (self.controller.session.snapshot(), ())
                };
                let jobs = self.build_track_jobs(&snap, None, true, start_tick);
                self.start_audition_tracks(jobs, start_tick, Some(snap));
            }
        }
    }

    pub fn toggle_playback(&mut self) {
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
                self.start_audition_tracks(jobs, start_tick, Some(snap));
            }
            PlaybackState::Rendering => {
                self.playback.player.stop();
                self.playback.was_playing = false;
                self.flash("已取消本次合成，工程未改动", StatusKind::Info);
            }
            PlaybackState::Playing => {
                if !self.playback.player.is_archived_playback()
                    && let Some(secs) = self.playback.player.playback_seconds()
                    && let Some(tick) = self.tick_at_audition_sec(secs)
                {
                    self.playback.cursor_tick = tick.max(0.0) as u64;
                }
                self.playback.player.stop();
                self.playback.was_playing = false;
                self.flash("已暂停试听 · 空格从当前播放位置继续", StatusKind::Info);
            }
        }
    }

    fn tick_at_audition_sec(&self, secs: f64) -> Option<f64> {
        if let Some(map) = &self.playback.audition_tempo {
            return Some(map.tick_at_sec(secs).max(0.0));
        }
        let snap = self.controller.session.snapshot();
        let map = self.playback_tempo_map_for(&snap, self.playback.player.last_start_tick());
        Some(map.tick_at_sec(secs).max(0.0))
    }

    pub fn playhead_tick(&self) -> Option<f64> {
        if self.playback.player.is_archived_playback() {
            return None;
        }
        if let Some(tick) = self.guide.virtual_playhead_tick {
            return Some(tick);
        }
        if let Some(secs) = self.playback.player.playback_seconds() {
            return self.tick_at_audition_sec(secs);
        }
        None
    }

    pub fn export_wav_now(&mut self) {
        self.synchronize_render_context();
        let path = PathBuf::from(self.files.wav_path.trim());
        match self.playback.player.export_last_wav(&path) {
            Ok(secs) => self.flash(
                format!("已导出 {secs:.2}s 48kHz 立体声 WAV 至 {}", path.display()),
                StatusKind::Good,
            ),
            Err(error) => self.flash(error, StatusKind::Warn),
        }
    }
}

impl EditorApp {
    pub(crate) fn poll_playback(&mut self) {
        let result = self.playback.player.poll();
        self.apply_poll_outcome(result);
    }

    pub(crate) fn apply_poll_outcome(&mut self, poll_result: Option<Result<String, String>>) {
        if let Some(result) = poll_result {
            match result {
                Ok(msg) => {
                    self.playback.was_playing =
                        self.playback.player.state() == PlaybackState::Playing;
                    self.flash(msg, StatusKind::Good);
                }
                Err(msg) => {
                    self.playback.was_playing = false;
                    self.playback.player.stop();
                    self.flash(msg, StatusKind::Error);
                }
            }
        }
        if self.playback.was_playing && self.playback.player.state() == PlaybackState::Idle {
            self.playback.was_playing = false;
            self.set_status("试听结束 · 点空格再次对比听感", StatusKind::Info);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_error_is_never_overwritten_by_end_of_audition_notice() {
        let mut editor = Editor::with_audio_mode(true);
        editor.playback.was_playing = true;
        editor.set_status("Chimera 物理建模合成中（后台线程）…", StatusKind::Info);

        let err_text = "音频设备不可用（请确认耳机/音箱已连接）：NoDevice".to_owned();
        editor.apply_poll_outcome(Some(Err(err_text.clone())));
        assert!(!editor.playback.was_playing);
        assert_eq!(editor.feedback.status, err_text);
        let toast_text = &editor.feedback.toast.as_ref().unwrap().0;
        assert_eq!(toast_text, &err_text);

        editor.poll_playback();
        assert_eq!(editor.feedback.status, err_text);
        assert_eq!(editor.feedback.toast.as_ref().unwrap().1, StatusKind::Error);
    }

    #[test]
    fn natural_audition_end_still_reports_completion_status() {
        let mut editor = Editor::with_audio_mode(true);
        editor.playback.was_playing = true;
        editor.apply_poll_outcome(None);
        assert_eq!(editor.feedback.status, "试听结束 · 点空格再次对比听感");
    }
}
