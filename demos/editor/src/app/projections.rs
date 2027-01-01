use crate::*;

pub fn tempo_milli_bpm_of(snap: &SessionSnapshot) -> u64 {
    snap.timeline
        .tempo_events
        .iter()
        .find(|event| event.tick == 0)
        .map(|event| event.milli_bpm)
        .unwrap_or(DEFAULT_BPM_MILLI)
}

pub fn bpm_of_snapshot(snap: &SessionSnapshot) -> f64 {
    tempo_milli_bpm_of(snap) as f64 / 1000.0
}

impl EditorApp {
    pub fn duration_limits_for(&self, note_id: &str, index: usize, fallback: i64) -> (i64, i64) {
        self.cache
            .token_timing_map
            .get(note_id)
            .and_then(|ts| ts.get(index))
            .map(|t| crate::pipeline::token_duration_limits_ticks(t.min_dur_tick, t.max_dur_tick))
            .unwrap_or((1, fallback.max(1)))
    }

    pub fn project_bpm_milli(&self) -> u64 {
        tempo_milli_bpm_of(&self.controller.session.snapshot())
    }

    pub fn bpm_for_snapshot(&self, snap: &SessionSnapshot) -> f64 {
        bpm_of_snapshot(snap)
    }

    pub fn view_bpm(&self) -> f64 {
        bpm_of_snapshot(&self.display_snapshot())
    }

    pub fn playback_bpm_for(&self, snap: &SessionSnapshot) -> f64 {
        self.bpm_for_snapshot(snap) * f64::from(self.playback.preview_rate)
    }

    pub fn display_tempo_map_for(&self, snap: &SessionSnapshot) -> RenderTempoMap {
        RenderTempoMap::from_timeline(&snap.timeline, 0, 1.0, crate::DEFAULT_BPM_MILLI)
            .unwrap_or_else(|_| {
                RenderTempoMap::constant(snap.timeline.tpqn, self.bpm_for_snapshot(snap), 0)
            })
    }

    pub fn display_tempo_map(&self) -> RenderTempoMap {
        let snap = self.display_snapshot();
        self.display_tempo_map_for(&snap)
    }

    pub fn playback_tempo_map_for(
        &self,
        snap: &SessionSnapshot,
        start_tick: u64,
    ) -> RenderTempoMap {
        RenderTempoMap::from_timeline(
            &snap.timeline,
            start_tick,
            f64::from(self.playback.preview_rate),
            crate::DEFAULT_BPM_MILLI,
        )
        .unwrap_or_else(|_| {
            RenderTempoMap::constant(snap.timeline.tpqn, self.playback_bpm_for(snap), start_tick)
        })
    }

    fn track_graph_cache_key(
        &self,
        track: Option<&parhelion_app::TrackView>,
    ) -> crate::app::state::GraphCacheKey {
        let Some(track) = track else {
            return (None, None);
        };
        let seam = self
            .controller
            .graph_for(track)
            .ok()
            .flatten()
            .and_then(|graph| graph.spec().seam.clone());
        (track.generation_graph, seam)
    }

    pub fn view_check_report(&self) -> parhelion_app::PinCheckReport {
        if let Some((pin, snap)) = &self.preview_node {
            let current_pin = self.controller.session.history_pin();
            let graph_key = self.track_graph_cache_key(snap.track(&self.editing.track));
            if let Some((cached_pin, cached_current, cached_track, cached_graph, report)) =
                &self.cache.preview_check
                && cached_pin == pin
                && cached_current == &current_pin
                && cached_track == &self.editing.track
                && cached_graph == &graph_key
            {
                return report.clone();
            }
            return self
                .controller
                .session
                .inspect_pins_at(*pin, &self.editing.track, &self.pin_host())
                .unwrap_or_default();
        }
        self.cache.check_cache.clone().unwrap_or_default()
    }

    pub fn project_bpm(&self) -> f64 {
        self.project_bpm_milli() as f64 / 1000.0
    }

    pub fn playback_bpm(&self) -> f64 {
        self.project_bpm() * f64::from(self.playback.preview_rate)
    }

    pub fn check_current(&self) -> parhelion_app::PinCheckReport {
        if let Some(check) = &self.cache.check_cache
            && self
                .cache
                .score_cache_key
                .as_ref()
                .is_some_and(|(_, t, _)| t == &self.editing.track)
        {
            return check.clone();
        }
        self.controller
            .session
            .inspect_pins(&self.editing.track, &self.pin_host())
            .unwrap_or_default()
    }

    pub fn note_pin_count(&self, note_id: &str) -> usize {
        self.cache
            .check_cache
            .as_ref()
            .map(|check| check.pins_for_note(note_id).len())
            .unwrap_or(0)
    }

    pub fn note_has_effective_pitch(&self, note_id: &str) -> bool {
        self.cache.check_cache.as_ref().is_some_and(|check| {
            check
                .lowered_pitch_offsets
                .iter()
                .any(|(id, _)| id == note_id)
                || check
                    .lowered_score_pitch
                    .iter()
                    .any(|(id, _)| id == note_id)
        })
    }

    pub fn sync_after_history_change(&mut self) {
        self.displayed_pin = self.controller.session.history_pin();
        // 游标移动后让对账勾选状态按新位置的默认规则（跨角色不勾）重算，避免沿用旧游标的缓存键。
        self.cache.receipt_key = None;
        let snapshot = self.controller.session.snapshot();
        if snapshot.track(&self.editing.track).is_none()
            && let Some(first) = snapshot.tracks.first()
        {
            self.editing = EditingState {
                track: first.id.clone(),
                ..EditingState::new()
            };
            self.drags = DragState::new();
            self.receipt = ReceiptState::new();
        }
        let track_id = self.editing.track.clone();
        self.editing
            .selected
            .retain(|id| snapshot.note(&track_id, id).is_some());
        self.editing.pending_gesture = None;
        self.preview_node = None;
        let keep_dirty_draft = self
            .editing
            .draft
            .as_ref()
            .is_some_and(|d| d.note_dirty() && d.opened_pin != snapshot.history_pin);
        if !keep_dirty_draft {
            self.editing.draft = self
                .editing
                .selected
                .first()
                .and_then(|id| self.make_draft(&track_id, id));
        }
        // 手调冲突不抢占右栏页签：属性面板保持当前上下文，异常计数由左栏状态与「手调对账」角标提示。
    }

    pub fn refresh_caches(&mut self) {
        self.cache.history.sync(&self.controller.session);
        let snapshot = self.controller.session.snapshot();
        if let Some(track) = snapshot.track(&self.editing.track) {
            let body = self
                .controller
                .voice_body_for(track, self.playback.voice_body);
            self.playback.voice_body = body;
        }
        let graph_key = self.track_graph_cache_key(snapshot.track(&self.editing.track));
        let score_key = (
            snapshot.history_pin,
            self.editing.track.clone(),
            graph_key.clone(),
        );
        if self.cache.score_cache_key.as_ref() != Some(&score_key) {
            let host = self.pin_host();
            self.cache.check_cache = self
                .controller
                .session
                .inspect_pins(&self.editing.track, &host)
                .ok();
            self.cache.phoneme_cache.clear();
            if let Some(track) = snapshot.track(&self.editing.track) {
                self.cache.phoneme_cache = phonetics::note_tokens_by_id(&track.notes);
            }
            self.cache.curve_cache_key = None;
            self.cache.receipt_key = None;
            self.cache.score_cache_key = Some(score_key);
        }

        let preview_key = self.preview_node.as_ref().map(|(pin, snap)| {
            (
                *pin,
                snapshot.history_pin,
                self.editing.track.clone(),
                self.track_graph_cache_key(snap.track(&self.editing.track)),
            )
        });
        if let Some((pin, current_pin, track_id, graph_key)) = &preview_key {
            let fresh = self.cache.preview_check.as_ref().is_some_and(
                |(cached_pin, cached_current, cached_track, cached_graph, _)| {
                    cached_pin == pin
                        && cached_current == current_pin
                        && cached_track == track_id
                        && cached_graph == graph_key
                },
            );
            if !fresh {
                let report = self
                    .controller
                    .session
                    .inspect_pins_at(*pin, track_id, &self.pin_host())
                    .unwrap_or_default();
                self.cache.preview_check = Some((
                    *pin,
                    *current_pin,
                    track_id.clone(),
                    graph_key.clone(),
                    report,
                ));
            }
        } else {
            self.cache.preview_check = None;
        }

        let curve_key = (
            snapshot.history_pin,
            self.editing.track.clone(),
            snapshot.timeline.clone(),
            self.playback.pitch_engine,
            self.playback.voice_body,
        );
        if self.cache.curve_cache_key.as_ref() != Some(&curve_key) {
            if let (Some(track), Some(check)) =
                (snapshot.track(&self.editing.track), &self.cache.check_cache)
            {
                let display_tempo = self.display_tempo_map_for(&snapshot);
                self.cache.curves = curve::sample_display_curves(
                    &track.notes,
                    &display_tempo,
                    self.playback.pitch_engine,
                    check,
                );
                let dur_overrides: Vec<(String, u64, i64)> = check
                    .lowered_durations
                    .iter()
                    .flat_map(|(nid, vals)| vals.iter().map(|(idx, d)| (nid.clone(), *idx, *d)))
                    .collect();
                let planned = crate::pipeline::planned_tokens(
                    &track.notes,
                    &display_tempo,
                    self.playback.voice_body,
                    &dur_overrides,
                )
                .unwrap_or_default();
                self.cache.token_dur_map = planned.durations_sec.into_iter().collect();
                self.cache.token_timing_map = planned.timings.into_iter().collect();
            }
            self.cache.curve_cache_key = Some(curve_key);
        }

        if let Some(check) = &self.cache.check_cache {
            let non_effective: Vec<String> = check
                .pins
                .iter()
                .filter(|p| matches!(p.status, PinStatus::NeedsReview | PinStatus::Inapplicable))
                .map(|p| p.id.clone())
                .collect();
            let rkey = (
                snapshot.history_pin,
                self.editing.track.clone(),
                non_effective.clone(),
            );
            if self.cache.receipt_key.as_ref() != Some(&rkey) {
                self.cache.receipt_plan = if non_effective.is_empty() {
                    None
                } else {
                    self.controller
                        .session
                        .preview_repatch(
                            snapshot.history_pin,
                            &self.editing.track,
                            &non_effective,
                            &self.pin_host(),
                        )
                        .ok()
                };
                // 跨音素角色的时长改挂（如韵母→声母）默认不勾选：对账单不替用户做主。
                let default_unchecked: Vec<String> = self
                    .cache
                    .receipt_plan
                    .as_ref()
                    .map(|p| {
                        p.items
                            .iter()
                            .filter(|it| self.redirect_cross_role(it))
                            .map(|it| it.old_patch_id.clone())
                            .collect()
                    })
                    .unwrap_or_default();
                self.receipt.receipt_unchecked.clear();
                self.receipt.receipt_unchecked.extend(default_unchecked);
                self.cache.receipt_key = Some(rkey);
            }
        }

        self.ensure_conflict_reference();
    }

    /// 若当前轨有未生效手调但还没捕获调整前试听参照，则按当前快照构建多轨参照任务。
    pub fn ensure_conflict_reference(&mut self) {
        let need_conflict_ref = self.receipt.conflict_reference.is_none()
            && self.cache.check_cache.as_ref().is_some_and(|c| {
                !c.track_passed
                    && c.pins.iter().any(|p| {
                        matches!(p.status, PinStatus::NeedsReview | PinStatus::Inapplicable)
                    })
            });
        if need_conflict_ref {
            let snap_now = self.controller.session.snapshot();
            if let Ok(jobs) = self.build_track_jobs(&snap_now, None, false, 0)
                && !jobs.is_empty()
            {
                let cap_pin = snap_now.history_pin.value();
                self.receipt.conflict_reference = Some(ConflictReference {
                    captured_at_pin: cap_pin,
                    jobs,
                    label: "手调暂停参照".to_owned(),
                });
            }
        }
    }

    /// 时长改挂前后音素角色是否不同（如右半韵母 index 0 → 整字声母 index 0）。
    pub fn redirect_cross_role(&self, item: &parhelion_app::RepatchItemView) -> bool {
        if item.action != parhelion_app::RepatchAction::Redirect {
            return false;
        }
        let (Some(b), Some(a)) = (&item.duration_before, &item.duration_after) else {
            return false;
        };
        let role_name = phonetics::SegmentRole::label_zh;
        let after_role = self
            .cache
            .phoneme_cache
            .get(&item.note_id)
            .and_then(|ts| ts.get(a.index as usize))
            .map(|t| role_name(t.role));
        let before_role = self
            .receipt
            .member_labels_before
            .get(&b.member)
            .and_then(|(_, toks)| toks.get(b.index as usize))
            .map(|(_, _, r)| r.as_str());
        match (before_role, after_role) {
            (Some(br), Some(ar)) => br != ar,
            _ => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{bpm_of_snapshot, tempo_milli_bpm_of};

    #[test]
    fn snapshot_tempo_reads_tick_zero_event_or_default() {
        let mut session = parhelion_app::SvsSession::new("tempo-test", "lead", 480).unwrap();
        assert_eq!(
            tempo_milli_bpm_of(&session.snapshot()),
            crate::DEFAULT_BPM_MILLI
        );
        session
            .set_tempo_milli_bpm(session.history_pin(), 96_000)
            .unwrap();
        assert_eq!(tempo_milli_bpm_of(&session.snapshot()), 96_000);
        assert!((bpm_of_snapshot(&session.snapshot()) - 96.0).abs() < 1e-9);
    }

    #[test]
    fn preview_view_uses_preview_tempo_and_check_while_project_keeps_current() {
        let mut editor = crate::Editor::with_audio_mode(true);
        let root_pin = editor.controller.session.history_pin();
        let root_snap = editor.controller.session.snapshot_at(root_pin).unwrap();
        let root_tempo = tempo_milli_bpm_of(&root_snap);
        let new_tempo = root_tempo + 15_000;
        editor
            .controller
            .session
            .set_tempo_milli_bpm(root_pin, new_tempo)
            .unwrap();

        editor.preview_node = Some((root_pin, root_snap));
        editor.refresh_caches();

        assert_eq!(editor.project_bpm_milli(), new_tempo);
        assert_eq!(tempo_milli_bpm_of(&editor.display_snapshot()), root_tempo);
        assert!((editor.view_bpm() - root_tempo as f64 / 1000.0).abs() < 1e-9);
        assert!(
            (editor.playback_bpm_for(&editor.display_snapshot())
                - root_tempo as f64 / 1000.0 * f64::from(editor.playback.preview_rate))
            .abs()
                < 1e-9
        );
        let expected_preview = editor
            .controller
            .session
            .inspect_pins_at(root_pin, &editor.editing.track, &editor.pin_host())
            .unwrap();
        assert_eq!(
            editor.view_check_report().pins.len(),
            expected_preview.pins.len()
        );
        assert!(editor.cache.preview_check.is_some());

        editor.preview_node = None;
        editor.refresh_caches();
        assert_eq!(editor.view_bpm(), editor.project_bpm());
    }
}
