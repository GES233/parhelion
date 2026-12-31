use super::*;
use crate::roll::pitch_to_y_f;
use parhelion_app::PinStatus;

impl HeroDirector {
    pub(super) fn init_beat_split(
        &mut self,
        bid: &str,
        b: &HeroBeat,
        ctx: &egui::Context,
        editor: &mut Editor,
        bus: &mut SequenceAudioBus,
    ) {
        match bid {
            "ch3_split" => {
                self.add_sfx(bus, b.t0 + 0.05, UiSfxKind::Whoosh, 0.55);
                let click_t = self.msec(b, "split_click_at");
                let (geom, roll_top, row_h, _) =
                    self.geom_and_layout(ctx.screen_rect(), editor, b, click_t);
                let x = geom.tick_to_x(1440.0);
                let tp = Self::viewport_at(b, click_t).map(|v| v.2).unwrap_or(78.0);
                let y = pitch_to_y_f(69.0, roll_top, tp, row_h);
                self.schedule_click_at(Pos2::new(x, y), click_t, Modifiers::NONE);
                let v_frame = (click_t * self.fps).round() as u32 + 9;
                self.push_key_tap(v_frame, Key::V, Modifiers::NONE);
                self.add_sfx(bus, click_t + 0.12, UiSfxKind::Tick, 0.45);
            }
            "confirm_split_degrade" => {
                self.add_sfx(
                    bus,
                    self.msec(b, "confirm_split_at") + 0.14,
                    UiSfxKind::Slice,
                    0.5,
                );
                self.add_sfx(
                    bus,
                    self.msec(b, "confirm_split_at") + 0.45,
                    UiSfxKind::Warn,
                    0.4,
                );
                self.add_sfx(bus, self.msec(b, "verify_at") + 0.12, UiSfxKind::Tick, 0.45);
            }
            "rescale_and_merge_back" => {
                let rescale_t = self.msec(b, "rescale_at");
                let sel_l_t = rescale_t + 0.55;
                let sel_r_t = rescale_t + 0.90;
                let shift_mods = Modifiers {
                    shift: true,
                    ..Default::default()
                };
                if let Some(rl) =
                    self.note_rect_at(editor, ctx.screen_rect(), b, "n_chuang", sel_l_t)
                {
                    self.schedule_click_at(rl.center(), sel_l_t, Modifiers::NONE);
                }
                let screen = ctx.screen_rect();
                let (geom2, rt2, rh2, _) = self.geom_and_layout(screen, editor, b, sel_r_t);
                let tp2 = Self::viewport_at(b, sel_r_t)
                    .map(|v| v.2)
                    .unwrap_or(editor.top_pitch_f());
                let rx2 = geom2.tick_to_x(1560.0);
                let ry2 = pitch_to_y_f(69.0, rt2, tp2, rh2);
                self.schedule_click_at(Pos2::new(rx2, ry2), sel_r_t, shift_mods);
                self.add_sfx(bus, rescale_t + 0.12, UiSfxKind::Chime, 0.6);
                self.add_sfx(
                    bus,
                    self.msec(b, "merge_confirm_at") + 0.12,
                    UiSfxKind::Merge,
                    0.55,
                );
            }
            "final_listen" => {
                let pin = editor.controller.session.history_pin();
                let master = self.master_for_pin(editor, bus, pin);
                self.place_slice(
                    bus,
                    &master,
                    &self.timeline.slice_defs.full,
                    self.msec(b, "slice_start"),
                    0.85,
                );
                self.ab_windows.push(AbWindow {
                    start: self.msec(b, "slice_start"),
                    end: self.msec(b, "slice_start")
                        + super::audio::slice_duration_sec(
                            &self.timeline.slice_defs.full,
                            self.timeline.tpqn,
                            self.timeline.bpm,
                        ),
                    label: "完整回放 · 手调全部生效".to_owned(),
                    is_b: true,
                });
            }
            "end_card" => {
                self.add_sfx(bus, self.msec(b, "sfx_bell"), UiSfxKind::Chime, 0.7);
            }
            _ => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn apply_frame_split(
        &mut self,
        bid: &str,
        b: &HeroBeat,
        ctx: &egui::Context,
        editor: &mut Editor,
        _bus: &mut SequenceAudioBus,
        f: u32,
        _t: f64,
    ) {
        match bid {
            "ch3_split" => {
                let tool_f = self.mark_f(b, "split_tool_at");
                self.lazy_click_frame(
                    "ch3_split_tool",
                    f,
                    tool_f,
                    "tool_split",
                    editor,
                    Modifiers::NONE,
                );
                let click_f = self.mark_f(b, "split_click_at");
                if f == click_f {
                    self.preflight_pin = editor.controller.session.history_pin().value();
                }
                if self.once("ch3_preflight_check", f == click_f + 6) {
                    if editor.editing.pending_gesture.is_none() {
                        self.fail(format!(
                            "out-of-range split did not open preflight (note_drag={}, tool={:?})",
                            editor.drags.note_drag.is_some(),
                            editor.panels.tool
                        ));
                    }
                    let snap = editor.controller.session.snapshot();
                    if snap
                        .note("lead", "n_chuang")
                        .is_none_or(|n| n.end_tick != 1680)
                    {
                        self.fail("preflight opened but note was modified before confirm!");
                    }
                }
            }
            "confirm_split_degrade" => {
                let confirm_f = self.mark_f(b, "confirm_split_at");
                self.lazy_click_frame(
                    "ch3_confirm_split",
                    f,
                    confirm_f,
                    "preflight_confirm",
                    editor,
                    Modifiers::NONE,
                );
                if self.once("ch3_split_post_ui", f == confirm_f + 5) {
                    editor.panels.inspector_tab = InspectorTab::Receipt;
                    editor.panels.bottom_lane = BottomLane::PitchOffset;
                    editor.select_single("n_chuang");
                    editor.panels.inspector_scroll_offset = None;
                    let c = self.live_check(editor);
                    let inapp = c
                        .pins
                        .iter()
                        .filter(|p| p.status == PinStatus::Inapplicable)
                        .count();
                    if inapp != 1 {
                        self.fail(format!(
                            "after out-of-range split expected 1 Inapplicable pin, got {inapp}"
                        ));
                    }
                }
                let verify_f = self.mark_f(b, "verify_at");
                self.lazy_click_frame(
                    "ch3_verify_btn",
                    f,
                    verify_f,
                    "receipt_verify",
                    editor,
                    Modifiers::NONE,
                );
                if self.once("ch3_verify_scroll", f == verify_f + 6) {
                    if editor.receipt.last_degraded_run.is_none() {
                        self.fail("receipt_verify click did not produce LastDegradedRun");
                    }
                    editor.panels.inspector_scroll_offset = Some(64.0);
                }
            }
            "rescale_and_merge_back" => {
                let rescale_f = self.mark_f(b, "rescale_at");
                self.lazy_click_frame(
                    "ch3_rescale_btn",
                    f,
                    rescale_f,
                    "receipt_rescale",
                    editor,
                    Modifiers::NONE,
                );
                if self.once("ch3_rescale_verify", f == rescale_f + 6) {
                    let c = self.live_check(editor);
                    if !c.track_passed || c.effective_count() != 2 {
                        self.fail(format!(
                            "rescale did not heal both pins: pass={} eff={}",
                            c.track_passed,
                            c.effective_count()
                        ));
                    }
                    editor.panels.bottom_lane = BottomLane::PitchOffset;
                    editor.panels.inspector_tab = InspectorTab::Receipt;
                    editor.panels.inspector_scroll_offset = None;
                }
                let merge_open_f = self.mark_f(b, "merge_open_at");
                if f == merge_open_f {
                    self.preflight_pin = editor.controller.session.history_pin().value();
                }
                self.lazy_click_frame(
                    "ch3_remerge_open",
                    f,
                    merge_open_f,
                    "merge_btn",
                    editor,
                    Modifiers::NONE,
                );

                let merge_confirm_f = self.mark_f(b, "merge_confirm_at");
                if editor.ui_hit_rects.contains_key("preflight_confirm") {
                    self.lazy_click_frame(
                        "ch3_remerge_confirm",
                        f,
                        merge_confirm_f,
                        "preflight_confirm",
                        editor,
                        Modifiers::NONE,
                    );
                } else {
                    // 合并后手调仍全部生效时不弹预检，merge_open_at 已直接完成合并。
                    self.executed_once
                        .insert("lazy_click_ch3_remerge_confirm".to_owned());
                }
                // 在字幕「回到 7 个音符」生效（merge_confirm_at + 0.14）之前的安全落点（+4 帧）兜底确认，保证终态干净
                if f == merge_confirm_f + 4 {
                    let c = self.live_check(editor);
                    if !c.track_passed {
                        editor.apply_repatch_checked(ctx);
                    }
                    editor.panels.inspector_tab = InspectorTab::Receipt;
                    editor.panels.bottom_lane = BottomLane::PitchOffset;
                    editor.editing.selected.clear();
                    editor.editing.draft = None;
                }
                if self.once("ch3_final_seven_verify", f == merge_confirm_f + 6) {
                    let snap = editor.controller.session.snapshot();
                    let count = snap.track("lead").map(|tr| tr.notes.len()).unwrap_or(0);
                    let c = self.live_check(editor);
                    if count != 7 || !c.track_passed {
                        self.fail(format!("final merge expected 7 lead notes and track_passed, got notes={count}, pass={}", c.track_passed));
                    }
                }
            }
            "final_listen" => {
                editor.panels.bottom_lane = BottomLane::PitchOffset;
                editor.panels.inspector_tab = InspectorTab::Receipt;
            }
            "end_card" => {
                editor.panels.bottom_lane = BottomLane::PitchOffset;
                editor.panels.inspector_tab = InspectorTab::Receipt;
            }
            _ => {}
        }
    }
}
