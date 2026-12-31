use super::*;
use crate::{BottomLane, ExplainAnim};
use eframe::egui::Pos2;

pub(super) const MOTION_DURATION_SEC: f64 = 12.8;

impl CaptureRunner {
    pub(super) fn apply_motion_cut(
        &mut self,
        frame: u32,
        f: impl Fn(f64) -> u32,
        t: f64,
        ctx: &egui::Context,
        editor: &mut Editor,
    ) {
        if frame == 0 {
            editor.load_scene(DemoScene::Studio, ctx);
            editor.panels.bottom_lane = BottomLane::PitchOffset;
            editor.select_single("n_yun");
        }
        editor.guide.virtual_cursor = None;
        editor.guide.capture_caption = None;

        if frame == f(0.6) {
            self.schedule_audio("motion_A", editor, 0.6, 0, 3.0);
        }
        if frame == f(4.0) {
            // 故意做一次有结果的拆合冲突落位，随后静止 1.8s 测闪烁。
            self.setup_merged_conflict(ctx, editor);
            editor.panels.bottom_lane = BottomLane::PitchOffset;
        }
        if frame == f(6.0) {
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
                started_at: t,
            });
            if let Some(item) = editor
                .cache
                .receipt_plan
                .as_ref()
                .and_then(|p| p.items.get(redirect_idx))
            {
                editor.receipt.highlight_note = Some((item.note_id.clone(), t));
            }
        }
        if frame == f(7.4) {
            editor.receipt.receipt_unchecked.clear();
            editor.apply_repatch_checked(ctx);
            editor.feedback.toast = None;
        }
        if frame == f(9.0) {
            self.schedule_audio("motion_B", editor, 9.0, 0, 3.2);
            editor.panels.inspector_tab = InspectorTab::Props;
            editor.select_single("n_yun");
        }

        editor.guide.capture_caption = Some(
            match t {
                0.0..0.6 => "连续帧检查 A1：光标在卷帘平滑移动，其余画面静止",
                0.6..4.0 => "连续帧检查 A2：离线 PCM 时钟推进，播放头匀速扫过乐谱",
                4.0..6.0 => "连续帧检查 B：合并冲突落位后完全静止（逐帧差 = 0）",
                6.0..6.55 => "连续帧检查 C：仅解释动画局部移动（卷帘轨迹 + 卡片槽位）",
                6.55..7.4 => "连续帧检查 C2：动画结束后完全静止（无残留重绘）",
                7.4..9.0 => "连续帧检查 D：重适配落位 1 条历史边后再次完全静止",
                _ => "连续帧检查 E：重适配后试听，播放头按 PCM 时钟推进",
            }
            .to_owned(),
        );

        // 光标在卷帘内部平滑走，静止段完全不动
        let cursor = if t < 0.08 {
            Some((Pos2::new(740.0, 430.0), false))
        } else if t < 0.5 {
            let x = cubic_ease(((t - 0.08) / 0.42) as f32);
            Some((Pos2::new(740.0 - 140.0 * x, 430.0 - 50.0 * x), false))
        } else if t < 1.2 {
            Some((Pos2::new(600.0, 380.0), false))
        } else {
            None
        };
        editor.guide.virtual_cursor = cursor;
        editor.feedback.toast = None;
    }
}

fn cubic_ease(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}
