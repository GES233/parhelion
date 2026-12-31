use crate::*;

impl EditorApp {
    pub fn report_edit(
        &mut self,
        result: Result<EditOutcome, AppError>,
        ok_msg: impl Into<String>,
    ) {
        match result {
            Ok(outcome) if outcome.changed => {
                self.sync_after_history_change();
                self.flash(ok_msg, StatusKind::Good);
            }
            Ok(_) => {
                self.flash("内容未变化 · 没有新增历史记录", StatusKind::Info);
            }
            Err(error) => {
                let msg = app_error_zh(&error);
                self.editing.draft_error = Some(msg.clone());
                self.flash(msg, StatusKind::Error);
            }
        }
    }

    pub fn undo(&mut self) {
        if self.preview_node.is_some() {
            self.preview_node = None;
            return;
        }
        let expected = self.displayed_pin;
        let result = self.controller.session.undo(expected);
        match result {
            Ok(outcome) => {
                let label = self
                    .controller
                    .session
                    .history_nodes()
                    .into_iter()
                    .find(|n| n.pin == outcome.history_pin)
                    .map(|n| history_label_zh(n.label.as_deref()));
                self.sync_after_history_change();
                self.receipt.last_repatch_done = None;
                self.receipt.last_degraded_run = None;
                self.flash(
                    format!("已撤销 · 回到「{}」", label.unwrap_or("较早状态")),
                    StatusKind::Info,
                );
            }
            Err(error) => self.flash(app_error_zh(&error), StatusKind::Warn),
        }
    }

    pub fn redo(&mut self) {
        if self.preview_node.is_some() {
            self.preview_node = None;
            return;
        }
        let expected = self.displayed_pin;
        match self.controller.session.redo(expected) {
            Ok(_) => {
                self.sync_after_history_change();
                self.flash("已重做", StatusKind::Info);
            }
            Err(error) => self.flash(app_error_zh(&error), StatusKind::Warn),
        }
    }
}
