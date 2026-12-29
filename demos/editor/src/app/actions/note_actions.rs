use crate::*;

impl Editor {
    pub fn apply_note_draft(&mut self, use_latest_pin: bool, ctx: &egui::Context) {
        if self.preview_node.is_some() {
            return;
        }
        let Some(draft) = self.editing.draft.clone() else {
            return;
        };
        let expected = if use_latest_pin {
            self.displayed_pin
        } else {
            draft.opened_pin
        };
        let id = draft.note_id.clone();
        let track_id = draft.track_id.clone();
        let result = self
            .controller
            .session
            .update_note(expected, &track_id, &id, draft.content());
        if result.is_ok() {
            self.editing.draft_error = None;
        }
        self.report_edit(result, "已应用歌词 / 音高修改（1 步记录）", ctx);
        if self
            .controller
            .session
            .snapshot()
            .note(&track_id, &id)
            .is_some()
        {
            self.editing.draft = self.make_draft(&track_id, &id);
        }
    }

    pub fn apply_duration_draft(&mut self, ctx: &egui::Context) {
        if self.preview_node.is_some() {
            let _ = ctx;
            return;
        }
        let Some(draft) = self.editing.draft.clone() else {
            return;
        };
        let duration_tick = draft.duration_value.clamp(12, 720);
        let draft_pin = draft.opened_pin;
        let result = self.controller.session.upsert_pin(
            draft_pin,
            &draft.track_id,
            &draft.note_id,
            PinDraft::Duration {
                index: draft.duration_index,
                duration_tick,
            },
            &self.pin_host(),
        );
        self.report_edit(
            result,
            format!(
                "音素时长已更新为 {:.0} ms",
                duration_tick as f64 * 60_000.0 / (self.project_bpm() * 480.0)
            ),
            ctx,
        );
        if let Some(fresh) = self.make_draft(&draft.track_id, &draft.note_id) {
            self.editing.draft = Some(fresh);
        }
    }

    /// 合并前缓存各字组成员（member_index）的音素符号与角色，供对账卡如实显示改挂前后音素。
    pub fn remember_merge_members(&mut self, track_id: &str, note_ids: &[String]) {
        self.receipt.member_labels_before.clear();
        if let Some(tr) = self.controller.session.snapshot().track(track_id) {
            for nid in note_ids {
                if let Some(n) = tr.note(nid) {
                    let member = parhelion_app::note_member_index(&tr.notes, nid).unwrap_or(0);
                    let desc = if n.content.melisma_flag {
                        "右半".to_owned()
                    } else if n.id == "n_chuang" {
                        format!("左半「{}」", n.content.lyric.as_deref().unwrap_or("字"))
                    } else {
                        format!("「{}」", n.content.lyric.as_deref().unwrap_or("字"))
                    };
                    let toks: Vec<MemberPhonemeLabels> = phonetics::note_tokens(n)
                        .into_iter()
                        .map(|t| {
                            let role = match t.role {
                                phonetics::SegmentRole::Onset => "声母",
                                phonetics::SegmentRole::Nucleus => "韵母",
                                phonetics::SegmentRole::Coda => "韵尾",
                            };
                            (t.ipa_label(), t.pinyin_label(), role.to_owned())
                        })
                        .collect();
                    self.receipt
                        .member_labels_before
                        .insert(member, (desc, toks));
                }
            }
        }
    }

    pub fn request_gesture(
        &mut self,
        request: parhelion_app::GestureRequest,
        title: String,
        ctx: &egui::Context,
    ) {
        if self.preview_node.is_some() {
            self.flash(
                "正在只读预览历史版本；请先点「退出预览，回到现在」或按 Esc",
                StatusKind::Warn,
                ctx,
            );
            return;
        }
        if let parhelion_app::GestureRequest::Merge { track_id, note_ids } = &request {
            self.remember_merge_members(track_id, note_ids);
        }
        let host = self.pin_host();
        match self.controller.session.preview_gesture(&request, &host) {
            Ok(preview) => {
                let has_pins = preview.pins_before > 0 || preview.moved_pin_count > 0;
                let risky = preview.non_effective_pins_after > 0;
                if has_pins || risky {
                    self.editing.pending_gesture = Some(PendingGesture {
                        request,
                        preview,
                        expected: self.displayed_pin,
                        title,
                    });
                    self.flash("已生成操作前预检（尚未改动工程）", StatusKind::Info, ctx);
                } else {
                    self.execute_gesture_request(&request, self.displayed_pin, &title, ctx);
                }
            }
            Err(error) => self.flash(app_error_zh(&error), StatusKind::Error, ctx),
        }
    }

    pub fn confirm_pending_gesture(&mut self, ctx: &egui::Context) {
        let Some(pending) = self.editing.pending_gesture.take() else {
            return;
        };
        self.execute_gesture_request(&pending.request, pending.expected, &pending.title, ctx);
    }

    pub fn execute_gesture_request(
        &mut self,
        request: &parhelion_app::GestureRequest,
        expected: HistoryPin,
        title: &str,
        ctx: &egui::Context,
    ) {
        let result = match request {
            parhelion_app::GestureRequest::Split {
                track_id,
                note_id,
                new_id,
                at_tick,
            } => {
                let r = self
                    .controller
                    .session
                    .split_note(expected, track_id, note_id, new_id, *at_tick);
                if r.is_ok() {
                    self.editing.track = track_id.clone();
                }
                r
            }
            parhelion_app::GestureRequest::Merge { track_id, note_ids } => {
                let r = self
                    .controller
                    .session
                    .merge_notes(expected, track_id, note_ids.clone());
                if r.is_ok() {
                    self.editing.track = track_id.clone();
                    self.editing.selected = note_ids.first().cloned().into_iter().collect();
                }
                r
            }
            other => self.controller.session.drag_note_across(expected, other),
        };
        match &result {
            Ok(outcome) if outcome.changed => {
                // 冲突是否自动亮出对账单由 sync_after_history_change 统一决定，
                // 不能在这里无条件覆盖回 Props（否则合并冲突后用户看不到「手调去哪了」）。
                self.sync_after_history_change();
                self.flash(format!("已{title} · 记入 1 步历史"), StatusKind::Good, ctx);
            }
            Ok(_) => self.flash("内容未变化", StatusKind::Info, ctx),
            Err(error) => {
                let msg = app_error_zh(error);
                self.flash(msg, StatusKind::Error, ctx);
            }
        }
    }

    pub fn split_selected_midpoint(&mut self, ctx: &egui::Context) {
        let Some(note_id) = self.editing.selected.first().cloned() else {
            self.flash("请先点选一个音符再拆分", StatusKind::Warn, ctx);
            return;
        };
        let snapshot = self.controller.session.snapshot();
        let Some(note) = snapshot.note(&self.editing.track.clone(), &note_id) else {
            return;
        };
        let raw_mid = (note.start_tick + note.end_tick) / 2;
        let mut at_tick = (raw_mid / self.view.snap) * self.view.snap;
        if at_tick <= note.start_tick || at_tick >= note.end_tick {
            at_tick = raw_mid;
        }
        if at_tick <= note.start_tick || at_tick >= note.end_tick {
            self.flash("音符太短，无法在当前位置拆分", StatusKind::Warn, ctx);
            return;
        }
        let new_id = match self
            .controller
            .session
            .next_available_note_id(&self.editing.track.clone(), &note_id)
        {
            Ok(id) => id,
            Err(error) => {
                self.flash(app_error_zh(&error), StatusKind::Error, ctx);
                return;
            }
        };
        let track_id = self.editing.track.clone();
        self.request_gesture(
            parhelion_app::GestureRequest::Split {
                track_id,
                note_id,
                new_id,
                at_tick,
            },
            "拆分音符".to_owned(),
            ctx,
        );
    }

    pub fn merge_selection_or_next(&mut self, ctx: &egui::Context) {
        let snapshot = self.controller.session.snapshot();
        let track_id = self.editing.track.clone();
        let Some(track) = snapshot.track(&track_id) else {
            return;
        };
        let mut sorted = track.notes.clone();
        sorted.sort_by_key(|n| (n.start_tick, n.id.clone()));

        let ids: Vec<String> = if self.editing.selected.len() >= 2 {
            self.editing.selected.clone()
        } else if let Some(first) = self.editing.selected.first() {
            let pos = sorted.iter().position(|n| &n.id == first);
            match pos {
                Some(i) if i + 1 < sorted.len() => {
                    vec![sorted[i].id.clone(), sorted[i + 1].id.clone()]
                }
                _ => Vec::new(),
            }
        } else {
            Vec::new()
        };
        if ids.is_empty() {
            self.flash(
                "请先选择一个音符（将合并下一相邻音）或点选多个相邻音符",
                StatusKind::Warn,
                ctx,
            );
            return;
        }
        self.request_gesture(
            parhelion_app::GestureRequest::Merge {
                track_id,
                note_ids: ids,
            },
            "合并音符".to_owned(),
            ctx,
        );
    }

    pub fn delete_selected(&mut self, ctx: &egui::Context) {
        if self.editing.selected.is_empty() || self.preview_node.is_some() {
            return;
        }
        let addresses = self
            .editing
            .selected
            .iter()
            .map(|id| parhelion_app::NoteAddress::new(self.editing.track.clone(), id))
            .collect();
        let result = self
            .controller
            .session
            .delete_notes(self.displayed_pin, addresses);
        self.editing.selected.clear();
        self.editing.draft = None;
        self.report_edit(result, "已删除所选音符（连同其手调一并记入一步撤销）", ctx);
    }

    pub fn nudge_selected(&mut self, dtick: i64, dpitch: i64, ctx: &egui::Context) {
        if self.editing.selected.is_empty() || self.preview_node.is_some() {
            return;
        }
        let snapshot = self.controller.session.snapshot();
        let track_id = self.editing.track.clone();
        let mut edits = Vec::new();
        for id in &self.editing.selected {
            if let Some(note) = snapshot.note(&track_id, id) {
                let span = note.end_tick - note.start_tick;
                let new_start = (note.start_tick as i64 + dtick).max(0) as u64;
                edits.push(NoteRetime::new(
                    &track_id,
                    id,
                    new_start,
                    new_start + span,
                    crate::pitch_support::clamp_semitones(
                        &crate::pitch_support::transpose_semitones(&note.content.pitch, dpitch),
                        LOW_PITCH,
                        HIGH_PITCH,
                    ),
                ));
            }
        }
        let result = self
            .controller
            .session
            .retime_notes(self.displayed_pin, edits);
        self.report_edit(result, "已调整音符位置 / 音高（1 步记录）", ctx);
        if let Some(first) = self.editing.selected.first() {
            self.editing.draft = self.make_draft(&track_id, first);
        }
    }
}
