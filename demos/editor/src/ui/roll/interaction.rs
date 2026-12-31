use super::*;

impl Editor {
    pub(super) fn existing_pitch_points_for(
        &self,
        note_id: &str,
        check: &parhelion_app::PinCheckReport,
    ) -> Vec<LocalPoint> {
        check
            .pins
            .iter()
            .find(|p| {
                p.note_id == note_id
                    && p.channel == parhelion::pin_lifecycle::pin_channel::PITCH_OFFSET
            })
            .map(|p| p.points.clone())
            .unwrap_or_default()
    }

    pub(super) fn execute_split_at(&mut self, note: &NoteView, at_tick: u64, ctx: &egui::Context) {
        if at_tick <= note.start_tick || at_tick >= note.end_tick {
            self.flash("切分点必须严格在音符内部", StatusKind::Warn, ctx);
            return;
        }
        let new_id = match self
            .controller
            .session
            .next_available_note_id(&self.editing.track.clone(), &note.id)
        {
            Ok(id) => id,
            Err(e) => {
                self.flash(app_error_zh(&e), StatusKind::Error, ctx);
                return;
            }
        };
        self.request_gesture(
            parhelion_app::GestureRequest::Split {
                track_id: self.editing.track.clone(),
                note_id: note.id.clone(),
                new_id,
                at_tick,
            },
            "拆分音符".to_owned(),
            ctx,
        );
    }

    pub(super) fn insert_note_at_canvas(
        &mut self,
        pos: Pos2,
        geom: &TimelineGeom,
        roll_top: f32,
        row_h: f32,
        track_notes: &[NoteView],
        ctx: &egui::Context,
    ) {
        let raw_tick = (geom.x_to_tick(pos.x).max(0.0) / self.view.snap as f64).floor()
            * self.view.snap as f64;
        let start_tick = raw_tick as u64;
        let mut end_tick = start_tick + self.view.snap.clamp(240, 480);
        let pitch =
            y_to_pitch(pos.y, roll_top, self.top_pitch_f(), row_h).clamp(LOW_PITCH, HIGH_PITCH);
        for other in track_notes {
            if note_span_overlap(other.start_tick, other.end_tick, start_tick, end_tick) {
                if other.start_tick > start_tick {
                    end_tick = other.start_tick;
                } else {
                    self.flash(
                        "该位置已有音符；可拖动已有音符横移，或换一个空白位置双击",
                        StatusKind::Warn,
                        ctx,
                    );
                    return;
                }
            }
        }
        if end_tick <= start_tick {
            self.flash("空白间隙太小，放不下新音符", StatusKind::Warn, ctx);
            return;
        }
        let id = match self
            .controller
            .session
            .next_available_note_id(&self.editing.track.clone(), "note")
        {
            Ok(id) => id,
            Err(e) => {
                self.flash(app_error_zh(&e), StatusKind::Error, ctx);
                return;
            }
        };
        let mut note = NewNote::new(&id, start_tick, end_tick, pitch);
        note.content.lyric = Some("啦".to_owned());
        note.after_id = track_notes
            .iter()
            .filter(|n| n.start_tick <= start_tick)
            .max_by_key(|n| n.start_tick)
            .map(|n| n.id.clone());
        let result = self.controller.session.insert_note(
            self.displayed_pin,
            &self.editing.track.clone(),
            note,
        );
        if result.is_ok() {
            let track_id = self.editing.track.clone();
            self.select_single_on(&track_id, &id);
            self.editing.inline_lyric = Some(InlineLyric {
                track_id,
                note_id: id,
                text: "啦".to_owned(),
                opened_pin: self.controller.session.history_pin(),
                focus_set: false,
            });
        }
        self.report_edit(result, "已插入音符 · 直接输入歌词后回车", ctx);
    }

    pub(super) fn handle_roll_scroll_and_zoom(
        &mut self,
        ui: &mut egui::Ui,
        roll_rect: Rect,
        geom: &TimelineGeom,
        _ctx: &egui::Context,
    ) {
        let hover = ui.input(|i| i.pointer.hover_pos());
        let Some(pos) = hover.filter(|p| {
            geom.left <= p.x
                && p.x <= geom.right
                && roll_rect.top() <= p.y
                && p.y <= roll_rect.bottom()
        }) else {
            return;
        };
        if self.drags.note_drag.is_some()
            || self.drags.curve_stroke.is_some()
            || self.drags.marquee.is_some()
            || self.drags.pan_drag.is_some()
            || ui.input(|i| i.pointer.middle_down())
        {
            return;
        }
        let scroll = ui.input(|i| i.raw_scroll_delta);
        if scroll == Vec2::ZERO {
            return;
        }
        let row_h = crate::roll::roll_row_height(roll_rect.height());
        if ui.input(|i| i.modifiers.ctrl) {
            let anchor_tick = geom.x_to_tick(pos.x);
            let factor = (1.0 + scroll.y * 0.0018).clamp(0.5, 2.0);
            let new_px_per_beat =
                (self.view.px_per_beat * factor).clamp(PX_PER_BEAT_MIN, PX_PER_BEAT_MAX);
            let new_px_per_tick = new_px_per_beat / TPQN_F as f32;
            self.view.px_per_beat = new_px_per_beat;
            self.view.view_start_tick =
                (anchor_tick - ((pos.x - geom.left) / new_px_per_tick) as f64).max(-120.0);
        } else if ui.input(|i| i.modifiers.shift) || scroll.x.abs() > scroll.y.abs() {
            let sx = if scroll.x.abs() > scroll.y.abs() {
                scroll.x
            } else {
                scroll.y
            };
            self.view.view_start_tick =
                (self.view.view_start_tick - (sx / geom.px_per_tick) as f64).max(-120.0);
        } else {
            let delta_rows = (scroll.y / row_h).round() as i64;
            self.view.top_pitch =
                crate::roll::clamp_view_top_pitch(self.view.top_pitch + delta_rows);
            self.view.top_pitch_frac = 0.0;
        }
        ui.ctx().request_repaint();
    }

    pub(super) fn draw_inline_lyric(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        geom: &TimelineGeom,
        notes: &[NoteView],
        roll_rect: Rect,
    ) {
        let Some(mut inline) = self.editing.inline_lyric.take() else {
            return;
        };
        // 双击空白刚插入的新音符不在本帧开头缓存的 notes 切片里：必须读最新快照，
        // 且任何未找到的情况下都不能把 .take() 出来的内联编辑状态丢掉。
        let fresh_snap = self.display_snapshot();
        let found = fresh_snap
            .track(&inline.track_id)
            .and_then(|t| t.notes.iter().find(|n| n.id == inline.note_id))
            .cloned()
            .or_else(|| notes.iter().find(|n| n.id == inline.note_id).cloned());
        let Some(note) = found else {
            self.editing.inline_lyric = Some(inline);
            return;
        };
        let row_h = crate::roll::roll_row_height(roll_rect.height());
        let r = note_rect(&note, geom, roll_rect.top(), self.top_pitch_f(), row_h);
        let area_x = r.left().max(geom.left + 4.0).min(geom.right - 210.0);
        let area_y = (r.bottom() + 6.0)
            .min(roll_rect.bottom() - 62.0)
            .max(roll_rect.top() + 4.0);

        let mut commit = false;
        let mut cancel = false;
        egui::Area::new(ui.id().with(("inline_lyric_area", &inline.note_id)))
            .order(egui::Order::Foreground)
            .fixed_pos(Pos2::new(area_x, area_y))
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(ELEVATED_BG)
                    .stroke(Stroke::new(1.2, HUMAN_GOLD_DIM))
                    .corner_radius(cr(4.0))
                    .inner_margin(egui::Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        ui.set_width(r.width().max(186.0));
                        let edit = egui::TextEdit::singleline(&mut inline.text)
                            .font(lyric_font(13.5))
                            .desired_width(r.width().max(170.0))
                            .margin(egui::Margin::symmetric(6, 4));
                        let resp = ui.add(edit);
                        if !inline.focus_set {
                            resp.request_focus();
                            inline.focus_set = true;
                        }
                        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                        let ime_event =
                            ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Ime(_))));
                        let ime_busy = self.editing.ime_composing || ime_event;
                        if enter && ime_busy {
                            // TextEdit 对 Enter 默认交还焦点；IME 组合中的回车需要把焦点留在歌词框，
                            // 否则紧随其后的 Commit 汉字和后续字符进不了输入框。
                            resp.request_focus();
                        }
                        if enter && !ime_busy && !inline.text.trim().is_empty() {
                            commit = true;
                        }
                        if ui.input(|i| i.key_pressed(egui::Key::Escape)) && !ime_busy {
                            cancel = true;
                        }
                        ui.horizontal(|ui| {
                            if button_styled(
                                ui,
                                "确定 (Enter)",
                                true,
                                !inline.text.trim().is_empty(),
                                true,
                            )
                            .on_hover_text("歌词改动会更新字音读音；也可直接按 Enter 提交")
                            .clicked()
                            {
                                commit = true;
                            }
                            if small_button(ui, "取消", true)
                                .on_hover_text("放弃本次改词（Esc）")
                                .clicked()
                            {
                                cancel = true;
                            }
                        });
                    });
            });

        if commit && !cancel {
            let mut content = note.content();
            content.lyric = Some(inline.text.trim().to_owned());
            if note.content.lyric.as_deref() != Some(inline.text.trim()) {
                content.explicit_phonemes = None;
            }
            let result = self.controller.session.update_note(
                inline.opened_pin,
                &inline.track_id,
                &note.id,
                content,
            );
            let ok = result.is_ok();
            self.report_edit(
                result,
                format!("歌词已改为「{}」（1 步记录）", inline.text.trim()),
                ctx,
            );
            if ok {
                self.editing.draft = self.make_draft(&inline.track_id, &note.id);
                return;
            }
            // 失败保留输入框与草稿，绝不静默丢弃用户输入。
        }
        if !cancel {
            self.editing.inline_lyric = Some(inline);
        }
    }
}
