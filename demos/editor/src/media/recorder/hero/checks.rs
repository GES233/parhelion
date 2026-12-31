use super::*;
use parhelion_app::PinStatus;

impl HeroDirector {
    pub(super) fn verify_caption_check(&self, editor: &Editor, tag: &str, text: &str, t: f64) {
        let ok = match tag {
            "none" => true,
            "healed_effective" => {
                let c = self.live_check(editor);
                c.track_passed && c.pins.iter().all(|p| p.status == PinStatus::Effective)
            }
            "moved_yun_effective" => {
                let c = self.live_check(editor);
                let yun_ok = c
                    .pins
                    .iter()
                    .any(|p| p.note_id == "n_yun" && p.status == PinStatus::Effective);
                let moved = editor
                    .controller
                    .session
                    .snapshot()
                    .note("lead", "n_yun")
                    .is_some_and(|n| n.start_tick == 3360);
                moved && yun_ok
            }
            "lyric_conflict" => {
                let c = self.live_check(editor);
                let dur_pending = c.pins_for_note("n_chuang").iter().any(|p| {
                    p.kind == parhelion_app::PinKind::Duration && p.status == PinStatus::NeedsReview
                });
                let yun_eff = c
                    .pins_for_note("n_yun")
                    .iter()
                    .any(|p| p.status == PinStatus::Effective);
                !c.track_passed && dur_pending && yun_eff
            }
            "split_done" => {
                let snap = editor.controller.session.snapshot();
                let left_ok = snap
                    .note("lead", "n_chuang")
                    .is_some_and(|n| n.end_tick == 1440);
                let right_ok = snap.track("lead").is_some_and(|tr| {
                    tr.notes
                        .iter()
                        .any(|n| n.start_tick == 1440 && n.content.melisma_flag)
                });
                left_ok && right_ok
            }
            "two_effective" => {
                let c = self.live_check(editor);
                c.track_passed && c.effective_count() == 2 && c.pins.len() == 2
            }
            "preflight_open" => {
                editor.editing.pending_gesture.is_some()
                    && editor.controller.session.history_pin().value() == self.preflight_pin
            }
            // 零风险合并现在直接执行（仅手调会暂停发声时才弹预检）；保留旧标签兼容既有时间线 JSON。
            "merged_clean_direct" | "preflight_clean" => {
                let snap = editor.controller.session.snapshot();
                snap.track("lead").is_some_and(|tr| tr.notes.len() == 7)
                    && self.live_check(editor).track_passed
                    && editor.editing.pending_gesture.is_none()
            }
            "conflict_paused" => {
                let c = self.live_check(editor);
                !c.track_passed && c.pins.iter().any(|p| p.status != PinStatus::Effective)
            }
            "inapplicable_kept" => {
                let snap = editor.controller.session.snapshot();
                let left_short = snap
                    .note("lead", "n_chuang")
                    .is_some_and(|n| n.end_tick == 1440);
                let c = self.live_check(editor);
                let pin_kept = c.pins.iter().any(|p| {
                    p.status == PinStatus::Inapplicable
                        && p.points.iter().any(|pt| pt.offset_tick == 300)
                });
                left_short && pin_kept
            }
            "degrade_verified" => {
                let run_ok = editor.receipt.last_degraded_run.as_ref().is_some_and(|r| {
                    r.history_pin_before == r.history_pin_after
                        && r.node_count_before == r.node_count_after
                });
                let c = self.live_check(editor);
                run_ok && !c.track_passed
            }
            "preview_only" => {
                editor.preview_node.is_some()
                    && editor.controller.session.history_pin().value() == self.preview_saved_pin
            }
            "after_exit_preview" => {
                editor.preview_node.is_none()
                    && editor.controller.session.history_pin().value() == self.preview_saved_pin
            }
            "final_seven_effective" => {
                let snap = editor.controller.session.snapshot();
                let seven = snap.track("lead").is_some_and(|tr| tr.notes.len() == 7);
                let c = self.live_check(editor);
                seven && c.track_passed && c.effective_count() == 2
            }
            "preutterance_intro" => {
                let c = self.live_check(editor);
                let dur_eff = c.pins_for_note("n_chuang").iter().any(|p| {
                    p.kind == parhelion_app::PinKind::Duration && p.status == PinStatus::Effective
                });
                let span_pre = editor
                    .cache
                    .token_timing_map
                    .get("n_chuang")
                    .and_then(|ts| ts.first())
                    .zip(
                        editor
                            .controller
                            .session
                            .snapshot()
                            .note("lead", "n_chuang")
                            .map(|n| n.start_tick),
                    )
                    .is_some_and(|(sp, st)| sp.t0_tick < st as f64 - 5.0);
                c.track_passed && dur_eff && span_pre
            }
            "preutterance_stretched" => {
                let c = self.live_check(editor);
                match (
                    self.preut_check,
                    editor
                        .cache
                        .token_timing_map
                        .get("n_chuang")
                        .and_then(|ts| ts.first()),
                ) {
                    (Some((_, target_a, fixed_b)), Some(sp)) => {
                        (sp.t0_tick - target_a).abs() < 0.8
                            && (sp.t1_tick - fixed_b).abs() < 1e-3
                            && c.track_passed
                            && c.pins_for_note("n_chuang").iter().any(|p| {
                                p.kind == parhelion_app::PinKind::Duration
                                    && p.status == PinStatus::Effective
                            })
                    }
                    _ => false,
                }
            }
            "preutterance_restored" => {
                let c = self.live_check(editor);
                match (
                    self.preut_check,
                    editor
                        .cache
                        .token_timing_map
                        .get("n_chuang")
                        .and_then(|ts| ts.first()),
                ) {
                    (Some((orig_a, _, fixed_b)), Some(sp)) => {
                        (sp.t0_tick - orig_a).abs() < 0.05
                            && (sp.t1_tick - fixed_b).abs() < 1e-3
                            && c.track_passed
                            && c.pins_for_note("n_chuang").iter().any(|p| {
                                p.kind == parhelion_app::PinKind::Duration
                                    && p.status == PinStatus::Effective
                            })
                    }
                    _ => false,
                }
            }
            "two_selected" => {
                let c = self.live_check(editor);
                let sel_cnt = editor
                    .cache
                    .receipt_plan
                    .as_ref()
                    .map(|p| {
                        p.items
                            .iter()
                            .filter(|it| {
                                it.action != parhelion_app::RepatchAction::Degrade
                                    && !editor.receipt.receipt_unchecked.contains(&it.old_patch_id)
                            })
                            .count()
                    })
                    .unwrap_or(0);
                sel_cnt == 2 && !c.track_passed && editor.editing.pending_gesture.is_none()
            }
            other => {
                self.fail(format!("unknown caption check tag '{other}'"));
            }
        };
        if !ok {
            let c = self.live_check(editor);
            eprintln!("=== CAPTION CHECK FAIL DUMP === tag={tag} text={text} t={t:.3}");
            eprintln!(
                "tool={:?} selected={:?} pending={} preview={} inline={} history_pin={} track_passed={} pins={} vstart={:.1} ppb={:.2} tp={}",
                editor.panels.tool,
                editor.editing.selected,
                editor.editing.pending_gesture.is_some(),
                editor.preview_node.is_some(),
                editor.editing.inline_lyric.is_some(),
                editor.controller.session.history_pin().value(),
                c.track_passed,
                c.pins.len(),
                editor.view.view_start_tick,
                editor.view.px_per_beat,
                editor.view.top_pitch,
            );
            for pv in &c.pins {
                eprintln!(
                    "  pin {} note={} kind={:?} status={:?} offsets={:?} durs={:?}",
                    pv.id,
                    pv.note_id,
                    pv.kind,
                    pv.status,
                    pv.points.iter().map(|p| p.offset_tick).collect::<Vec<_>>(),
                    pv.durations
                        .iter()
                        .map(|d| (d.index, d.duration_tick))
                        .collect::<Vec<_>>()
                );
            }
            let snap = editor.controller.session.snapshot();
            if let Some(tr) = snap.track("lead") {
                for n in &tr.notes {
                    eprintln!(
                        "  note {} {}..{} pitch={} mel={} lyric={:?}",
                        n.id,
                        n.start_tick,
                        n.end_tick,
                        crate::pitch_support::midi_key(&n.content.pitch),
                        n.content.melisma_flag,
                        n.content.lyric
                    );
                }
            }
            self.fail(format!(
                "caption invariant '{tag}' violated by caption '{text}' at t={t:.3}s"
            ));
        }
    }
}
