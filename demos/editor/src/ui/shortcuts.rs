//! 桌面端全局快捷键映射（egui 输入层）。

use crate::app::command::EditorCommand;
use crate::*;

impl Editor {
    pub(crate) fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if self.editing.track_dialog.is_some() {
            return;
        }
        if self.files.file_modal.is_some() {
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                self.files.file_modal = None;
                self.files.midi_preview = None;
            }
            return;
        }
        if ctx.wants_keyboard_input()
            || self.editing.inline_lyric.is_some()
            || self.editing.ime_composing
        {
            return;
        }
        let cmd = ctx.input(|i| i.modifiers.command);
        let shift = ctx.input(|i| i.modifiers.shift);
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Z)) {
            self.dispatch(if shift {
                EditorCommand::Redo
            } else {
                EditorCommand::Undo
            });
            return;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Y)) {
            self.dispatch(EditorCommand::Redo);
            return;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::S)) {
            self.dispatch(EditorCommand::SaveProjectNow);
            return;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Space)) {
            self.dispatch(EditorCommand::TogglePlayback);
            return;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            if self.preview_node.is_some() {
                self.preview_node = None;
            } else if self.editing.pending_gesture.is_some() {
                self.dispatch(EditorCommand::CancelPendingGesture);
            } else {
                self.panels.tool = ToolMode::Select;
            }
            return;
        }
        if cmd {
            if !shift && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::A)) {
                self.dispatch(EditorCommand::SelectAllOnTrack);
            }
            return;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::V)) {
            self.panels.tool = ToolMode::Select;
        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::B)) {
            self.panels.tool = ToolMode::DrawPitch;
            if self.panels.bottom_lane == BottomLane::Hidden {
                self.panels.bottom_lane = BottomLane::PitchOffset;
            }
        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::S)) {
            self.panels.tool = ToolMode::Split;
        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::M)) {
            self.dispatch(EditorCommand::MergeSelectionOrNext);
        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Delete))
            || ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Backspace))
        {
            self.dispatch(EditorCommand::DeleteSelected);
        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft)) {
            self.dispatch(EditorCommand::NudgeSelected {
                dtick: -(self.view.snap as i64),
                dpitch: 0,
            });
        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight)) {
            self.dispatch(EditorCommand::NudgeSelected {
                dtick: self.view.snap as i64,
                dpitch: 0,
            });
        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)) {
            self.dispatch(EditorCommand::NudgeSelected {
                dtick: 0,
                dpitch: 1,
            });
        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)) {
            self.dispatch(EditorCommand::NudgeSelected {
                dtick: 0,
                dpitch: -1,
            });
        }
    }
}
