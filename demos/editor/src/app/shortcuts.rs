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
            if shift {
                self.redo(ctx);
            } else {
                self.undo(ctx);
            }
            return;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Y)) {
            self.redo(ctx);
            return;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::S)) {
            self.save_project_now(ctx);
            return;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Space)) {
            self.toggle_playback(ctx);
            return;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            if self.preview_node.is_some() {
                self.preview_node = None;
            } else if self.editing.pending_gesture.is_some() {
                self.editing.pending_gesture = None;
            } else {
                self.panels.tool = ToolMode::Select;
            }
            return;
        }
        if cmd {
            if !shift && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::A)) {
                self.select_all_on_track();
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
            self.merge_selection_or_next(ctx);
        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Delete))
            || ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Backspace))
        {
            self.delete_selected(ctx);
        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft)) {
            self.nudge_selected(-(self.view.snap as i64), 0, ctx);
        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight)) {
            self.nudge_selected(self.view.snap as i64, 0, ctx);
        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)) {
            self.nudge_selected(0, 1, ctx);
        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)) {
            self.nudge_selected(0, -1, ctx);
        }
    }
}
