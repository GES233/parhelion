use crate::*;

impl Editor {
    pub fn project_bpm_milli(&self) -> u64 {
        self.controller
            .session
            .snapshot()
            .timeline
            .tempo_events
            .iter()
            .find(|event| event.tick == 0)
            .map(|event| event.milli_bpm)
            .unwrap_or(DEFAULT_BPM_MILLI)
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
                .is_some_and(|(_, t)| t == &self.editing.track)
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
        // 当新的手调冲突出现时自动亮出对账单，不让用户错过「手调去哪了」。
        let host = self.pin_host();
        if let Ok(check) = self.controller.session.inspect_pins(&track_id, &host)
            && !check.track_passed
            && check
                .pins
                .iter()
                .any(|p| matches!(p.status, PinStatus::NeedsReview | PinStatus::Inapplicable))
        {
            self.panels.inspector_tab = InspectorTab::Receipt;
        }
    }

    pub fn refresh_caches(&mut self) {
        self.cache.history.sync(&self.controller.session);
        let snapshot = self.controller.session.snapshot();
        let score_key = (snapshot.history_pin, self.editing.track.clone());
        if self.cache.score_cache_key.as_ref() != Some(&score_key) {
            let host = self.pin_host();
            self.cache.check_cache = self
                .controller
                .session
                .inspect_pins(&self.editing.track, &host)
                .ok();
            self.cache.phoneme_cache.clear();
            if let Some(track) = snapshot.track(&self.editing.track) {
                for note in &track.notes {
                    self.cache
                        .phoneme_cache
                        .insert(note.id.clone(), note_tokens(note));
                }
            }
            self.cache.score_cache_key = Some(score_key);
        }

        let bpm_milli = self.project_bpm_milli();
        let curve_key = (
            snapshot.history_pin,
            self.editing.track.clone(),
            bpm_milli,
            self.playback.pitch_engine,
            self.playback.voice_body,
        );
        if self.cache.curve_cache_key.as_ref() != Some(&curve_key) {
            if let (Some(track), Some(check)) =
                (snapshot.track(&self.editing.track), &self.cache.check_cache)
            {
                self.cache.curves = curve::sample_display_curves(
                    &track.notes,
                    snapshot.timeline.tpqn,
                    self.project_bpm(),
                    self.playback.pitch_engine,
                    check,
                );
                let dur_overrides: Vec<(String, u64, i64)> = check
                    .lowered_durations
                    .iter()
                    .flat_map(|(nid, vals)| vals.iter().map(|(idx, d)| (nid.clone(), *idx, *d)))
                    .collect();
                self.cache.token_dur_map = crate::pipeline::planned_token_durations(
                    &track.notes,
                    snapshot.timeline.tpqn,
                    self.project_bpm(),
                    self.playback.voice_body,
                    &dur_overrides,
                )
                .unwrap_or_default()
                .into_iter()
                .collect();
                self.cache.token_timing_map = crate::pipeline::planned_token_timings(
                    &track.notes,
                    snapshot.timeline.tpqn,
                    self.project_bpm(),
                    self.playback.voice_body,
                    &dur_overrides,
                )
                .unwrap_or_default()
                .into_iter()
                .collect();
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
        let role_name = |r| match r {
            phonetics::SegmentRole::Onset => "声母",
            phonetics::SegmentRole::Nucleus => "韵母",
            phonetics::SegmentRole::Coda => "韵尾",
        };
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
