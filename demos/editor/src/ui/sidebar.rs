use crate::note_strip::{NoteStrip, StripNote, TickSpan};
use crate::*;

pub(crate) struct TrackDialog {
    pin: HistoryPin,
    id: String,
    original: String,
    name: String,
    note_count: usize,
    can_delete: bool,
    deleting: bool,
    focus: bool,
}

impl Editor {
    pub(crate) fn draw_track_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.editing.track_dialog.take() else {
            return;
        };
        if self.preview_node.is_some() || dialog.pin != self.displayed_pin {
            return;
        }
        let mut cancel = false;
        let mut confirm = false;
        let modal = egui::Modal::new(egui::Id::new("track_dialog")).show(ctx, |ui| {
            ui.set_width(320.0);
            if dialog.deleting {
                ui.label(rich_semi("删除声乐轨？", 16.0, TEXT_PRIMARY));
                ui.add_space(8.0);
                ui.label(format!(
                    "「{}」的 {} 个音符和本轨手调将一并删除。可撤销此操作。",
                    dialog.original, dialog.note_count
                ));
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if small_button(ui, "返回", true).clicked() {
                        dialog.deleting = false;
                    }
                    let delete = ui.button(rich_semi("确认删除", 13.0, CORAL));
                    self.ui_hit_rects
                        .insert("track_confirm_delete".into(), delete.rect);
                    confirm = delete.clicked();
                });
            } else {
                ui.label(rich_semi("编辑声乐轨", 16.0, TEXT_PRIMARY));
                ui.add_space(8.0);
                ui.label("轨道名称");
                let input = ui
                    .add(egui::TextEdit::singleline(&mut dialog.name).desired_width(f32::INFINITY));
                if dialog.focus {
                    input.request_focus();
                    dialog.focus = false;
                }
                let name = dialog.name.trim();
                let changed = !name.is_empty() && name != dialog.original;
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    let delete = ui
                        .add_enabled(
                            dialog.can_delete,
                            egui::Button::new(rich("删除轨道…", 12.0, CORAL)),
                        )
                        .on_disabled_hover_text("至少保留一条声乐轨");
                    self.ui_hit_rects.insert("track_delete".into(), delete.rect);
                    if delete.clicked() {
                        dialog.deleting = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let apply = button_styled(ui, "应用", false, changed, true);
                        self.ui_hit_rects.insert("track_apply".into(), apply.rect);
                        confirm = apply.clicked()
                            || (changed
                                && input.lost_focus()
                                && ui.input(|input| input.key_pressed(egui::Key::Enter)));
                        cancel = small_button(ui, "取消", true).clicked();
                    });
                });
            }
        });
        if cancel || modal.should_close() {
            return;
        }
        if !confirm {
            self.editing.track_dialog = Some(dialog);
        } else if dialog.deleting {
            let result = self
                .controller
                .session
                .remove_vocal_track(dialog.pin, &dialog.id);
            self.report_edit(result, "已删除声乐轨 · 可撤销", ctx);
        } else {
            let result = self.controller.session.rename_vocal_track(
                dialog.pin,
                &dialog.id,
                Some(dialog.name.trim().to_owned()),
            );
            self.report_edit(result, "已重命名声乐轨", ctx);
        }
    }

    pub(crate) fn draw_left_panel(
        &mut self,
        parent: &mut egui::Ui,
        rect: Rect,
        ctx: &egui::Context,
        _snapshot: &SessionSnapshot,
    ) {
        parent.painter().rect_filled(rect, 0.0, PANEL_BG);
        let mut ui = parent.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        ui.set_clip_rect(rect);
        let ui = &mut ui;
        {
            ui.painter().line_segment(
                [
                    Pos2::new(ui.max_rect().right() - 0.5, ui.max_rect().top()),
                    Pos2::new(ui.max_rect().right() - 0.5, ui.max_rect().bottom()),
                ],
                Stroke::new(1.0, BORDER_SUBTLE),
            );
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                ui.label(rich_semi("声乐轨", 13.0, TEXT_PRIMARY));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(10.0);
                    if self.preview_node.is_some() {
                        ui.label(rich("预览中", 11.0, SKY));
                    } else if icons::icon_button(
                        ui,
                        Icon::Plus,
                        "添加一条声乐轨（同一 History，可撤销）",
                        true,
                        false,
                    )
                    .clicked()
                        && self.preview_node.is_none()
                    {
                        let id = self.controller.session.next_available_track_id("vocal");
                        let result = self
                            .controller
                            .session
                            .add_vocal_track(self.displayed_pin, &id);
                        if result.is_ok() {
                            self.editing.track = id;
                            self.editing.selected.clear();
                            self.editing.draft = None;
                            self.sync_after_history_change();
                        }
                        self.report_edit(result, "已添加声乐轨", ctx);
                    }
                });
            });
            ui.add_space(6.0);

            let display_snap = self.display_snapshot();
            egui::ScrollArea::vertical()
                .id_salt("vocal_tracks")
                .max_height((ui.available_height() - 170.0).max(50.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for (idx, track) in display_snap.tracks.iter().enumerate() {
                        let is_active = track.id == self.editing.track;
                        let color = track_accent(idx);
                        let (rect, _) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 45.0),
                            egui::Sense::hover(),
                        );
                        let mut body = rect;
                        body.max.x -= 30.0;
                        let resp = ui.interact(
                            body,
                            ui.id().with(("track", &track.id)),
                            egui::Sense::click(),
                        );
                        let name = track_display_name(&display_snap, &track.id);
                        ui.painter().rect_filled(
                            rect,
                            CornerRadius::ZERO,
                            if is_active {
                                Color32::from_rgb(24, 31, 46)
                            } else {
                                PANEL_BG
                            },
                        );
                        ui.painter().rect_filled(
                            Rect::from_min_size(
                                rect.min,
                                Vec2::new(if is_active { 3.5 } else { 2.0 }, rect.height()),
                            ),
                            0.0,
                            if is_active {
                                color
                            } else {
                                color.gamma_multiply(0.38)
                            },
                        );
                        ui.painter()
                            .with_clip_rect(ui.clip_rect().intersect(Rect::from_min_max(
                                rect.min,
                                Pos2::new(body.right() - 78.0, rect.bottom()),
                            )))
                            .text(
                                rect.left_top() + Vec2::new(12.0, 10.0),
                                egui::Align2::LEFT_TOP,
                                &name,
                                semi_font(12.5),
                                if is_active {
                                    TEXT_PRIMARY
                                } else {
                                    TEXT_SECONDARY
                                },
                            );
                        ui.painter().text(
                            rect.left_top() + Vec2::new(12.0, 26.0),
                            egui::Align2::LEFT_TOP,
                            format!("{} 个音符", track.notes.len()),
                            sans_font(11.0),
                            TEXT_MUTED,
                        );
                        // 轨道片段预览：与历史卡片共用音符条带组件，不再用折线跨休止连点。
                        let strip_notes: Vec<StripNote> = track
                            .notes
                            .iter()
                            .map(|n| {
                                StripNote::new(
                                    n.start_tick,
                                    n.end_tick,
                                    crate::pitch_support::midi_key(&n.content.pitch),
                                    color.gamma_multiply(if is_active { 1.0 } else { 0.55 }),
                                )
                            })
                            .collect();
                        if let Some(span) = TickSpan::covering(&strip_notes) {
                            let preview = Rect::from_min_max(
                                Pos2::new(body.right() - 50.0, rect.top() + 9.0),
                                Pos2::new(body.right() - 6.0, rect.top() + 37.0),
                            );
                            ui.painter()
                                .rect_filled(preview, CornerRadius::same(3), WELL_BG);
                            NoteStrip::new(&strip_notes, span)
                                .paint(ui.painter(), preview.shrink2(Vec2::new(3.0, 2.0)));
                        }
                        if self.preview_node.is_some() {
                            continue;
                        }
                        // Solo 只作为轨道头上的图形按钮，不占裸键盘 S（S 留给画布拆分工具）。
                        let solo_rect = Rect::from_center_size(
                            Pos2::new(body.right() - 64.0, rect.center().y),
                            Vec2::new(22.0, 22.0),
                        );
                        let is_solo = self.playback.solo_tracks.contains(&track.id);
                        let solo_resp = ui.put(
                            solo_rect,
                            egui::Button::new(rich_semi(
                                "S",
                                11.5,
                                if is_solo {
                                    TEXT_ON_AMBER
                                } else {
                                    TEXT_SECONDARY
                                },
                            ))
                            .fill(if is_solo { HUMAN_GOLD } else { WELL_BG })
                            .stroke(Stroke::new(
                                1.0,
                                if is_solo { HUMAN_GOLD } else { BORDER_CONTROL },
                            )),
                        );
                        self.ui_hit_rects
                            .insert(format!("track_solo_{idx}"), solo_rect);
                        let solo_clicked = solo_resp.clicked();
                        if solo_clicked {
                            if is_solo {
                                self.playback.solo_tracks.remove(&track.id);
                            } else {
                                self.playback.solo_tracks.insert(track.id.clone());
                            }
                            let msg = if self.playback.solo_tracks.is_empty() {
                                "已取消全部独奏 · 恢复多轨试听".to_owned()
                            } else {
                                let names: Vec<String> = display_snap
                                    .tracks
                                    .iter()
                                    .filter(|t| self.playback.solo_tracks.contains(&t.id))
                                    .map(|t| track_display_name(&display_snap, &t.id))
                                    .collect();
                                format!("独奏模式：只试听 {}", names.join("、"))
                            };
                            self.flash(msg, StatusKind::Info, ctx);
                            if self.playback.player.state() != PlaybackState::Idle {
                                let resume = self
                                    .playhead_tick()
                                    .unwrap_or(self.playback.cursor_tick as f64)
                                    as u64;
                                self.playback.player.stop();
                                self.playback.was_playing = false;
                                self.playback.cursor_tick = resume;
                                self.toggle_playback(ctx);
                            }
                        }
                        solo_resp.on_hover_text(if is_solo {
                            "取消独奏（恢复多轨试听）"
                        } else {
                            "独奏此轨（试听时只播放独奏轨道；再次点击或再点一条取消）"
                        });
                        let options = Rect::from_center_size(
                            Pos2::new(rect.right() - 16.0, rect.center().y),
                            Vec2::splat(26.0),
                        );
                        let edit = ui
                            .put(
                                options,
                                egui::Button::new(rich_semi("···", 15.0, TEXT_SECONDARY))
                                    .frame(false),
                            )
                            .on_hover_text("编辑或删除声乐轨");
                        self.ui_hit_rects
                            .insert(format!("track_edit_{idx}"), edit.rect);
                        let resp = resp.on_hover_text(&name);
                        if !solo_clicked
                            && (edit.clicked() || resp.secondary_clicked() || resp.double_clicked())
                        {
                            self.editing.track_dialog = Some(TrackDialog {
                                pin: display_snap.history_pin,
                                id: track.id.clone(),
                                original: name.clone(),
                                name,
                                note_count: track.notes.len(),
                                can_delete: display_snap.tracks.len() > 1,
                                deleting: false,
                                focus: true,
                            });
                        } else if !solo_clicked && resp.clicked() {
                            self.editing.track = track.id.clone();
                            self.editing.selected.clear();
                            self.editing.draft = None;
                            self.preview_node = None;
                            self.cache.score_cache_key = None;
                            self.cache.curve_cache_key = None;
                            self.cache.receipt_key = None;
                            self.select_first_note_or_clear();
                        }
                    }
                });

            ui.add_space(6.0);
            ui.painter().line_segment(
                [
                    Pos2::new(ui.max_rect().left() + 12.0, ui.cursor().top()),
                    Pos2::new(ui.max_rect().right() - 12.0, ui.cursor().top()),
                ],
                Stroke::new(1.0, BORDER_SUBTLE),
            );
            ui.add_space(6.0);

            // 手调状态概览：预览时读预览快照的手调检查；图标统一用 draw_glyph 矢量绘制。
            let check = if let Some((pin, _)) = &self.preview_node {
                self.controller
                    .session
                    .inspect_pins_at(*pin, &self.editing.track, &self.pin_host())
                    .unwrap_or_default()
            } else {
                self.cache.check_cache.clone().unwrap_or_default()
            };
            let eff = check
                .pins
                .iter()
                .filter(|p| p.status == PinStatus::Effective)
                .count();
            let review = check
                .pins
                .iter()
                .filter(|p| p.status == PinStatus::NeedsReview)
                .count();
            let inapp = check
                .pins
                .iter()
                .filter(|p| p.status != PinStatus::Effective && p.status != PinStatus::NeedsReview)
                .count();
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                ui.label(rich_semi("本轨手调", 12.5, TEXT_PRIMARY));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(10.0);
                    if check.pins.is_empty() {
                        pill_label(ui, "暂无手调", TEXT_MUTED, false);
                    } else if eff == check.pins.len() {
                        pill_label(ui, "全部生效", GOOD_GREEN_LEFT, true);
                    } else if inapp > 0 {
                        pill_label(ui, "含超范围项", CORAL, false);
                    } else if eff == 0 {
                        pill_label(ui, "全部待确认", SAND, false);
                    } else {
                        pill_label(ui, "部分生效", SAND, false);
                    }
                });
            });
            ui.add_space(6.0);
            for (glyph, col, status, count) in [
                (Glyph::Keep, GOOD_GREEN_LEFT, PinStatus::Effective, eff),
                (Glyph::Pending, SAND, PinStatus::NeedsReview, review),
                (Glyph::Degrade, CORAL, PinStatus::Inapplicable, inapp),
            ] {
                let label = crate::ui::theme::pin_status_full_label(status);
                ui.horizontal(|ui| {
                    ui.add_space(14.0);
                    let (r, _) =
                        ui.allocate_exact_size(Vec2::new(20.0, 18.0), egui::Sense::hover());
                    draw_glyph(ui.painter(), r.center(), 3.6, glyph, col);
                    ui.label(rich(
                        label,
                        11.5,
                        if count > 0 { TEXT_PRIMARY } else { TEXT_MUTED },
                    ));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(16.0);
                        ui.label(rich(
                            count.to_string(),
                            11.5,
                            if count > 0 { col } else { TEXT_MUTED },
                        ));
                    });
                });
            }
            if !check.track_passed && !check.pins.is_empty() {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    if small_button(ui, "查看手调对账单 →", true).clicked() {
                        self.panels.inspector_tab = InspectorTab::Receipt;
                    }
                });
            }

            ui.add_space(6.0);
            ui.painter().line_segment(
                [
                    Pos2::new(ui.max_rect().left() + 12.0, ui.cursor().top()),
                    Pos2::new(ui.max_rect().right() - 12.0, ui.cursor().top()),
                ],
                Stroke::new(1.0, BORDER_SUBTLE),
            );
            ui.add_space(6.0);

            #[cfg(feature = "demo-harness")]
            if self.recorder.is_active() {
                self.draw_demo_sidebar(ui, ctx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(editor: &mut Editor, ctx: &egui::Context, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            editor.ui_hit_rects.clear();
            egui::CentralPanel::default().show(ctx, |ui| {
                let rect = Rect::from_min_size(ui.min_rect().min, Vec2::new(220.0, 760.0));
                editor.draw_left_panel(ui, rect, ctx, &editor.controller.session.snapshot());
            });
            editor.draw_track_dialog(ctx);
        });
    }

    fn click(editor: &mut Editor, ctx: &egui::Context, key: &str) {
        frame(editor, ctx, vec![]);
        frame(editor, ctx, vec![]);
        let pos = editor.ui_hit_rects[key].center();
        for pressed in [true, false] {
            frame(
                editor,
                ctx,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
    }

    #[test]
    fn normal_sidebar_edits_tracks_without_demo_cards() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut editor = Editor::with_audio_mode(true);
        click(&mut editor, &ctx, "track_edit_0");
        assert!(!editor.ui_hit_rects.contains_key("scene_card_0"));
        editor.editing.track_dialog.as_mut().unwrap().name = "独唱".into();
        click(&mut editor, &ctx, "track_apply");
        let renamed = editor.controller.session.snapshot();
        assert_eq!(track_display_name(&renamed, "lead"), "独唱");
        click(&mut editor, &ctx, "track_edit_0");
        click(&mut editor, &ctx, "track_delete");
        assert_eq!(editor.controller.session.history_pin(), renamed.history_pin);
        click(&mut editor, &ctx, "track_confirm_delete");
        assert_eq!(editor.editing.track, "harmony");
        assert!(editor.editing.selected.is_empty());
        assert!(editor.controller.session.snapshot().track("lead").is_none());
        click(&mut editor, &ctx, "track_edit_0");
        click(&mut editor, &ctx, "track_delete");
        assert!(!editor.editing.track_dialog.as_ref().unwrap().deleting);
        editor.editing.track_dialog = None;
        editor.undo(&ctx);
        assert_eq!(editor.controller.session.snapshot().tracks, renamed.tracks);
    }
}
