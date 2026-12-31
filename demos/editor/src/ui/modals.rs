use crate::*;

impl Editor {
    pub(crate) fn draw_modals(&mut self, ctx: &egui::Context) {
        if self.files.midi_preview.is_some() {
            self.draw_midi_preview(ctx);
            return;
        }
        if let Some(mode) = self.files.file_modal {
            let mut open = true;
            egui::Window::new(match mode {
                FileModalMode::Open => "打开工程 JSON / 导入 MIDI",
                FileModalMode::SaveAs => "另存工程 JSON / 导出 MIDI",
            })
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .frame(
                egui::Frame::new()
                    .fill(PANEL_BG)
                    .stroke(Stroke::new(1.0, ELEVATED_BORDER))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::symmetric(16, 14)),
            )
            .show(ctx, |ui| {
                ui.set_width(420.0);
                ui.label(rich("文件路径（相对路径相对于程序工作目录）", 12.0, TEXT_SECONDARY));
                ui.add_space(6.0);
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.files.file_path_input)
                        .font(sans_font(13.0))
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(6.0);
                ui.label(rich(
                    "支持 .json 工程（保留历史分支、手调与生成归档）及标准 .mid MIDI 导入导出；导入 MIDI 会新建工程历史。",
                    11.0,
                    TEXT_MUTED,
                ));
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let label = match mode {
                            FileModalMode::Open => "打开",
                            FileModalMode::SaveAs => "保存",
                        };
                        if button_styled(ui, label, true, true, true).clicked()
                            || (resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                        {
                            match mode {
                                FileModalMode::Open => self.load_project_now(),
                                FileModalMode::SaveAs => {
                                    self.save_to(self.files.file_path_input.clone());
                                }
                            }
                        }
                        if small_button(ui, "取消", true).clicked() {
                            self.files.file_modal = None;
                        }
                        if mode == FileModalMode::SaveAs
                            && let Ok(dir) = std::env::current_dir()
                            && let Some(name) = std::path::Path::new(self.files.file_path_input.trim()).file_name()
                        {
                            let destination = dir.join(name);
                            if small_button(ui, "改存到工作目录", true)
                                .on_hover_text(destination.display().to_string())
                                .clicked()
                            {
                                self.files.file_path_input = destination.display().to_string();
                            }
                        }
                    });
                });
            });
            if !open {
                self.files.file_modal = None;
            }
        }
    }
}
