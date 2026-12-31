//! 编辑器核心业务命令（Command）与统一分发入口。
//!
//! 约定：
//! - 凡是修改工程/会话/历史/播放/持久化状态的动作，收口为 [`EditorCommand`]，
//!   由 [`Editor::dispatch`] 统一执行，供 UI 按钮、快捷键与自动化脚本复用；
//! - 纯视图瞬态（缩放、滚动、面板展开、工具模式切换等）留在 UI 层就地处理。

use crate::*;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EditorCommand {
    // 历史
    Undo,
    Redo,
    // 音符与选区
    SelectAllOnTrack,
    ApplyNoteDraft {
        use_latest_pin: bool,
    },
    ApplyDurationDraft,
    SplitSelectedMidpoint,
    MergeSelectionOrNext,
    DeleteSelected,
    NudgeSelected {
        dtick: i64,
        dpitch: i64,
    },
    ConfirmPendingGesture,
    CancelPendingGesture,
    // 手调与对账
    ApplyPitchPreset(String),
    ClearNotePins(String),
    ApplyPronunciation(String),
    ApplyRepatchChecked,
    RescaleAllDegraded,
    DiscardChannelPin {
        track_id: String,
        note_id: String,
        channel: String,
    },
    // 播放与导出
    TogglePlayback,
    AuditionModeAt {
        mode: AuditionMode,
        start_tick: u64,
    },
    ExportWavNow,
    // 文件与示例场景
    SaveProjectNow,
    LoadProjectNow,
    LoadScene(DemoScene),
}

impl EditorApp {
    pub fn dispatch(&mut self, command: EditorCommand) {
        match command {
            EditorCommand::Undo => self.undo(),
            EditorCommand::Redo => self.redo(),
            EditorCommand::SelectAllOnTrack => self.select_all_on_track(),
            EditorCommand::ApplyNoteDraft { use_latest_pin } => {
                self.apply_note_draft(use_latest_pin);
            }
            EditorCommand::ApplyDurationDraft => self.apply_duration_draft(),
            EditorCommand::SplitSelectedMidpoint => self.split_selected_midpoint(),
            EditorCommand::MergeSelectionOrNext => self.merge_selection_or_next(),
            EditorCommand::DeleteSelected => self.delete_selected(),
            EditorCommand::NudgeSelected { dtick, dpitch } => self.nudge_selected(dtick, dpitch),
            EditorCommand::ConfirmPendingGesture => self.confirm_pending_gesture(),
            EditorCommand::CancelPendingGesture => {
                self.editing.pending_gesture = None;
            }
            EditorCommand::ApplyPitchPreset(kind) => self.apply_pitch_preset(&kind),
            EditorCommand::ClearNotePins(note_id) => self.clear_note_pins(&note_id),
            EditorCommand::ApplyPronunciation(pinyin) => self.apply_pronunciation(&pinyin),
            EditorCommand::ApplyRepatchChecked => self.apply_repatch_checked(),
            EditorCommand::RescaleAllDegraded => self.rescale_all_degraded(),
            EditorCommand::DiscardChannelPin {
                track_id,
                note_id,
                channel,
            } => self.discard_channel_pin(&track_id, &note_id, &channel),
            EditorCommand::TogglePlayback => self.toggle_playback(),
            EditorCommand::AuditionModeAt { mode, start_tick } => {
                self.audition_mode_at(mode, start_tick);
            }
            EditorCommand::ExportWavNow => self.export_wav_now(),
            EditorCommand::SaveProjectNow => self.save_project_now(),
            EditorCommand::LoadProjectNow => self.load_project_now(),
            EditorCommand::LoadScene(scene) => self.load_scene(scene),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dispatch_drives_scene_nudge_undo_redo_and_delete_headlessly() {
        let mut editor = Editor::with_audio_mode(true);
        editor.dispatch(EditorCommand::LoadScene(DemoScene::Studio));
        let initial_pin = editor.displayed_pin;
        let selected_id = editor.editing.selected[0].clone();
        let before_start = editor
            .controller
            .session
            .snapshot()
            .note("lead", &selected_id)
            .unwrap()
            .start_tick;

        editor.dispatch(EditorCommand::NudgeSelected {
            dtick: 120,
            dpitch: 0,
        });
        let after_nudge = editor
            .controller
            .session
            .snapshot()
            .note("lead", &selected_id)
            .unwrap()
            .start_tick;
        assert_eq!(after_nudge, before_start + 120);
        assert_ne!(editor.displayed_pin, initial_pin);

        editor.dispatch(EditorCommand::Undo);
        assert_eq!(editor.displayed_pin, initial_pin);
        assert_eq!(
            editor
                .controller
                .session
                .snapshot()
                .note("lead", &selected_id)
                .unwrap()
                .start_tick,
            before_start
        );

        editor.dispatch(EditorCommand::Redo);
        assert_eq!(
            editor
                .controller
                .session
                .snapshot()
                .note("lead", &selected_id)
                .unwrap()
                .start_tick,
            before_start + 120
        );

        editor.dispatch(EditorCommand::SelectAllOnTrack);
        let total_notes = editor
            .controller
            .session
            .snapshot()
            .track("lead")
            .unwrap()
            .notes
            .len();
        assert_eq!(editor.editing.selected.len(), total_notes);

        editor.dispatch(EditorCommand::DeleteSelected);
        assert!(
            editor
                .controller
                .session
                .snapshot()
                .track("lead")
                .unwrap()
                .notes
                .is_empty()
        );
        editor.dispatch(EditorCommand::Undo);
        assert_eq!(
            editor
                .controller
                .session
                .snapshot()
                .track("lead")
                .unwrap()
                .notes
                .len(),
            total_notes
        );
    }
}
