use super::*;

impl Editor {
    pub(super) fn draw_props_content(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.preview_node.is_some() {
            well_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(rich("正在只读预览历史版本", 12.5, HUMAN_GOLD));
                ui.add(
                    egui::Label::new(rich(
                        "预览不会改动工程。点上方「回到现在」后可继续编辑。",
                        11.5,
                        TEXT_SECONDARY,
                    ))
                    .wrap(),
                );
            });
            ui.add_space(8.0);
        }

        let current_track = self.editing.track.clone();
        let draft_valid = self.editing.draft.as_ref().is_some_and(|d| {
            self.controller
                .session
                .snapshot()
                .note(&d.track_id, &d.note_id)
                .is_some()
        });

        if !draft_valid {
            ui.label(rich_semi("从乐谱开始", 14.0, TEXT_PRIMARY));
            ui.add_space(4.0);
            ui.add(egui::Label::new(rich(
                "点选音符查看歌词、音高与手调；双击歌词原位改词；双击空白处插入音符；拖动边缘改时值。",
                12.0,
                TEXT_SECONDARY,
            )).wrap());
            ui.add_space(10.0);
            if button_styled(ui, "＋ 在乐句末尾插入音符", true, true, false).clicked() {
                let snap = self.controller.session.snapshot();
                let end_max = snap
                    .track(&current_track)
                    .map(|t| t.notes.iter().map(|n| n.end_tick).max().unwrap_or(0))
                    .unwrap_or(0);
                let start = (end_max / self.view.snap) * self.view.snap;
                let id = self
                    .controller
                    .session
                    .next_available_note_id(&current_track, "note")
                    .unwrap_or_else(|_| {
                        format!("note_{}", self.controller.session.history_pin().value())
                    });
                let mut note = parhelion_app::NewNote::new(&id, start, start + 480, 64);
                note.content.lyric = Some("啦".to_owned());
                let res =
                    self.controller
                        .session
                        .insert_note(self.displayed_pin, &current_track, note);
                if res.is_ok() {
                    self.select_single_on(&current_track, &id);
                }
                self.report_edit(res, "已在乐句末尾插入音符", ctx);
            }
            return;
        }

        let mut draft = self.editing.draft.clone().unwrap();
        let note_view = self
            .controller
            .session
            .snapshot()
            .note(&draft.track_id, &draft.note_id)
            .cloned();
        let Some(note_view) = note_view else {
            return;
        };

        // 头部：歌词大字 + 音名徽标
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(
                    rich(
                        if draft.lyric.is_empty() {
                            "（空歌词）"
                        } else {
                            &draft.lyric
                        },
                        24.0,
                        TEXT_PRIMARY,
                    )
                    .font(lyric_font(24.0)),
                );
                ui.add_space(2.0);
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let badge = Rect::from_center_size(
                    Pos2::new(ui.cursor().right() - 32.0, ui.cursor().top() + 22.0),
                    Vec2::new(58.0, 34.0),
                );
                ui.painter().rect_filled(badge, cr(4.0), WELL_BG);
                ui.painter().rect_stroke(
                    badge,
                    cr(4.0),
                    Stroke::new(1.0, BORDER_CONTROL),
                    StrokeKind::Inside,
                );
                ui.painter().text(
                    badge.center() + Vec2::new(0.0, -5.0),
                    Align2::CENTER_CENTER,
                    note_name(crate::pitch_support::midi_key(&draft.pitch)),
                    mono_font(13.5),
                    HUMAN_GOLD,
                );
                ui.painter().text(
                    badge.center() + Vec2::new(0.0, 9.0),
                    Align2::CENTER_CENTER,
                    format!("MIDI {}", crate::pitch_support::midi_key(&draft.pitch)),
                    mono_font(9.5),
                    TEXT_MUTED,
                );
            });
        });

        // 该音符手调状态胶囊
        let note_pins: Vec<PinView> = self
            .cache
            .check_cache
            .as_ref()
            .map(|c| {
                c.pins_for_note(&note_view.id)
                    .into_iter()
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        if !note_pins.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for pin in &note_pins {
                    let (glyph, color, status_label) = pin_status_style(pin.status);
                    let text = format!(
                        "{} · {status_label}",
                        self.pin_display_label(&pin.channel, pin.kind)
                    );
                    let w = text.chars().count() as f32 * 10.8 + 28.0;
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 22.0), Sense::click());
                    ui.painter().rect_filled(rect, cr(10.0), WELL_BG);
                    ui.painter().rect_stroke(
                        rect,
                        cr(10.0),
                        Stroke::new(1.0, color.gamma_multiply(0.65)),
                        StrokeKind::Inside,
                    );
                    draw_glyph(
                        ui.painter(),
                        Pos2::new(rect.left() + 11.0, rect.center().y),
                        3.0,
                        glyph,
                        color,
                    );
                    ui.painter().text(
                        Pos2::new(rect.left() + 20.0, rect.center().y),
                        Align2::LEFT_CENTER,
                        text,
                        sans_font(10.5),
                        color,
                    );
                    if resp.clicked() {
                        self.panels.inspector_tab = InspectorTab::Receipt;
                    }
                }
            });
        }
        section_divider(ui);

        // 陈旧草稿保护横幅：绝不偷换游标，绝不丢用户输入。
        let is_stale = draft.opened_pin != self.displayed_pin;
        if is_stale {
            let stale_frame = egui::Frame::new()
                .fill(Color32::from_rgb(42, 38, 28))
                .stroke(Stroke::new(1.0, SAND.gamma_multiply(0.7)))
                .corner_radius(cr(4.0))
                .inner_margin(egui::Margin::symmetric(10, 8));
            let mut action = 0u8;
            stale_frame.show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(rich("乐谱已更新 · 你的草稿已保留", 12.0, SAND));
                ui.add(
                    egui::Label::new(rich(
                        "期间乐谱发生了编辑或撤销。你在下方填写的歌词和音高没有被覆盖。",
                        11.0,
                        TEXT_SECONDARY,
                    ))
                    .wrap(),
                );
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if small_button(ui, "应用到最新乐谱", true).clicked() {
                        action = 1;
                    }
                    if small_button(ui, "放弃草稿并同步", true).clicked() {
                        action = 2;
                    }
                });
            });
            if action == 1 {
                self.apply_note_draft(true, ctx);
                return;
            } else if action == 2 {
                self.editing.draft = self.make_draft(&draft.track_id, &draft.note_id);
                self.editing.draft_error = None;
                return;
            }
            ui.add_space(6.0);
        }

        if let Some(err) = &self.editing.draft_error {
            ui.add(egui::Label::new(rich(err, 11.5, CORAL)).wrap());
            ui.add_space(4.0);
        }

        ui.label(rich_semi("歌词与读音", 12.5, TEXT_PRIMARY));
        ui.add_space(2.0);
        let lyric_resp = ui.add(
            egui::TextEdit::singleline(&mut draft.lyric)
                .font(lyric_font(14.0))
                .hint_text(rich("输入汉字歌词（支持中文输入法）", 12.0, TEXT_MUTED))
                .desired_width(ui.available_width()),
        );
        let ime_now = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Ime(_))));
        let enter_pressed = ui.input(|i| i.key_pressed(egui::Key::Enter));
        let esc_pressed = ui.input(|i| i.key_pressed(egui::Key::Escape));
        let lyric_commit = draft.lyric != draft.initial_lyric
            && !is_stale
            && !ime_now
            && !self.editing.ime_composing
            && ((lyric_resp.lost_focus() && !esc_pressed)
                || (lyric_resp.has_focus() && enter_pressed));
        if lyric_commit {
            self.editing.draft = Some(draft.clone());
            self.apply_note_draft(false, ctx);
            draft = self.editing.draft.clone().unwrap_or_else(|| draft.clone());
        }

        // 当前输入对应的音素预览（实时纯函数计算）
        let preview_tokens = phonetics::note_tokens(&NoteView {
            id: note_view.id.clone(),
            start_tick: note_view.start_tick,
            end_tick: note_view.end_tick,
            content: draft.content(),
        });
        ui.horizontal_wrapped(|ui| {
            for token in &preview_tokens {
                let label = token.label(self.panels.phoneme_ipa_mode);
                let w = (ui
                    .painter()
                    .layout_no_wrap(label.clone(), mono_font(11.0), TEXT_PRIMARY)
                    .size()
                    .x
                    + 16.0)
                    .max(30.0);
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 23.0), Sense::hover());
                ui.painter().rect_filled(rect, cr(3.0), WELL_BG);
                ui.painter().rect_stroke(
                    rect,
                    cr(3.0),
                    Stroke::new(1.0, BORDER_SUBTLE),
                    StrokeKind::Inside,
                );
                text_center(
                    ui.painter(),
                    rect,
                    &label,
                    mono_font(11.0),
                    if token.role == phonetics::SegmentRole::Nucleus {
                        HUMAN_GOLD
                    } else {
                        TEXT_SECONDARY
                    },
                );
                let role_name = match token.role {
                    phonetics::SegmentRole::Onset => "声母/起始辅音",
                    phonetics::SegmentRole::Nucleus => "韵母/韵核",
                    phonetics::SegmentRole::Coda => "韵尾辅音",
                };
                resp.on_hover_text(format!("{role_name} · IPA 码 {}", token.code));
            }
            ui.label(rich(
                if draft.melisma {
                    "延续韵母"
                } else {
                    "音素预览"
                },
                10.5,
                TEXT_MUTED,
            ));
        });

        ui.horizontal(|ui| {
            ui.label(rich("显式音素", 11.0, TEXT_MUTED));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if small_button(ui, "清空恢复词典", !draft.explicit_text.is_empty()).clicked()
                {
                    draft.explicit_text.clear();
                }
                if small_button(
                    ui,
                    if self.panels.phoneme_ipa_mode {
                        "IPA → 拼音"
                    } else {
                        "拼音 → IPA"
                    },
                    true,
                )
                .clicked()
                {
                    self.panels.phoneme_ipa_mode = !self.panels.phoneme_ipa_mode;
                }
            });
        });
        ui.add(
            egui::TextEdit::singleline(&mut draft.explicit_text)
                .font(mono_font(11.5))
                .hint_text(rich(
                    "留空按词典发音；可填拼音如 yue4 或 IPA：tʂʰ uɑ ŋ",
                    10.5,
                    TEXT_MUTED,
                ))
                .desired_width(ui.available_width()),
        );

        let lyric_chars: Vec<char> = draft.lyric.trim().chars().collect();
        if lyric_chars.len() == 1 {
            let candidates = phonetics::polyphone_candidates(lyric_chars[0]);
            if candidates.len() > 1 {
                ui.add_space(3.0);
                ui.label(rich(
                    format!("多音字「{}」候选读音 · 写入显式音素不改词", lyric_chars[0]),
                    11.0,
                    TEXT_MUTED,
                ));
                let can_edit = self.preview_node.is_none();
                let mut chosen: Option<String> = None;
                ui.horizontal_wrapped(|ui| {
                    for py in &candidates {
                        if small_button(ui, format!("读 {py}"), can_edit).clicked() {
                            chosen = Some(py.clone());
                        }
                    }
                });
                if let Some(py) = chosen {
                    self.editing.draft = Some(draft.clone());
                    self.apply_pronunciation(&py, ctx);
                    return;
                }
            }
        }

        section_divider(ui);
        ui.label(rich_semi("音高与时值", 12.5, TEXT_PRIMARY));
        let note_commit_enabled =
            draft.opened_pin == self.displayed_pin && self.preview_node.is_none();
        ui.horizontal(|ui| {
            ui.label(rich("音高", 11.5, TEXT_SECONDARY));
            let current = crate::pitch_support::midi_key(&draft.pitch);
            let mut edited = current;
            let pitch_drag = ui.add_enabled(
                note_commit_enabled,
                egui::DragValue::new(&mut edited)
                    .range(crate::MIN_EDIT_PITCH..=crate::MAX_EDIT_PITCH)
                    .speed(0.3)
                    .max_decimals(0),
            );
            ui.label(rich_mono(note_name(edited), 12.5, HUMAN_GOLD));
            let minus = small_button(ui, "-1", note_commit_enabled);
            let plus = small_button(ui, "+1", note_commit_enabled);
            let mut pitch_commit =
                pitch_drag.drag_stopped() || (pitch_drag.changed() && !pitch_drag.dragged());
            if pitch_drag.changed() {
                draft.pitch = parhelion::pitch::Pitch::from(
                    edited.clamp(crate::MIN_EDIT_PITCH, crate::MAX_EDIT_PITCH),
                );
            }
            if minus.clicked() {
                draft.pitch =
                    parhelion::pitch::Pitch::from((current - 1).max(crate::MIN_EDIT_PITCH));
                pitch_commit = true;
            } else if plus.clicked() {
                draft.pitch =
                    parhelion::pitch::Pitch::from((current + 1).min(crate::MAX_EDIT_PITCH));
                pitch_commit = true;
            }
            pitch_drag.on_hover_text("拖动松手即生效（一次拖动 1 步撤销），也可输入后回车");
            if pitch_commit {
                self.editing.draft = Some(draft.clone());
                if draft.note_dirty() && !is_stale {
                    self.apply_note_draft(false, ctx);
                    draft = self.editing.draft.clone().unwrap_or_else(|| draft.clone());
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(rich("音符跨度", 11.5, TEXT_SECONDARY));
            let span_t = (note_view.end_tick - note_view.start_tick) as f64;
            let ms = span_t * 60_000.0 / (self.project_bpm() * 480.0);
            ui.label(rich_mono(
                format!("{:.2} 拍（{ms:.0} ms）", span_t / 480.0),
                11.5,
                TEXT_PRIMARY,
            ));
        });
        ui.horizontal(|ui| {
            ui.label(rich("改长度：", 11.0, TEXT_MUTED));
            for (label, delta) in [("-半拍", -240i64), ("+半拍", 240i64)] {
                if small_button(ui, label, draft.opened_pin == self.displayed_pin).clicked() {
                    let mut s = note_view.start_tick as i64;
                    let mut e = note_view.end_tick as i64;
                    e = (e + delta).max(s + 60);
                    if s < 0 {
                        s = 0;
                    }
                    let res = self.controller.session.retime_notes(
                        self.displayed_pin,
                        vec![parhelion_app::NoteRetime::new(
                            draft.track_id.clone(),
                            draft.note_id.clone(),
                            s as u64,
                            e as u64,
                            draft.pitch.clone(),
                        )],
                    );
                    self.report_edit(res, "已修改音符时值（1 步记录）", ctx);
                    self.editing.draft = self.make_draft(&draft.track_id, &draft.note_id);
                    return;
                }
            }
        });

        let mut melisma_commit = false;
        ui.horizontal(|ui| {
            let mel = ui
                .add_enabled(
                    note_commit_enabled,
                    egui::Checkbox::new(
                        &mut draft.melisma,
                        rich("连音延续（只唱韵母）", 11.5, TEXT_SECONDARY),
                    ),
                )
                .on_hover_text("勾选即生效、可撤销：连音延续音符只唱韵母、不重复声母");
            melisma_commit = mel.changed();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let lyric_dirty = draft.lyric != draft.initial_lyric
                    || draft.explicit_text != draft.initial_explicit_text;
                let can_apply = lyric_dirty && !is_stale && self.preview_node.is_none();
                if button_styled(ui, "应用歌词/读音", false, can_apply, can_apply).clicked() {
                    self.editing.draft = Some(draft.clone());
                    self.apply_note_draft(false, ctx);
                    draft = self.editing.draft.clone().unwrap_or_else(|| draft.clone());
                }
                ui.label(rich(
                    if lyric_dirty {
                        "歌词待应用"
                    } else {
                        "数值即时生效"
                    },
                    10.5,
                    TEXT_MUTED,
                ));
            });
        });
        if melisma_commit {
            self.editing.draft = Some(draft.clone());
            self.apply_note_draft(false, ctx);
            draft = self.editing.draft.clone().unwrap_or_else(|| draft.clone());
        }

        section_divider(ui);
        ui.label(rich_semi("演唱手调", 12.5, TEXT_PRIMARY));
        ui.horizontal(|ui| {
            if small_button(ui, "音头滑入", true).clicked() {
                self.apply_pitch_preset("scoop", ctx);
            }
            if small_button(ui, "尾音上挑", true).clicked() {
                self.apply_pitch_preset("lift", ctx);
            }
            if small_button(ui, "硬音收直", true).clicked() {
                self.apply_pitch_preset("straight", ctx);
            }
        });
        if !note_pins.is_empty()
            && button_styled(ui, "移除该音符全部手调", false, true, false).clicked()
        {
            self.clear_note_pins(&note_view.id, ctx);
        }

        for pin in &note_pins {
            let pin_lyric = self
                .display_snapshot()
                .note(&self.editing.track, &pin.note_id)
                .and_then(|n| n.content.lyric.clone())
                .unwrap_or_else(|| "手调".to_owned());
            well_frame().show(ui, |ui| {
                if is_custom_scalar_pin(pin) {
                    let (sglyph, scol, _) = pin_status_style(pin.status);
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(rich(
                                format!(
                                    "{} · 「{pin_lyric}」",
                                    self.pin_display_label(&pin.channel, pin.kind)
                                ),
                                12.0,
                                TEXT_PRIMARY,
                            ));
                            ui.label(rich(self.pin_summary_text(pin), 11.5, scol));
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let clear_btn =
                                small_button(ui, "清除该手调", self.preview_node.is_none());
                            self.ui_hit_rects.insert(
                                format!("pin_clear_custom:{}", pin.channel),
                                clear_btn.rect,
                            );
                            if clear_btn.clicked() {
                                self.discard_channel_pin(
                                    &draft.track_id,
                                    &pin.note_id,
                                    &pin.channel,
                                    ctx,
                                );
                            }
                        });
                    });
                    ui.add_space(3.0);
                    ui.horizontal(|ui| {
                        let (gr, _) = ui.allocate_exact_size(Vec2::new(14.0, 16.0), Sense::hover());
                        draw_glyph(ui.painter(), gr.center(), 3.0, sglyph, scol);
                        ui.label(rich(
                            crate::ui::theme::pin_status_full_label(pin.status),
                            11.0,
                            scol,
                        ));
                    });
                    ui.label(rich_mono(
                        format!("通道：{}", pin.channel),
                        10.5,
                        TEXT_SECONDARY,
                    ));
                    ui.label(rich(
                        format!("点数：{} 个（字内偏移）", pin.scalar_points.len()),
                        11.0,
                        TEXT_SECONDARY,
                    ));
                    if !pin.reasons.is_empty() {
                        let why = pin
                            .reasons
                            .iter()
                            .map(|r| reason_short_zh(r, &pin.channel))
                            .collect::<Vec<_>>()
                            .join("；");
                        ui.add(egui::Label::new(rich(format!("原因：{why}"), 11.0, CORAL)).wrap());
                    }
                    let meta_label = self
                        .panels
                        .scalar_curve_metas
                        .iter()
                        .find(|m| m.channel == pin.channel)
                        .map(|m| m.label.clone());
                    ui.horizontal_wrapped(|ui| match &meta_label {
                        Some(label) => {
                            ui.label(rich(
                                format!("点编辑请在底部「{label}」泳道进行"),
                                11.0,
                                TEXT_SECONDARY,
                            ));
                            if small_button(ui, "打开泳道", self.preview_node.is_none()).clicked()
                            {
                                self.panels.bottom_lane = BottomLane::Custom(pin.channel.clone());
                            }
                        }
                        None => {
                            ui.label(rich(
                                "未注册底部泳道元数据，点数据已保留。",
                                11.0,
                                TEXT_MUTED,
                            ));
                        }
                    });
                    if !curve_channel_consumed(
                        &pin.channel,
                        &self.current_engine_supported_curve_channels(),
                    ) {
                        ui.label(rich(CURVE_NOT_CONSUMED_HINT, 11.0, TEXT_MUTED));
                    }
                } else {
                    ui.horizontal(|ui| {
                        let (_, color, _) = pin_status_style(pin.status);
                        ui.vertical(|ui| {
                            ui.label(rich(
                                format!("{} · 「{pin_lyric}」", pin.kind.label()),
                                12.0,
                                TEXT_PRIMARY,
                            ));
                            ui.label(rich(self.pin_summary_text(pin), 11.5, color));
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if pin.points.is_empty() {
                                if small_button(ui, "清除", true).clicked() {
                                    let ids = vec![pin.id.clone()];
                                    let res = self.controller.session.discard_pins(
                                        self.displayed_pin,
                                        &draft.track_id,
                                        &ids,
                                        "discard_pin",
                                    );
                                    self.report_edit(res, "已移除时长手调", ctx);
                                }
                            } else {
                                let (rect, _) =
                                    ui.allocate_exact_size(Vec2::new(74.0, 28.0), Sense::hover());
                                draw_mini_curve(
                                    ui.painter(),
                                    rect,
                                    &pin.points,
                                    if pin.status == PinStatus::Effective {
                                        HUMAN_GOLD
                                    } else {
                                        SAND
                                    },
                                );
                            }
                        });
                    });
                }
            });
            ui.add_space(2.0);
        }

        ui.add_space(4.0);
        ui.label(rich_semi("音素时长", 12.5, TEXT_PRIMARY));
        let mut picked_token: Option<usize> = None;
        ui.horizontal_wrapped(|ui| {
            for (idx, token) in preview_tokens.iter().enumerate() {
                let selected = draft.duration_index as usize == idx;
                let label = token.label(self.panels.phoneme_ipa_mode);
                let w = (ui
                    .painter()
                    .layout_no_wrap(label.clone(), mono_font(11.0), TEXT_PRIMARY)
                    .size()
                    .x
                    + 16.0)
                    .max(30.0);
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 24.0), Sense::click());
                ui.painter().rect_filled(
                    rect,
                    cr(3.0),
                    if selected {
                        Color32::from_rgba_unmultiplied(215, 180, 90, 38)
                    } else {
                        WELL_BG
                    },
                );
                ui.painter().rect_stroke(
                    rect,
                    cr(3.0),
                    Stroke::new(
                        if selected { 1.4 } else { 1.0 },
                        if selected {
                            HUMAN_GOLD
                        } else if resp.hovered() {
                            BORDER_CONTROL
                        } else {
                            BORDER_SUBTLE
                        },
                    ),
                    StrokeKind::Inside,
                );
                text_center(
                    ui.painter(),
                    rect,
                    &label,
                    mono_font(11.0),
                    if selected { HUMAN_GOLD } else { TEXT_SECONDARY },
                );
                if resp.clicked() {
                    picked_token = Some(idx);
                }
                let role_name = token.role.duration_label_zh();
                resp.on_hover_text(format!("{role_name} · 点击选择后调整时长"));
            }
        });
        if let Some(idx) = picked_token {
            let ticks = self.duration_ticks_for(&draft.note_id, idx, draft.duration_value);
            draft.duration_index = idx as u64;
            draft.duration_value = ticks;
            draft.initial_duration_value = ticks;
            self.editing.draft = Some(draft.clone());
        }
        let dur_tok_label = preview_tokens
            .get(draft.duration_index as usize)
            .map(|t| {
                let role = t.role.duration_label_zh();
                let lbl = t.label(self.panels.phoneme_ipa_mode);
                format!("当前：{role} · {lbl}")
            })
            .unwrap_or_else(|| format!("当前：第 {} 个音素", draft.duration_index));
        ui.label(rich(dur_tok_label, 11.0, TEXT_MUTED));
        if preview_tokens
            .get(draft.duration_index as usize)
            .is_some_and(|t| t.role == phonetics::SegmentRole::Onset)
        {
            ui.add(
                egui::Label::new(rich(
                    "前发声也可在泳道拖左缘只改提前量，主韵起点不动。",
                    10.5,
                    SKY,
                ))
                .wrap(),
            );
        }
        ui.horizontal(|ui| {
            let ms_per_tick = tick_ms_at(self.project_bpm());
            let (min_d, max_d) = self.duration_limits_for(
                &draft.note_id,
                draft.duration_index as usize,
                draft.duration_value,
            );
            let min_ms = ((min_d as f64 * ms_per_tick).ceil() as i64).max(1);
            let max_ms = ((max_d as f64 * ms_per_tick).floor() as i64).max(min_ms);
            let mut dur_ms = (draft.duration_value as f64 * ms_per_tick).round() as i64;
            let dur_resp = ui.add_enabled(
                note_commit_enabled,
                egui::DragValue::new(&mut dur_ms)
                    .range(min_ms..=max_ms)
                    .speed(0.5)
                    .suffix(" ms"),
            );
            if dur_resp.changed() {
                draft.duration_value = (dur_ms as f64 / ms_per_tick).round() as i64;
                draft.duration_value = draft.duration_value.clamp(min_d, max_d);
            }
            let dur_commit = dur_resp.drag_stopped() || (dur_resp.changed() && !dur_resp.dragged());
            ui.label(rich(
                format!("≈ {:.2} 拍", draft.duration_value as f64 / 480.0),
                11.5,
                HUMAN_GOLD,
            ));
            dur_resp.on_hover_text("毫秒为单位调整当前音素时长，松手即生效（1 步撤销）");
            if dur_commit {
                self.editing.draft = Some(draft.clone());
                if draft.duration_dirty() && !is_stale {
                    self.apply_duration_draft(ctx);
                    draft = self.editing.draft.clone().unwrap_or_else(|| draft.clone());
                }
            }
        });

        section_divider(ui);
        ui.horizontal(|ui| {
            if small_button(ui, "对半拆", true)
                .on_hover_text("在音符中点拆分（S 为点选切点的拆分工具快捷键）")
                .clicked()
            {
                self.select_single(&note_view.id);
                self.split_selected_midpoint(ctx);
            }
            if small_button(ui, "与下一音符合并 (M)", true).clicked() {
                self.select_single(&note_view.id);
                self.merge_selection_or_next(ctx);
            }
            if small_button(ui, "删除", true).clicked() {
                self.select_single(&note_view.id);
                self.delete_selected(ctx);
            }
        });

        if self.panels.developer_mode {
            section_divider(ui);
            self.draw_developer_block(ui, &note_view);
            ui.add_space(16.0);
        }

        self.editing.draft = Some(draft);
    }

    fn duration_ticks_for(&self, note_id: &str, index: usize, fallback: i64) -> i64 {
        if let Some(check) = &self.cache.check_cache {
            for (nid, vals) in &check.lowered_durations {
                if nid == note_id
                    && let Some((_, d)) = vals.iter().find(|(i, _)| *i as usize == index)
                {
                    return *d;
                }
            }
        }
        self.cache
            .token_timing_map
            .get(note_id)
            .and_then(|ts| ts.get(index))
            .map(crate::pipeline::planned_duration_ticks)
            .unwrap_or(fallback)
    }

    pub(super) fn draw_developer_block(&self, ui: &mut egui::Ui, note: &NoteView) {
        ui.label(rich_semi("开发者诊断", 12.0, SKY));
        well_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let kv = |ui: &mut egui::Ui, k: &str, v: String, col: Color32| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let (r1, _) = ui.allocate_exact_size(Vec2::new(88.0, 18.0), Sense::hover());
                    ui.painter().text(
                        r1.left_center(),
                        Align2::LEFT_CENTER,
                        k,
                        sans_font(11.0),
                        TEXT_MUTED,
                    );
                    ui.label(rich_mono(v, 10.5, col));
                });
            };
            kv(
                ui,
                "当前版本位置",
                format!("#{}", self.controller.session.history_pin().value()),
                TEXT_SECONDARY,
            );
            kv(
                ui,
                "最新历史序号",
                format!("#{}", self.controller.session.tip_pin().value()),
                TEXT_SECONDARY,
            );
            kv(
                ui,
                "历史版本数",
                format!("{} 个", self.cache.history.len()),
                TEXT_SECONDARY,
            );
            kv(ui, "音符 ID", note.id.clone(), TEXT_SECONDARY);
            kv(
                ui,
                "音符区间",
                format!("{}–{} tick", note.start_tick, note.end_tick),
                TEXT_SECONDARY,
            );
            if let Some(check) = &self.cache.check_cache {
                kv(
                    ui,
                    "引擎准入",
                    if check.track_passed {
                        "通过".to_owned()
                    } else {
                        "未通过".to_owned()
                    },
                    if check.track_passed {
                        GOOD_GREEN
                    } else {
                        CORAL
                    },
                );
                kv(
                    ui,
                    "提示明细条数",
                    format!("{}", check.issues.len()),
                    TEXT_SECONDARY,
                );
                kv(
                    ui,
                    "原始校验项",
                    format!("{}", check.kernel_probe_issues),
                    TEXT_SECONDARY,
                );
                ui.add_space(4.0);
                ui.label(rich("手调摘要短码", 10.5, TEXT_MUTED));
                for p in &check.pins {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let (r1, _) = ui.allocate_exact_size(Vec2::new(88.0, 18.0), Sense::hover());
                        ui.painter().text(
                            r1.left_center(),
                            Align2::LEFT_CENTER,
                            short_id(&p.id),
                            mono_font(9.5),
                            TEXT_MUTED,
                        );
                        ui.label(rich_mono(p.digest_short.clone(), 10.0, TEXT_SECONDARY));
                    });
                }
            }
        });
    }
}
