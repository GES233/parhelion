use super::*;
use crate::{BottomLane, ExplainAnim, ToolMode};

pub(super) const GALLERY_NAMES: [&str; 16] = [
    "01_studio_main_pitch",
    "02_studio_phoneme_duration_lane",
    "03_draw_pitch_tool_active",
    "04_stale_draft_input_preserved",
    "05_split_preflight_banner",
    "06_split_right_half_melisma",
    "07_merged_conflict_receipt_hero",
    "08_redirect_explain_animation_mid",
    "09_after_repatch_healed_receipt",
    "10_undo_repatch_restores_conflict",
    "11_out_of_range_degrade_ghost",
    "12_all_degraded_zero_edge_verified",
    "13_explicit_rescale_recovers_curve",
    "14_follow_partial_per_pin_effective",
    "15_time_machine_readonly_preview",
    "16_presets_pin_cards_developer_diag",
];

impl CaptureRunner {
    pub(super) fn apply_gallery_shot(
        &mut self,
        idx: usize,
        ctx: &egui::Context,
        editor: &mut Editor,
    ) {
        self.clean_overlay(editor);
        editor.panels.history_open = false;
        editor.panels.developer_mode = false;
        editor.panels.tool = ToolMode::Select;
        editor.view.view_start_tick = 0.0;
        editor.view.px_per_beat = 108.0;
        editor.view.top_pitch = 77;
        editor.view.top_pitch_frac = 0.0;

        match idx {
            0 => {
                editor.load_scene(DemoScene::Studio, ctx);
                editor.panels.bottom_lane = BottomLane::PitchOffset;
                editor.select_single("n_yun");
                editor.panels.inspector_tab = InspectorTab::Props;
            }
            1 => {
                editor.load_scene(DemoScene::Studio, ctx);
                editor.panels.bottom_lane = BottomLane::Duration;
                editor.select_single("n_chuang");
                editor.panels.inspector_tab = InspectorTab::Props;
            }
            2 => {
                editor.load_scene(DemoScene::Studio, ctx);
                editor.panels.tool = ToolMode::DrawPitch;
                editor.panels.bottom_lane = BottomLane::PitchOffset;
                editor.select_single("n_bian");
                editor.apply_pitch_preset("lift", ctx);
                editor.feedback.toast = None;
            }
            3 => {
                editor.load_scene(DemoScene::Studio, ctx);
                editor.panels.bottom_lane = BottomLane::PitchOffset;
                editor.select_single("n_yun");
                if let Some(d) = editor.editing.draft.as_mut() {
                    d.lyric = "月".to_owned();
                }
                // 期间另一处乐谱发生真实修改，游标推进，面板草稿保留。
                let mut other = editor
                    .controller
                    .session
                    .snapshot()
                    .note("lead", "n_de")
                    .unwrap()
                    .content();
                other.lyric = Some("地".to_owned());
                editor
                    .controller
                    .session
                    .update_note(editor.displayed_pin, "lead", "n_de", other)
                    .unwrap();
                editor.displayed_pin = editor.controller.session.history_pin();
                editor.refresh_caches();
            }
            4 => {
                editor.load_scene(DemoScene::OutOfRange, ctx);
                editor.panels.bottom_lane = BottomLane::PitchOffset;
                editor.select_single("n_chuang");
                editor.out_of_range_split(ctx);
            }
            5 => {
                editor.load_scene(DemoScene::SplitMerge, ctx);
                editor.split_merge_scene_action(1, ctx);
                let snap = editor.controller.session.snapshot();
                if let Some(rn) = snap
                    .track("lead")
                    .and_then(|t| t.notes.iter().find(|n| n.start_tick == 1440))
                {
                    editor.select_single(&rn.id.clone());
                }
                editor.panels.bottom_lane = BottomLane::Duration;
                editor.panels.inspector_tab = InspectorTab::Props;
            }
            6 => {
                self.setup_merged_conflict(ctx, editor);
                editor.panels.bottom_lane = BottomLane::PitchOffset;
            }
            7 => {
                self.setup_merged_conflict(ctx, editor);
                editor.panels.bottom_lane = BottomLane::Duration;
                editor.guide.sim_time_override = Some(20.0);
                let redirect_idx = editor
                    .cache
                    .receipt_plan
                    .as_ref()
                    .and_then(|p| {
                        p.items
                            .iter()
                            .position(|i| i.action == parhelion_app::RepatchAction::Redirect)
                    })
                    .unwrap_or(0);
                editor.receipt.explain_anim = Some(ExplainAnim {
                    item_index: redirect_idx,
                    started_at: 20.0 - 0.32,
                });
                if let Some(item) = editor
                    .cache
                    .receipt_plan
                    .as_ref()
                    .and_then(|p| p.items.get(redirect_idx))
                {
                    editor.receipt.highlight_note = Some((item.note_id.clone(), 20.0 - 0.32));
                }
            }
            8 => {
                self.setup_merged_conflict(ctx, editor);
                editor.panels.bottom_lane = BottomLane::PitchOffset;
                // 模拟用户在对账单上勾选 Redirect（Keep 默认已勾）：不硬清整个集合，保留真实默认状态来源。
                Self::check_all_redirect_items(editor);
                editor.apply_repatch_checked(ctx);
            }
            9 => {
                self.setup_merged_conflict(ctx, editor);
                editor.panels.bottom_lane = BottomLane::PitchOffset;
                Self::check_all_redirect_items(editor);
                editor.apply_repatch_checked(ctx);
                editor.undo(ctx);
                editor.refresh_caches();
            }
            10 => {
                editor.load_scene(DemoScene::OutOfRange, ctx);
                editor.panels.bottom_lane = BottomLane::PitchOffset;
                editor.out_of_range_split(ctx);
                editor.confirm_pending_gesture(ctx);
                editor.panels.inspector_tab = InspectorTab::Receipt;
            }
            11 => {
                editor.load_scene(DemoScene::OutOfRange, ctx);
                editor.panels.bottom_lane = BottomLane::PitchOffset;
                editor.out_of_range_split(ctx);
                editor.confirm_pending_gesture(ctx);
                editor.run_all_degraded_to_prove_zero_edge(ctx);
                editor.panels.inspector_tab = InspectorTab::Receipt;
            }
            12 => {
                editor.load_scene(DemoScene::OutOfRange, ctx);
                editor.panels.bottom_lane = BottomLane::PitchOffset;
                editor.out_of_range_split(ctx);
                editor.confirm_pending_gesture(ctx);
                editor.rescale_all_degraded(ctx);
                editor.panels.inspector_tab = InspectorTab::Receipt;
            }
            13 => {
                editor.load_scene(DemoScene::Follow, ctx);
                // 固定缩放，保证观众看到「云」真的向右移动了一拍，而不是被自动缩放宽相抵消。
                editor.view.auto_fit_view = false;
                editor.view.px_per_beat = 96.0;
                editor.panels.bottom_lane = BottomLane::PitchOffset;
                editor.follow_slice_move(ctx);
                editor.follow_slice_change_lyric(ctx);
                editor.panels.inspector_tab = InspectorTab::Receipt;
            }
            14 => {
                self.setup_merged_conflict(ctx, editor);
                editor.panels.history_open = true;
                editor.panels.bottom_lane = BottomLane::PitchOffset;
                editor.panels.inspector_tab = InspectorTab::Receipt;
                let target_node = editor
                    .controller
                    .session
                    .history_nodes()
                    .into_iter()
                    .find(|n| n.label.as_deref() == Some("upsert_pins"));
                if let Some(node) = target_node
                    && let Ok(snap) = editor.controller.session.snapshot_at(node.pin)
                {
                    editor.preview_node = Some((node.pin, snap));
                }
            }
            _ => {
                editor.load_scene(DemoScene::Studio, ctx);
                editor.panels.bottom_lane = BottomLane::PitchOffset;
                editor.select_single("n_yun");
                editor.panels.inspector_tab = InspectorTab::Props;
                editor.panels.developer_mode = true;
                editor.panels.inspector_scroll_offset = Some(10_000.0);
            }
        }
        if idx != 7 {
            editor.feedback.toast = None;
            editor.receipt.explain_anim = None;
        }
    }

    fn check_all_redirect_items(editor: &mut Editor) {
        if let Some(plan) = editor.cache.receipt_plan.clone() {
            for it in plan
                .items
                .iter()
                .filter(|it| it.action == parhelion_app::RepatchAction::Redirect)
            {
                editor.receipt.receipt_unchecked.remove(&it.old_patch_id);
            }
        }
    }

    pub(super) fn assert_gallery_invariants(&self, idx: usize, editor: &Editor) {
        let check = editor.cache.check_cache.clone().unwrap_or_default();
        let fail = |msg: &str| -> ! {
            eprintln!(
                "Gallery invariant FAILED at shot {idx} ({}): {msg} | pin={} pass={} eff={}/{} issues={} | status={} | draft_error={:?}",
                GALLERY_NAMES.get(idx).copied().unwrap_or("?"),
                editor.controller.session.history_pin().value(),
                check.track_passed,
                check.effective_count(),
                check.pins.len(),
                check.kernel_probe_issues,
                editor.feedback.status,
                editor.editing.draft_error
            );
            std::process::exit(8);
        };

        match idx {
            0 => {
                if !check.track_passed || check.effective_count() != 2 {
                    fail("studio must start with 2 effective pins");
                }
            }
            3 => {
                let Some(d) = &editor.editing.draft else {
                    fail("stale draft must exist");
                };
                if d.lyric != "月" || d.opened_pin == editor.displayed_pin {
                    fail("stale draft must preserve user text and hold old opened pin");
                }
            }
            4 => {
                if editor.editing.pending_gesture.is_none() {
                    fail("split with pin impact must show preflight banner before commit");
                }
            }
            5 => {
                let snap = editor.controller.session.snapshot();
                let left_ok = snap
                    .note("lead", "n_chuang")
                    .is_some_and(|n| n.end_tick == 1440);
                let right_melisma = snap
                    .track("lead")
                    .and_then(|t| t.notes.iter().find(|n| n.start_tick == 1440))
                    .is_some_and(|n| n.end_tick == 1680 && n.content.melisma_flag);
                if !left_ok || !right_melisma {
                    fail(
                        "split must shorten n_chuang to 1440 and leave a 1440..1680 melisma continuation",
                    );
                }
            }
            6 => {
                let plan = editor.cache.receipt_plan.as_ref();
                let two_kinds = plan.is_some_and(|p| {
                    p.items.len() == 2
                        && p.items
                            .iter()
                            .any(|i| i.action == parhelion_app::RepatchAction::Keep)
                        && p.items
                            .iter()
                            .any(|i| i.action == parhelion_app::RepatchAction::Redirect)
                });
                let two_review = check
                    .pins
                    .iter()
                    .filter(|p| p.status == parhelion_app::PinStatus::NeedsReview)
                    .count()
                    == 2;
                if check.track_passed || !two_review || !two_kinds || check.issues.is_empty() {
                    fail(
                        "merge conflict must yield 2 NeedsReview pins with 1 Keep + 1 Redirect and issue details",
                    );
                }
            }
            7 => {
                if editor.receipt.explain_anim.is_none() {
                    fail("redirect explain animation must be active");
                }
            }
            8 => {
                if !check.track_passed
                    || check.effective_count() != 2
                    || editor.receipt.last_repatch_done.is_none()
                {
                    fail("after repatch both pins must be effective and healed");
                }
            }
            9 => {
                if check.track_passed || editor.controller.session.history_pin().value() != 3 {
                    fail("one undo after repatch must return to merge conflict cursor 3");
                }
            }
            10 => {
                if check.track_passed
                    || check
                        .pins
                        .iter()
                        .filter(|p| p.status == parhelion_app::PinStatus::Inapplicable)
                        .count()
                        != 1
                    || !editor
                        .cache
                        .receipt_plan
                        .as_ref()
                        .is_some_and(|p| p.applicable_count == 0 && p.degraded_count == 1)
                {
                    fail("out-of-range pin must be Inapplicable and all-degraded plan");
                }
            }
            11 => {
                let ok = editor.receipt.last_degraded_run.as_ref().is_some_and(|r| {
                    r.history_pin_before == r.history_pin_after
                        && r.node_count_before == r.node_count_after
                });
                if !ok || check.track_passed {
                    fail("all-degraded run must prove zero cursor and zero node changes");
                }
            }
            12 => {
                if !check.track_passed || check.effective_count() != 2 {
                    fail(
                        "explicit rescale must recover effective pitch curve while yun bend stays effective",
                    );
                }
            }
            13 => {
                let yun_pitch_effective = check
                    .lowered_pitch_offsets
                    .iter()
                    .any(|(id, _)| id == "n_yun");
                let moved_yun = editor
                    .controller
                    .session
                    .snapshot()
                    .note("lead", "n_yun")
                    .is_some_and(|n| n.start_tick == 3360 && n.end_tick == 4320);
                if editor.controller.session.history_pin().value() != 2
                    || check.track_passed
                    || check.effective_count() != 1
                    || !yun_pitch_effective
                    || !moved_yun
                {
                    fail(
                        "Follow slice must commit move(pin 1) + lyric(pin 2), moving yun to 3360..4320 with pitch pin still effective while duration conflicts",
                    );
                }
            }
            14 => {
                if editor.preview_node.is_none() {
                    fail("time machine preview must be active");
                }
            }
            _ => {}
        }
    }
}
