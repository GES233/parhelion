use super::*;
use crate::roll::pitch_to_y_f;

impl HeroDirector {
    pub(super) fn init_beat_merge(
        &mut self,
        bid: &str,
        b: &HeroBeat,
        ctx: &egui::Context,
        editor: &mut Editor,
        bus: &mut SequenceAudioBus,
    ) {
        match bid {
            "preflight_merge" => {
                let sel_l_t = self.msec(b, "sel_l_at");
                let sel_r_t = self.msec(b, "sel_r_at");
                let shift_mods = Modifiers {
                    shift: true,
                    ..Default::default()
                };
                if let Some(rl) =
                    self.note_rect_at(editor, ctx.screen_rect(), b, "n_chuang", sel_l_t)
                {
                    self.schedule_click_at(rl.center(), sel_l_t, Modifiers::NONE);
                } else {
                    self.fail("left chuang missing in preflight beat");
                }
                let (geom_r, rt2, rh2, _) =
                    self.geom_and_layout(ctx.screen_rect(), editor, b, sel_r_t);
                let rx = geom_r.tick_to_x(1560.0);
                let tp2 = Self::viewport_at(b, sel_r_t)
                    .map(|v| v.2)
                    .unwrap_or(editor.top_pitch_f());
                let ry2 = pitch_to_y_f(69.0, rt2, tp2, rh2);
                self.schedule_click_at(Pos2::new(rx, ry2), sel_r_t, shift_mods);
                self.add_sfx(
                    bus,
                    self.msec(b, "merge_confirm_at") + 0.12,
                    UiSfxKind::Merge,
                    0.6,
                );
                self.add_sfx(
                    bus,
                    self.msec(b, "merge_confirm_at") + 0.42,
                    UiSfxKind::Warn,
                    0.45,
                );
            }
            "explain_redirect" => {
                self.add_sfx(
                    bus,
                    self.msec(b, "explain_at") + 0.05,
                    UiSfxKind::Tick,
                    0.35,
                );
            }
            "heal_and_ab" => {
                self.add_sfx(bus, self.msec(b, "check_at") + 0.06, UiSfxKind::Tick, 0.4);
                self.add_sfx(bus, self.msec(b, "apply_at") + 0.12, UiSfxKind::Chime, 0.65);
            }
            "undo_redo" => {
                let undo_f = self.mark_f(b, "undo_at");
                let redo_f = self.mark_f(b, "redo_at");
                let cmd = Modifiers {
                    ctrl: true,
                    command: true,
                    ..Default::default()
                };
                let cmd_shift = Modifiers {
                    ctrl: true,
                    command: true,
                    shift: true,
                    ..Default::default()
                };
                self.push_key_tap(undo_f, Key::Z, cmd);
                self.push_key_tap(redo_f, Key::Z, cmd_shift);
                self.keycap_windows.push(KeycapWindow {
                    start: self.msec(b, "undo_at") - 0.06,
                    end: self.msec(b, "undo_at") + 1.2,
                    label: "Ctrl+Z".to_owned(),
                });
                self.keycap_windows.push(KeycapWindow {
                    start: self.msec(b, "redo_at") - 0.06,
                    end: self.msec(b, "redo_at") + 1.2,
                    label: "Ctrl+Shift+Z".to_owned(),
                });
                self.add_sfx(bus, self.msec(b, "undo_at") + 0.02, UiSfxKind::Rewind, 0.6);
                self.add_sfx(bus, self.msec(b, "redo_at") + 0.06, UiSfxKind::Chime, 0.5);
            }
            "time_machine_ab" => {
                self.add_sfx(
                    bus,
                    self.msec(b, "open_hist_at") + 0.08,
                    UiSfxKind::Tick,
                    0.4,
                );
                self.add_sfx(
                    bus,
                    self.msec(b, "pick_card_at") + 0.1,
                    UiSfxKind::Snap,
                    0.45,
                );
                self.add_sfx(bus, self.msec(b, "esc_at") + 0.02, UiSfxKind::Rewind, 0.4);
            }
            _ => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn apply_frame_merge(
        &mut self,
        bid: &str,
        b: &HeroBeat,
        _ctx: &egui::Context,
        editor: &mut Editor,
        bus: &mut SequenceAudioBus,
        f: u32,
        t: f64,
    ) {
        match bid {
            "preflight_merge" => {
                let pf_open_f = self.mark_f(b, "pf_open_at");
                if f == pf_open_f {
                    self.preflight_pin = editor.controller.session.history_pin().value();
                }
                self.lazy_click_frame(
                    "pf_merge_open",
                    f,
                    pf_open_f,
                    "merge_btn",
                    editor,
                    Modifiers::NONE,
                );

                let confirm_f = self.mark_f(b, "merge_confirm_at");
                if f == confirm_f {
                    editor.receipt.conflict_reference = None;
                }
                self.lazy_click_frame(
                    "pf_merge_confirm",
                    f,
                    confirm_f,
                    "preflight_confirm",
                    editor,
                    Modifiers::NONE,
                );

                if self.once("pf_merge_post_ui", f == confirm_f + 5) {
                    let c = self.live_check(editor);
                    let plan_items = editor
                        .cache
                        .receipt_plan
                        .as_ref()
                        .map(|p| p.items.len())
                        .unwrap_or(0);
                    if c.track_passed || plan_items != 2 {
                        self.fail(format!("after merge confirm expected 2-item conflict receipt, got pass={} plan_items={plan_items} pins={}", c.track_passed, c.pins.len()));
                    }
                    editor.panels.inspector_tab = InspectorTab::Receipt;
                    editor.panels.bottom_lane = BottomLane::PitchOffset;
                }
                let keep_t = self.msec(b, "merge_confirm_at") + 0.6;
                if self.once("pf_spotlight_keep", t >= keep_t) {
                    let idx = editor
                        .cache
                        .receipt_plan
                        .as_ref()
                        .and_then(|p| {
                            p.items
                                .iter()
                                .position(|i| i.action == parhelion_app::RepatchAction::Keep)
                        })
                        .unwrap_or(0);
                    editor.guide.card_spotlight.push((idx, t));
                }
                let red_t = self.msec(b, "merge_confirm_at") + 1.4;
                if self.once("pf_spotlight_red", t >= red_t) {
                    let idx = editor
                        .cache
                        .receipt_plan
                        .as_ref()
                        .and_then(|p| {
                            p.items
                                .iter()
                                .position(|i| i.action == parhelion_app::RepatchAction::Redirect)
                        })
                        .unwrap_or(1);
                    editor.guide.card_spotlight.push((idx, t));
                }
            }
            "explain_redirect" => {
                if self.once("explain_keep_spotlight", t >= self.msec(b, "keep_hl_at")) {
                    let idx = editor
                        .cache
                        .receipt_plan
                        .as_ref()
                        .and_then(|p| {
                            p.items
                                .iter()
                                .position(|i| i.action == parhelion_app::RepatchAction::Keep)
                        })
                        .unwrap_or(0);
                    editor.guide.card_spotlight.push((idx, t));
                }
                let explain_f = self.mark_f(b, "explain_at");
                if self.once(
                    "explain_lane_set",
                    f >= explain_f.saturating_sub(20) && f < explain_f,
                ) {
                    editor.panels.bottom_lane = BottomLane::Duration;
                }
                let ridx_ex = editor
                    .cache
                    .receipt_plan
                    .as_ref()
                    .and_then(|p| {
                        p.items
                            .iter()
                            .position(|i| i.action == parhelion_app::RepatchAction::Redirect)
                    })
                    .unwrap_or(1);
                let key_ex = format!("explain_{ridx_ex}");
                let ex_ready = f >= explain_f.saturating_sub(18)
                    && f < explain_f
                    && editor.ui_hit_rects.contains_key(&key_ex);
                if self.once("explain_btn_sched", ex_ready) {
                    let r = editor.ui_hit_rects[&key_ex];
                    self.schedule_click_at(
                        r.center(),
                        explain_f as f64 / self.fps,
                        Modifiers::NONE,
                    );
                } else if f >= explain_f && !self.executed_once.contains("explain_btn_sched") {
                    self.fail(format!(
                        "missing ui_hit_rects '{key_ex}' by explain click frame"
                    ));
                }
                if self.once("explain_active_check", f == explain_f + 6)
                    && editor.receipt.explain_anim.is_none()
                {
                    self.fail("explain_anim not active after clicking 演示移动过程");
                }
            }
            "heal_and_ab" => {
                let apply_f = self.mark_f(b, "apply_at");
                let check_f = self.mark_f(b, "check_at");
                if f <= check_f {
                    if let Some(r_idx) = editor.cache.receipt_plan.as_ref().and_then(|p| {
                        p.items
                            .iter()
                            .position(|it| it.action == parhelion_app::RepatchAction::Redirect)
                    }) {
                        let key_cb = format!("receipt_check_{r_idx}");
                        self.lazy_click_frame(
                            "heal_check_redirect_cb",
                            f,
                            check_f,
                            &key_cb,
                            editor,
                            Modifiers::NONE,
                        );
                    } else {
                        self.fail(
                            "heal_and_ab expected a Redirect item in receipt_plan before check",
                        );
                    }
                }
                if self.once("heal_cb_checked_verify", f == check_f + 12)
                    && !editor.receipt.receipt_unchecked.is_empty()
                {
                    self.fail(format!(
                        "heal checkbox click did not clear receipt_unchecked: {}",
                        editor.receipt.receipt_unchecked.len()
                    ));
                }
                self.lazy_click_frame(
                    "heal_apply_btn",
                    f,
                    apply_f,
                    "receipt_apply",
                    editor,
                    Modifiers::NONE,
                );
                if self.once("heal_post_and_ab", f == apply_f + 6) {
                    let c = self.live_check(editor);
                    if !c.track_passed || c.effective_count() != 2 {
                        self.fail(format!(
                            "heal_and_ab expected 2 effective pins after apply, got pass={} eff={}",
                            c.track_passed,
                            c.effective_count()
                        ));
                    }
                    editor.panels.bottom_lane = BottomLane::PitchOffset;
                    editor.panels.inspector_tab = InspectorTab::Receipt;
                    let ma = self.conflict_master(editor, bus);
                    let mb =
                        self.master_for_pin(editor, bus, editor.controller.session.history_pin());
                    let bar1_def = self.timeline.slice_defs.bar1.clone();
                    let ab_a = self.msec(b, "ab_a_start");
                    let ab_b = self.msec(b, "ab_b_start");
                    self.schedule_ab_pair(
                        bus,
                        &ma,
                        &mb,
                        &bar1_def,
                        ab_a,
                        ab_b,
                        "A · 手调暂停时",
                        "B · 手调恢复后",
                        Some((1200.0, "n_chuang")),
                    );
                }
            }
            "undo_redo" => {
                let undo_f = self.mark_f(b, "undo_at");
                let redo_f = self.mark_f(b, "redo_at");
                if self.once("undo_verify", f == undo_f + 5) {
                    let c = self.live_check(editor);
                    if c.track_passed {
                        self.fail("Ctrl+Z undo did not restore merge conflict");
                    }
                    editor.panels.inspector_tab = InspectorTab::Receipt;
                    editor.panels.bottom_lane = BottomLane::PitchOffset;
                }
                if self.once("redo_verify", f == redo_f + 5) {
                    let c = self.live_check(editor);
                    if !c.track_passed || c.effective_count() != 2 {
                        self.fail("Ctrl+Shift+Z redo did not restore healed state");
                    }
                    editor.panels.inspector_tab = InspectorTab::Receipt;
                }
            }
            "time_machine_ab" => {
                let open_f = self.mark_f(b, "open_hist_at");
                self.lazy_click_frame(
                    "tm_open_drawer",
                    f,
                    open_f,
                    "history_btn",
                    editor,
                    Modifiers::NONE,
                );

                let pick_f = self.mark_f(b, "pick_card_at");
                let hist_node = editor
                    .controller
                    .session
                    .history_nodes()
                    .into_iter()
                    .find(|n| n.label.as_deref() == Some("upsert_pins"));
                if let Some(node) = &hist_node {
                    let key = format!("hist_card_{}", node.pin.value());
                    let ready = f >= pick_f.saturating_sub(18)
                        && f < pick_f
                        && editor.panels.history_open
                        && editor.ui_hit_rects.contains_key(&key);
                    if self.once("tm_card_sched", ready) {
                        self.preview_saved_pin = editor.controller.session.history_pin().value();
                        let r = editor.ui_hit_rects[&key];
                        self.schedule_click_at(
                            r.center(),
                            pick_f as f64 / self.fps,
                            Modifiers::NONE,
                        );
                    } else if f >= pick_f && !self.executed_once.contains("tm_card_sched") {
                        self.fail(format!(
                            "history card '{key}' not ready by click frame (history_open={})",
                            editor.panels.history_open
                        ));
                    }
                } else if self.once("tm_node_missing_fail", f >= pick_f) {
                    self.fail("upsert_pins history node not found for time machine preview");
                }
                if self.once("tm_preview_and_audio", f == pick_f + 6) {
                    let Some((hpin, _snap)) = editor.preview_node.clone() else {
                        self.fail("clicking history card did not open read-only preview");
                    };
                    editor.panels.bottom_lane = BottomLane::PitchOffset;
                    // 确保快照内容与现在确实不同（拆分右半 vs 合回整字）
                    let preview_notes = _snap.track("lead").map(|tr| tr.notes.len()).unwrap_or(0);
                    let now_notes = editor
                        .controller
                        .session
                        .snapshot()
                        .track("lead")
                        .map(|tr| tr.notes.len())
                        .unwrap_or(0);
                    if preview_notes == now_notes {
                        self.fail(format!("preview snapshot has same note count {preview_notes} as current — uninformative preview"));
                    }
                    let ma =
                        self.master_for_pin(editor, bus, editor.controller.session.history_pin());
                    let mb = self.master_for_pin(editor, bus, hpin);
                    let bar1_def = self.timeline.slice_defs.bar1.clone();
                    let ab_a = self.msec(b, "ab_a_start");
                    let ab_b = self.msec(b, "ab_b_start");
                    self.schedule_ab_pair(
                        bus,
                        &ma,
                        &mb,
                        &bar1_def,
                        ab_a,
                        ab_b,
                        "A · 现在的工程",
                        "B · 历史版本快照",
                        None,
                    );
                }
                // Esc 已在 init 或这里排程：放在这里排程避免 init 时序遗漏
                if self.once(
                    "tm_esc_scheduled",
                    f >= self.mark_f(b, "esc_at").saturating_sub(18)
                        && f < self.mark_f(b, "esc_at"),
                ) {
                    self.push_key_tap(self.mark_f(b, "esc_at"), Key::Escape, Modifiers::NONE);
                }
                let esc_f = self.mark_f(b, "esc_at");
                if self.once("tm_esc_verify", f == esc_f + 5)
                    && (editor.preview_node.is_some()
                        || editor.controller.session.history_pin().value()
                            != self.preview_saved_pin)
                {
                    self.fail("Esc did not exit preview cleanly or history pin changed");
                }
                let close_f = self.mark_f(b, "close_hist_at");
                self.lazy_click_frame(
                    "tm_close_drawer",
                    f,
                    close_f,
                    "history_btn",
                    editor,
                    Modifiers::NONE,
                );
            }
            _ => {}
        }
    }
}
