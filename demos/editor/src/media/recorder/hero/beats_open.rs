use super::*;
use crate::curve;
use crate::roll::pitch_to_y_f;
use eframe::egui::Vec2;
use parhelion_app::PinStatus;

impl HeroDirector {
    pub(super) fn init_beat_open(
        &mut self,
        bid: &str,
        b: &HeroBeat,
        ctx: &egui::Context,
        editor: &mut Editor,
        bus: &mut SequenceAudioBus,
    ) {
        match bid {
            "open_listen" => {
                self.init_scene_view(editor, DemoScene::Studio, ctx);
                editor.select_single("n_yun");
                let pin = editor.controller.session.history_pin();
                let master = self.master_for_pin(editor, bus, pin);
                self.place_slice(
                    bus,
                    &master,
                    &self.timeline.slice_defs.full,
                    self.msec(b, "slice_start"),
                    0.85,
                );
                self.add_sfx(bus, b.t0 + 0.25, UiSfxKind::Tick, 0.18);
            }
            "move_yun" => {
                let down_t = self.msec(b, "drag_start");
                let up_t = self.msec(b, "drag_end");
                let (geom, _, _, _) = self.geom_and_layout(ctx.screen_rect(), editor, b, down_t);
                let Some(r) = self.note_rect_at(editor, ctx.screen_rect(), b, "n_yun", down_t)
                else {
                    self.fail("n_yun missing for drag");
                };
                let c = r.center();
                let end = c + Vec2::new(480.0 * geom.px_per_tick, 0.0);
                self.schedule_drag_note(c, end, down_t, up_t);
                self.add_sfx(bus, down_t, UiSfxKind::Tick, 0.4);
                self.add_sfx(bus, up_t + 0.04, UiSfxKind::Snap, 0.65);
            }
            "lyric_change" => {
                let dbl_t = self.msec(b, "dbl_at");
                let Some(r) = self.note_rect_at(editor, ctx.screen_rect(), b, "n_chuang", dbl_t)
                else {
                    self.fail("n_chuang missing for double click");
                };
                let pos = r.center();
                self.schedule_double_click(pos, dbl_t);
                let fps = self.fps;
                // 全部用秒偏移（与 fps 无关）：双击后 0.72s 起 Backspace×2，再 Text，再 Enter。
                let bs1_f = ((dbl_t + 0.72) * fps).round() as u32;
                let bs2_f = ((dbl_t + 0.90) * fps).round() as u32;
                let text_f = ((dbl_t + 1.08) * fps).round() as u32;
                self.push_key_tap(bs1_f, Key::Backspace, Modifiers::NONE);
                self.push_key_tap(bs2_f, Key::Backspace, Modifiers::NONE);
                self.key_events
                    .entry(text_f)
                    .or_default()
                    .push(egui::Event::Text("长".to_owned()));
                let enter_f = (self.msec(b, "enter_at") * fps).round() as u32;
                self.push_key_tap(enter_f, Key::Enter, Modifiers::NONE);
                self.add_sfx(bus, dbl_t, UiSfxKind::Tick, 0.4);
                self.add_sfx(bus, self.msec(b, "commit_t") + 0.12, UiSfxKind::Warn, 0.45);
            }
            "lyric_heal_ab" => {
                self.add_sfx(bus, self.msec(b, "apply_at") + 0.12, UiSfxKind::Chime, 0.6);
            }
            "preutterance" => {
                editor.panels.bottom_lane = BottomLane::Duration;
                editor.panels.inspector_tab = InspectorTab::Props;
                editor.select_single("n_chuang");
                self.preut_master_before =
                    Some(self.master_for_pin(editor, bus, editor.controller.session.history_pin()));

                let down_t = self.msec(b, "pre_drag_down");
                let up_t = self.msec(b, "pre_drag_up");
                let undo_t = self.msec(b, "undo_at");

                self.add_sfx(bus, down_t + 0.06, UiSfxKind::Tick, 0.35);
                self.add_sfx(bus, up_t + 0.05, UiSfxKind::Snap, 0.55);

                let undo_f = (undo_t * self.fps).round() as u32;
                let cmd = Modifiers {
                    ctrl: true,
                    command: true,
                    ..Default::default()
                };
                self.push_key_tap(undo_f, Key::Z, cmd);
                self.keycap_windows.push(KeycapWindow {
                    start: undo_t - 0.06,
                    end: undo_t + 1.25,
                    label: "Ctrl+Z".to_owned(),
                });
                self.add_sfx(bus, undo_t + 0.02, UiSfxKind::Rewind, 0.5);
            }
            "ch2_split" => {
                self.add_sfx(bus, b.t0 + 0.05, UiSfxKind::Whoosh, 0.55);
                let tool_t = self.msec(b, "split_tool_at");
                let click_t = self.msec(b, "split_click_at");
                let sel_r_t = self.msec(b, "sel_right_at");
                let fps = self.fps;
                // 点击切点 1440 处
                let screen = ctx.screen_rect();
                let (geom, roll_top, row_h, _) = self.geom_and_layout(screen, editor, b, click_t);
                let x = geom.tick_to_x(1440.0);
                let y = pitch_to_y_f(69.0, roll_top, 78.0, row_h);
                self.schedule_click_at(Pos2::new(x, y), click_t, Modifiers::NONE);
                let v_frame = (click_t * fps).round() as u32 + 9;
                self.push_key_tap(v_frame, Key::V, Modifiers::NONE);
                // 选中右半
                let (geom2, roll_top2, row_h2, _) =
                    self.geom_and_layout(screen, editor, b, sel_r_t);
                let rx = geom2.tick_to_x(1560.0);
                let ry = pitch_to_y_f(69.0, roll_top2, 78.0, row_h2);
                self.schedule_click_at(Pos2::new(rx, ry), sel_r_t, Modifiers::NONE);
                let _ = tool_t;
                self.add_sfx(bus, click_t + 0.10, UiSfxKind::Slice, 0.55);
                self.add_sfx(bus, sel_r_t + 0.10, UiSfxKind::Tick, 0.4);
            }
            "draw_bend" => {
                let draw_start = self.msec(b, "draw_start");
                let draw_end = self.msec(b, "draw_end");
                // 弯音曲线 pen 轨迹：沿 demo_right_pitch_points 的 PCHIP 插值采样 24 点。
                let local_pts: Vec<(f64, f32)> = crate::demo_right_pitch_points()
                    .iter()
                    .map(|p| {
                        (
                            p.offset_tick as f64,
                            crate::pitch_support::local_semitone_f32(p),
                        )
                    })
                    .collect();
                let screen = ctx.screen_rect();
                let (geom, roll_top, row_h, _) =
                    self.geom_and_layout(screen, editor, b, draw_start);
                let tp = Self::viewport_at(b, draw_start)
                    .map(|v| v.2)
                    .unwrap_or(editor.top_pitch_f());
                let mut path = Vec::new();
                for k in 0..24 {
                    let off = 24.0 + (188.0 - 24.0) * (k as f64 / 23.0);
                    let st = f64::from(curve::pchip_eval(&local_pts, off));
                    let x = geom.tick_to_x(1440.0 + off);
                    let y = pitch_to_y_f(69.0 + st as f32, roll_top, tp, row_h);
                    path.push(Pos2::new(x, y));
                }
                let tool_t = draw_start - 0.42;
                let _ = tool_t;
                self.schedule_hand_draw(&path, draw_start, draw_end);
                // 画完按 V 切回选择工具（在松手提交之后）
                let v_frame = (draw_end * self.fps).round() as u32 + 6;
                self.push_key_tap(v_frame, Key::V, Modifiers::NONE);
                self.add_sfx(bus, draw_start, UiSfxKind::Tick, 0.35);
                self.add_sfx(bus, draw_end + 0.08, UiSfxKind::Snap, 0.6);
            }
            _ => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn apply_frame_open(
        &mut self,
        bid: &str,
        b: &HeroBeat,
        ctx: &egui::Context,
        editor: &mut Editor,
        bus: &mut SequenceAudioBus,
        f: u32,
        t: f64,
    ) {
        match bid {
            "open_listen" => {
                let hi_t = self.msec(b, "hi_yun");
                if self.once("open_hl_yun", t >= hi_t) {
                    editor.receipt.highlight_note = Some(("n_yun".to_owned(), t));
                }
            }
            "move_yun" => {
                let after_drag_f = self.mark_f(b, "drag_end") + 5;
                if self.once("move_yun_verify_and_schedule", f == after_drag_f) {
                    let snap = editor.controller.session.snapshot();
                    let n = snap
                        .note("lead", "n_yun")
                        .map(|n| (n.start_tick, n.end_tick));
                    if n != Some((3360, 4320)) {
                        self.fail(format!(
                            "drag of n_yun expected (3360,4320), got {n:?} (selected={:?})",
                            editor.editing.selected
                        ));
                    }
                    let pin = editor.controller.session.history_pin();
                    let master = self.master_for_pin(editor, bus, pin);
                    self.place_slice(
                        bus,
                        &master,
                        &self.timeline.slice_defs.moved_bar2,
                        self.msec(b, "aud_start"),
                        0.85,
                    );
                }
            }
            "lyric_change" => {
                let dbl_t_pre = self.msec(b, "dbl_at");
                let bs_check_f = ((dbl_t_pre + 0.64) * self.fps).round() as u32;
                if self.once("lyric_inline_open_check", f == bs_check_f)
                    && editor.editing.inline_lyric.is_none()
                {
                    self.fail(format!("inline lyric editor not open before Backspace at frame {f} (selected={:?})", editor.editing.selected));
                }
                let commit_f = self.mark_f(b, "commit_t");
                if self.once("lyric_change_post_ui", f == commit_f) {
                    let snap = editor.controller.session.snapshot();
                    let lyric = snap
                        .note("lead", "n_chuang")
                        .and_then(|n| n.content.lyric.clone());
                    if lyric.as_deref() != Some("长") {
                        self.fail(format!(
                            "inline lyric commit expected '长', got {lyric:?}, inline={:?}",
                            editor.editing.inline_lyric.is_some()
                        ));
                    }
                    editor.select_single("n_chuang");
                    editor.panels.bottom_lane = BottomLane::Duration;
                    editor.panels.inspector_tab = InspectorTab::Receipt;
                    editor.receipt.conflict_reference = None;
                }
            }
            "lyric_heal_ab" => {
                let apply_f = self.mark_f(b, "apply_at");
                let listen_f = self.mark_f(b, "listen_at");
                self.lazy_click_frame(
                    "lyric_apply",
                    f,
                    apply_f,
                    "receipt_apply",
                    editor,
                    Modifiers::NONE,
                );
                if self.once("lyric_heal_check_applied", f == apply_f + 6) {
                    let c = self.live_check(editor);
                    if !c.track_passed || c.effective_count() != 2 {
                        self.fail(format!(
                            "lyric heal expected 2 effective pins, got pass={} eff={}",
                            c.track_passed,
                            c.effective_count()
                        ));
                    }
                    editor.panels.bottom_lane = BottomLane::PitchOffset;
                }
                if self.once("lyric_heal_place_single_listen", f == listen_f - 12) {
                    let mb =
                        self.master_for_pin(editor, bus, editor.controller.session.history_pin());
                    let bar1_def = self.timeline.slice_defs.bar1.clone();
                    self.place_slice(bus, &mb, &bar1_def, self.msec(b, "listen_at"), 0.85);
                }
            }
            "preutterance" => {
                editor.panels.bottom_lane = BottomLane::Duration;
                let down_f = self.mark_f(b, "pre_drag_down");
                let up_f = self.mark_f(b, "pre_drag_up");
                let undo_f = self.mark_f(b, "undo_at");

                // 真实读取画面上已绘制的前发声左缘句柄矩形中心作为拖拽起点（与用户手点完全一致）。
                // 此时视口早已进入平台期（pre_drag_down - 1.1 起不变），句柄坐标在拖拽期间恒定。
                if !self.executed_once.contains("preut_drag_sched") {
                    let sched_f = down_f.saturating_sub(16);
                    let deadline_f = down_f.saturating_sub(14);
                    if f >= sched_f {
                        if let Some(&hr) = editor.ui_hit_rects.get("pre_handle_n_chuang_0")
                            && let Some((orig_a, fixed_b, min_d, max_d)) = editor
                                .cache
                                .token_timing_map
                                .get("n_chuang")
                                .and_then(|ts| ts.first())
                                .map(|sp| {
                                    (sp.t0_tick, sp.t1_tick, sp.min_dur_tick, sp.max_dur_tick)
                                })
                        {
                            let start_pos = hr.center();
                            let down_t = self.msec(b, "pre_drag_down");
                            let up_t = self.msec(b, "pre_drag_up");
                            let ca = center_area_for(ctx.screen_rect());
                            let (vst, ppb, _tp) =
                                Self::viewport_at(b, down_t).unwrap_or((560.0, 210.0, 78.0));
                            let geom =
                                TimelineGeom::new(ca.left() + KEY_GUTTER, ca.right(), vst, ppb);
                            let orig_d = fixed_b - orig_a;
                            let (lo, hi) =
                                crate::pipeline::token_duration_limits_ticks(min_d, max_d);
                            let mut chosen = None;
                            for dx in [-12.0f32, -16.0, -20.0, -24.0] {
                                let end_pos = Pos2::new(start_pos.x + dx, start_pos.y);
                                let cur_tick = geom.x_to_tick(end_pos.x);
                                let raw_d = fixed_b - cur_tick;
                                let snapped = ((raw_d / 4.0).round() as i64) * 4;
                                let exp_dur = snapped.clamp(lo, hi) as f64;
                                if exp_dur > orig_d + 6.0 && end_pos.x > geom.left + 24.0 {
                                    chosen = Some((end_pos, exp_dur));
                                    break;
                                }
                            }
                            if let Some((end_pos, exp_dur)) = chosen {
                                let target_a = fixed_b - exp_dur;
                                self.schedule_drag_note(start_pos, end_pos, down_t, up_t);
                                // 松手后把光标停到条右缘外侧空白带，避免箭头遮住下方 ch 标签首字母或触发悬停提示。
                                let park =
                                    Pos2::new(geom.tick_to_x(fixed_b) + 38.0, start_pos.y - 3.0);
                                self.schedule_move(up_t + 0.22, park, 0.32);
                                self.preut_check = Some((orig_a, target_a, fixed_b));
                                self.executed_once.insert("preut_drag_sched".to_owned());
                            }
                        }
                        if f >= deadline_f && !self.executed_once.contains("preut_drag_sched") {
                            self.fail(
                                "preutterance: pre_handle_n_chuang_0 rect or stretch plan missing before drag",
                            );
                        }
                    }
                }

                if self.once("preut_check_stretched", f == up_f + 6) {
                    if let (Some((_, target_a, fixed_b)), Some(sp)) = (
                        self.preut_check,
                        editor
                            .cache
                            .token_timing_map
                            .get("n_chuang")
                            .and_then(|ts| ts.first()),
                    ) {
                        if (sp.t0_tick - target_a).abs() > 0.8
                            || (sp.t1_tick - fixed_b).abs() > 1e-3
                        {
                            self.fail(format!(
                                "preutterance stretch mismatch after drag: t0={} t1={} expected t0~{} t1={}",
                                sp.t0_tick, sp.t1_tick, target_a, fixed_b
                            ));
                        }
                    } else {
                        self.fail("preutterance check missing token timings after stretch");
                    }
                }

                if self.once(
                    "preut_schedule_ab_pair",
                    f == self.mark_f(b, "ab_a_start") - 12,
                ) {
                    let ma = match self.preut_master_before.take() {
                        Some(m) => m,
                        None => self.master_for_pin(
                            editor,
                            bus,
                            editor.controller.session.history_pin(),
                        ),
                    };
                    let mb =
                        self.master_for_pin(editor, bus, editor.controller.session.history_pin());
                    let win_def = HeroSliceDef {
                        tick_a: 960,
                        tick_b: 1680,
                        pre: 0.12,
                        post: 0.24,
                    };
                    self.schedule_ab_pair(
                        bus,
                        &ma,
                        &mb,
                        &win_def,
                        self.msec(b, "ab_a_start"),
                        self.msec(b, "ab_b_start"),
                        "A · 原前发声",
                        "B · 拉长前发声",
                        Some((1200.0, "n_chuang")),
                    );
                }

                if self.once("preut_check_restored", f == undo_f + 8) {
                    if let (Some((orig_a, _, fixed_b)), Some(sp)) = (
                        self.preut_check,
                        editor
                            .cache
                            .token_timing_map
                            .get("n_chuang")
                            .and_then(|ts| ts.first()),
                    ) {
                        if (sp.t0_tick - orig_a).abs() > 0.05 || (sp.t1_tick - fixed_b).abs() > 1e-3
                        {
                            self.fail(format!(
                                "preutterance undo did not restore original onset start: t0={} expected {}",
                                sp.t0_tick, orig_a
                            ));
                        }
                    } else {
                        self.fail("preutterance check missing token timings after undo");
                    }
                }
            }
            "ch2_split" => {
                let tool_f = self.mark_f(b, "split_tool_at");
                self.lazy_click_frame(
                    "ch2_split_tool",
                    f,
                    tool_f,
                    "tool_split",
                    editor,
                    Modifiers::NONE,
                );
                let sel_r_f = self.mark_f(b, "sel_right_at");
                if self.once("ch2_split_verify", f == sel_r_f + 6) {
                    let snap = editor.controller.session.snapshot();
                    let ok_l = snap
                        .note("lead", "n_chuang")
                        .is_some_and(|n| n.end_tick == 1440);
                    let ok_r = snap.track("lead").is_some_and(|tr| {
                        tr.notes
                            .iter()
                            .any(|n| n.start_tick == 1440 && n.content.melisma_flag)
                    });
                    if !ok_l || !ok_r {
                        self.fail(format!(
                            "ch2 split failed: ok_l={ok_l}, ok_r={ok_r}, selected={:?}, pending={}",
                            editor.editing.selected,
                            editor.editing.pending_gesture.is_some()
                        ));
                    }
                    editor.panels.inspector_tab = InspectorTab::Props;
                }
            }
            "draw_bend" => {
                let draw_start_f = self.mark_f(b, "draw_start");
                let draw_tool_f = (self.msec(b, "draw_start") - 0.40) * self.fps;
                let draw_tool_down_f = (draw_tool_f.round() as u32).max(1);
                self.lazy_click_frame(
                    "draw_tool_btn",
                    f,
                    draw_tool_down_f,
                    "tool_draw",
                    editor,
                    Modifiers::NONE,
                );
                if self.once("draw_tool_mode_check", f == draw_start_f.saturating_sub(1))
                    && editor.panels.tool != ToolMode::DrawPitch
                {
                    self.fail(format!(
                        "expected DrawPitch tool before hand draw, got {:?}",
                        editor.panels.tool
                    ));
                }
                let draw_end_f = self.mark_f(b, "draw_end");
                if self.once("draw_stroke_commit_check", f == draw_end_f + 4) {
                    let c0 = self.live_check(editor);
                    let has_pitch_pin = c0.pins.iter().any(|p| {
                        p.channel == parhelion::pin_lifecycle::pin_channel::PITCH_OFFSET
                            && p.status == PinStatus::Effective
                    });
                    if !has_pitch_pin {
                        self.fail(format!("hand-draw stroke did not commit an effective pitch pin (pins={}, note_drag={}, curve_stroke={})", c0.pins.len(), editor.drags.note_drag.is_some(), editor.drags.curve_stroke.is_some()));
                    }
                }

                let dur_pin_f = self.mark_f(b, "dur_pin_at");
                if f == dur_pin_f {
                    let snap = editor.controller.session.snapshot();
                    let right_id = snap
                        .track("lead")
                        .and_then(|tr| {
                            tr.notes
                                .iter()
                                .find(|n| n.start_tick == 1440)
                                .map(|n| n.id.clone())
                        })
                        .unwrap_or_default();
                    if right_id.is_empty() {
                        self.fail("draw_bend: right half note not found");
                    }
                    let res = editor.controller.session.upsert_pin(
                        editor.displayed_pin,
                        "lead",
                        &right_id,
                        parhelion_app::PinDraft::Duration {
                            index: 0,
                            duration_tick: 96,
                        },
                        &editor.pin_host(),
                    );
                    editor.report_edit(res, "已挂上右半韵母时长 96 tick（约 107 ms）", ctx);
                    editor.displayed_pin = editor.controller.session.history_pin();
                    editor.select_single(&right_id);
                    editor.panels.bottom_lane = BottomLane::Duration;
                    editor.panels.inspector_tab = InspectorTab::Props;
                    self.add_sfx(bus, t + 0.02, UiSfxKind::Snap, 0.5);
                }
                if self.once("draw_bend_verify", f == dur_pin_f + 4) {
                    let c = self.live_check(editor);
                    if !c.track_passed
                        || c.effective_count() != 2
                        || c.lowered_pitch_offsets.is_empty()
                    {
                        self.fail(format!(
                            "draw_bend expected 2 effective pins incl hand-drawn pitch curve, got pass={} eff={} pitch_pins={} pins={}",
                            c.track_passed, c.effective_count(), c.lowered_pitch_offsets.len(), c.pins.len()
                        ));
                    }
                }

                let listen_f = self.mark_f(b, "listen_at");
                if self.once("draw_bend_listen_right_pins", f == listen_f - 12) {
                    let pin = editor.controller.session.history_pin();
                    let master = self.master_for_pin(editor, bus, pin);
                    let right_def = HeroSliceDef {
                        tick_a: 1200,
                        tick_b: 1760,
                        pre: 0.12,
                        post: 0.22,
                    };
                    self.place_slice(bus, &master, &right_def, self.msec(b, "listen_at"), 0.85);
                }
            }
            _ => {}
        }
    }
}
