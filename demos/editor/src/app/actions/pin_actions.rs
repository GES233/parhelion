use crate::*;

/// 「按比例收进音符时长」只收集内置 `pitch_offset` 通道的 Inapplicable pin；
/// 自定义曲线即使越界（Inapplicable）也不混入批次（应用层同样只允许 `pitch_offset`）。
pub(crate) fn rescalable_pitch_pin_ids(check: &parhelion_app::PinCheckReport) -> Vec<String> {
    check
        .pins
        .iter()
        .filter(|p| {
            p.status == PinStatus::Inapplicable
                && p.channel == parhelion::pin_lifecycle::pin_channel::PITCH_OFFSET
        })
        .map(|p| p.id.clone())
        .collect()
}

impl Editor {
    pub fn apply_pitch_preset(&mut self, kind: &str, ctx: &egui::Context) {
        let Some(note_id) = self.editing.selected.first().cloned() else {
            self.flash("先选中一个音符", StatusKind::Warn, ctx);
            return;
        };
        let snapshot = self.controller.session.snapshot();
        let Some(note) = snapshot.note(&self.editing.track.clone(), &note_id) else {
            return;
        };
        let span = note.end_tick - note.start_tick;
        if span < 40 {
            self.flash("音符过短，放不下曲线控制点", StatusKind::Warn, ctx);
            return;
        }
        let points = match kind {
            "scoop" => vec![
                LocalPoint::from_offset_milli((span as f64 * 0.06).round() as i64, -1500),
                LocalPoint::from_offset_milli((span as f64 * 0.42).round() as i64, -200),
                LocalPoint::from_offset_milli((span as f64 * 0.92).round() as i64, 0),
            ],
            "lift" => vec![
                LocalPoint::from_offset_milli((span as f64 * 0.15).round() as i64, 0),
                LocalPoint::from_offset_milli((span as f64 * 0.55).round() as i64, 350),
                LocalPoint::from_offset_milli((span as f64 * 0.85).round() as i64, 900),
            ],
            "straight" => vec![
                LocalPoint::from_offset_milli((span as f64 * 0.08).round() as i64, -1800),
                LocalPoint::from_offset_milli((span as f64 * 0.85).round() as i64, -150),
            ],
            _ => Vec::new(),
        };
        let result = self.controller.session.upsert_pin(
            self.displayed_pin,
            &self.editing.track.clone(),
            &note_id,
            PinDraft::PitchOffset(points),
            &self.pin_host(),
        );
        self.report_edit(
            result,
            "已写入手调曲线（1 步记录，可在下方拖动控制点）",
            ctx,
        );
    }

    pub fn clear_note_pins(&mut self, note_id: &str, ctx: &egui::Context) {
        let Some(check) = &self.cache.check_cache else {
            return;
        };
        let ids: Vec<String> = check
            .pins
            .iter()
            .filter(|p| p.note_id == note_id)
            .map(|p| p.id.clone())
            .collect();
        let result = self.controller.session.discard_pins(
            self.displayed_pin,
            &self.editing.track.clone(),
            &ids,
            "discard_pin",
        );
        self.report_edit(result, "已移除该音符的手调（可撤销恢复）", ctx);
        self.editing.draft = self.make_draft(&self.editing.track.clone(), note_id);
    }

    /// 仅覆盖选中音符的读音（写入显式音素），保留音符当前歌词不变。
    pub fn apply_pronunciation(&mut self, pinyin: &str, ctx: &egui::Context) {
        self.apply_pronunciation_inner(None, pinyin, ctx);
    }

    #[cfg(feature = "demo-harness")]
    pub(crate) fn set_lyric_and_pronunciation(
        &mut self,
        lyric: &str,
        pinyin: &str,
        ctx: &egui::Context,
    ) {
        self.apply_pronunciation_inner(Some(lyric.to_owned()), pinyin, ctx);
    }

    fn apply_pronunciation_inner(
        &mut self,
        force_lyric: Option<String>,
        pinyin: &str,
        ctx: &egui::Context,
    ) {
        if self.preview_node.is_some() {
            return;
        }
        let Some(note_id) = self.editing.selected.first().cloned() else {
            return;
        };
        let snapshot = self.controller.session.snapshot();
        let Some(note) = snapshot.note(&self.editing.track.clone(), &note_id) else {
            return;
        };
        let mut content = note.content();
        if let Some(lyric) = force_lyric.as_ref() {
            content.lyric = Some(lyric.clone());
        }
        content.explicit_phonemes = phonetics::explicit_codes_for_pinyin(pinyin);
        let result = self.controller.session.update_note(
            self.displayed_pin,
            &self.editing.track.clone(),
            &note_id,
            content,
        );
        let msg = if force_lyric.is_some() {
            format!("已切换读音为 {pinyin} · 观察弯音与时长 pin 的不同裁决")
        } else {
            format!("已切换读音为 {pinyin}（写入显式音素，可清空恢复词典）")
        };
        self.report_edit(result, msg, ctx);
        self.editing.draft = self.make_draft(&self.editing.track.clone(), &note_id);
    }

    pub fn apply_repatch_checked(&mut self, ctx: &egui::Context) {
        if self.preview_node.is_some() {
            return;
        }
        self.refresh_caches();
        self.ensure_conflict_reference();
        let Some(plan) = &self.cache.receipt_plan else {
            return;
        };
        let selected: Vec<String> = plan
            .items
            .iter()
            .filter(|item| {
                item.action != parhelion_app::RepatchAction::Degrade
                    && !self.receipt.receipt_unchecked.contains(&item.old_patch_id)
            })
            .map(|item| item.old_patch_id.clone())
            .collect();
        if selected.is_empty() {
            self.flash(
                "请至少勾选一项「原样保留」或「改挂位置」的手调",
                StatusKind::Warn,
                ctx,
            );
            return;
        }
        let count = selected.len();
        match self.controller.session.apply_repatch(
            self.displayed_pin,
            &self.editing.track.clone(),
            &selected,
            &self.pin_host(),
        ) {
            Ok(outcome) => {
                let after_pin = outcome.edit.history_pin;
                self.displayed_pin = after_pin;
                self.sync_after_history_change();
                self.receipt.last_repatch_done = Some(LastRepatchSummary {
                    applied_count: count as u64,
                    cursor_after: after_pin,
                    degraded_left: outcome.preview.degraded_count,
                });
                self.receipt.last_degraded_run = None;
                let msg = format!("已应用 {count} 处调整并记入 1 步历史 · 按一次 Ctrl+Z 整组退回");
                self.flash(msg, StatusKind::Good, ctx);
            }
            Err(error) => self.flash(app_error_zh(&error), StatusKind::Error, ctx),
        }
    }

    pub fn run_all_degraded_to_prove_zero_edge(&mut self, ctx: &egui::Context) {
        self.refresh_caches();
        let Some(plan) = &self.cache.receipt_plan else {
            return;
        };
        let ids: Vec<String> = plan
            .items
            .iter()
            .filter(|i| i.action == parhelion_app::RepatchAction::Degrade)
            .map(|i| i.old_patch_id.clone())
            .collect();
        if ids.is_empty() {
            return;
        }
        let before_nodes = self.controller.session.history_nodes().len();
        let before_pin = self.displayed_pin;
        match self.controller.session.apply_repatch(
            before_pin,
            &self.editing.track.clone(),
            &ids,
            &self.pin_host(),
        ) {
            Ok(outcome) => {
                let after_nodes = self.controller.session.history_nodes().len();
                let after_pin = outcome.edit.history_pin;
                self.receipt.last_degraded_run = Some(LastDegradedRun {
                    checked_count: ids.len(),
                    history_pin_before: before_pin,
                    history_pin_after: after_pin,
                    node_count_before: before_nodes,
                    node_count_after: after_nodes,
                });
                self.receipt.last_repatch_done = None;
                self.displayed_pin = after_pin;
                self.flash(
                    format!(
                        "已验证：乐谱与手调原数据均未改动（修改记录仍为 {} 条）",
                        after_nodes
                    ),
                    StatusKind::Good,
                    ctx,
                );
            }
            Err(error) => self.flash(app_error_zh(&error), StatusKind::Error, ctx),
        }
    }

    /// 按精确 `channel` 卸载某音符的一笔手调（不影响同音符其他通道）；一次调用至多一条历史边。
    pub(crate) fn discard_channel_pin(
        &mut self,
        track_id: &str,
        note_id: &str,
        channel: &str,
        ctx: &egui::Context,
    ) {
        if self.preview_node.is_some() {
            return;
        }
        self.refresh_caches();
        let ids: Vec<String> = self
            .cache
            .check_cache
            .as_ref()
            .map(|check| {
                check
                    .pins
                    .iter()
                    .filter(|p| p.note_id == note_id && p.channel == channel)
                    .map(|p| p.id.clone())
                    .collect()
            })
            .unwrap_or_default();
        if ids.is_empty() {
            return;
        }
        let label = self.pin_display_label(channel, parhelion_app::PinKind::PitchOffset);
        let result =
            self.controller
                .session
                .discard_pins(self.displayed_pin, track_id, &ids, "discard_pin");
        self.report_edit(result, format!("已移除「{label}」手调（可撤销）"), ctx);
        self.refresh_caches();
    }

    pub fn rescale_all_degraded(&mut self, ctx: &egui::Context) {
        if self.preview_node.is_some() {
            return;
        }
        self.refresh_caches();
        let ids: Vec<String> = self
            .cache
            .check_cache
            .as_ref()
            .map(rescalable_pitch_pin_ids)
            .unwrap_or_default();
        if ids.is_empty() {
            return;
        }
        let result = self.controller.session.rescale_pitch_pins_into_notes(
            self.controller.session.history_pin(),
            &self.editing.track.clone(),
            &ids,
            &self.pin_host(),
        );
        if result.is_ok() {
            self.receipt.last_degraded_run = None;
        }
        self.report_edit(
            result,
            "已按比例收进音符时长并恢复手调（新增 1 条修改记录，可整组撤销）",
            ctx,
        );
        self.editing.draft = self
            .editing
            .selected
            .first()
            .and_then(|id| self.make_draft(&self.editing.track.clone(), id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DemoScene;
    use crate::app::scenes::scene_session;

    #[test]
    fn pronunciation_override_preserves_selected_note_lyric_and_is_undoable() {
        let ctx = egui::Context::default();
        let session = scene_session(DemoScene::Studio, &Editor::with_audio_mode(true).pin_host());
        let mut editor = Editor::with_audio_mode(true);
        editor.install_project(session, "lead".into(), "test.json".into(), true);
        editor
            .controller
            .session
            .insert_note(
                editor.controller.session.history_pin(),
                "lead",
                parhelion_app::NewNote::new("poly_yue", 20000, 20480, 60),
            )
            .unwrap();
        editor
            .controller
            .session
            .update_note(
                editor.controller.session.history_pin(),
                "lead",
                "poly_yue",
                parhelion_app::NoteContent {
                    pitch: 60.into(),
                    lyric: Some("乐".to_owned()),
                    explicit_phonemes: None,
                    melisma_flag: false,
                },
            )
            .unwrap();
        editor.displayed_pin = editor.controller.session.history_pin();
        editor.select_single("poly_yue");

        editor.apply_pronunciation("yue4", &ctx);
        let snap = editor.controller.session.snapshot();
        let note = snap.track("lead").unwrap().note("poly_yue").unwrap();
        assert_eq!(note.content.lyric.as_deref(), Some("乐"));
        assert_eq!(
            note.content.explicit_phonemes,
            phonetics::explicit_codes_for_pinyin("yue4")
        );
        assert_eq!(editor.editing.draft.as_ref().unwrap().lyric, "乐");

        let pin = editor.controller.session.history_pin();
        editor.controller.session.undo(pin).unwrap();
        let undone = editor.controller.session.snapshot();
        let n2 = undone.track("lead").unwrap().note("poly_yue").unwrap();
        assert_eq!(n2.content.lyric.as_deref(), Some("乐"));
        assert!(n2.content.explicit_phonemes.is_none());
    }
}
