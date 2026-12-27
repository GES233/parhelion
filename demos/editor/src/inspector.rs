//! 右侧检查器：音符属性（IME 友好、陈旧保护）与重适配三态对账单。

use eframe::egui::{
    self, Align2, Color32, CornerRadius, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Vec2,
};
use parhelion_app::{
    LocalPoint, NoteView, PinIssueReason, PinKind, PinStatus, PinView, RepatchAction,
    RepatchItemView,
};

use crate::{
    AuditionMode, BottomLane, Editor, InspectorTab,
    icons::{self, Icon},
    phonetics,
    theme::*,
    track_display_name,
};

fn cr(r: f32) -> CornerRadius {
    CornerRadius::same(r.clamp(0.0, 255.0) as u8)
}

const GOOD_GREEN: Color32 = Color32::from_rgb(108, 204, 158);

fn tick_ms_at(bpm: f64) -> f64 {
    60_000.0 / (bpm.max(1.0) * 480.0)
}

fn reason_short_zh(reason: &PinIssueReason, _bpm: f64) -> String {
    match reason {
        PinIssueReason::PitchOutOfRange { .. } => "超出当前绑定音符长度（未截断）".to_owned(),
        PinIssueReason::SegmentRefMismatch => "引用的成员归属变了，需更新指向".to_owned(),
        PinIssueReason::PhonemeIndexOutOfRange { index, len } => {
            format!("第 {index} 个音素不存在（当前共 {len} 个）")
        }
        PinIssueReason::InvalidDuration => "时长数值不合法（必须为正数）".to_owned(),
        PinIssueReason::BaseChanged => "字音或音符结构已变化，绑定待确认".to_owned(),
        PinIssueReason::MissingPhonologyDigest => "缺少音系摘要，无法核对字音".to_owned(),
        PinIssueReason::TargetMissing => "所属音符已不在乐谱中".to_owned(),
        PinIssueReason::StaticAnchor => "身份锚点未对齐当前版本".to_owned(),
        PinIssueReason::ModelProbe(message) => format!("模型探针提示：{message}"),
        PinIssueReason::Unsupported => "该手调类型暂不支持此操作".to_owned(),
    }
}

fn reason_text_zh(reason: &PinIssueReason, _bpm: f64) -> String {
    match reason {
        PinIssueReason::PitchOutOfRange { .. } => {
            "手调只绑左半；超出的点落在右半延续音里。\n不截断，先整笔暂停。".to_owned()
        }
        PinIssueReason::SegmentRefMismatch => {
            "时长引用的成员归属变了（如拆开后又合回）。可以选择把引用更新到合回后的字上。"
                .to_owned()
        }
        PinIssueReason::PhonemeIndexOutOfRange { index, len } => {
            format!("引用了第 {index} 个音素，但当前音符只有 {len} 个音素。")
        }
        PinIssueReason::InvalidDuration => "时长数值必须是正数。".to_owned(),
        PinIssueReason::BaseChanged => {
            "歌词、读音或音符结构发生了变化，原来的绑定信息不再匹配；确认恢复前不会进入发声。"
                .to_owned()
        }
        PinIssueReason::MissingPhonologyDigest => "缺少音系摘要，无法建立字音对应。".to_owned(),
        PinIssueReason::TargetMissing => "所属音符已不在当前乐谱中。".to_owned(),
        PinIssueReason::StaticAnchor => "身份锚点尚未对齐当前空间版本。".to_owned(),
        PinIssueReason::ModelProbe(message) => format!("模型探针报告：{message}"),
        PinIssueReason::Unsupported => "该手调类型暂不支持当前操作。".to_owned(),
    }
}

fn pin_status_style(status: PinStatus) -> (Glyph, Color32, &'static str) {
    match status {
        PinStatus::Effective => (Glyph::Keep, GOOD_GREEN, "生效中"),
        PinStatus::NeedsReview => (Glyph::Pending, SAND, "待确认"),
        PinStatus::Inapplicable => (Glyph::Degrade, CORAL, "放不下"),
        PinStatus::Paused => (Glyph::Paused, SAND, "暂停"),
    }
}

fn draw_mini_curve(painter: &egui::Painter, rect: Rect, points: &[LocalPoint], color: Color32) {
    painter.rect_filled(rect, cr(3.0), WELL_BG);
    painter.rect_stroke(
        rect,
        cr(3.0),
        Stroke::new(1.0, BORDER_SUBTLE),
        StrokeKind::Inside,
    );
    if points.is_empty() {
        return;
    }
    let min_x = points.iter().map(|p| p.offset_tick).min().unwrap_or(0) as f32;
    let max_x = points.iter().map(|p| p.offset_tick).max().unwrap_or(1) as f32;
    let min_v = points.iter().map(|p| p.value_milli).min().unwrap_or(-500) as f32;
    let max_v = points.iter().map(|p| p.value_milli).max().unwrap_or(500) as f32;
    let dx = (max_x - min_x).max(1.0);
    let dv = (max_v - min_v).max(800.0);
    let zero_y = rect.bottom() - 7.0 - ((-min_v) / dv) * (rect.height() - 14.0);
    let zero_y = zero_y.clamp(rect.top() + 4.0, rect.bottom() - 4.0);
    painter.line_segment(
        [
            Pos2::new(rect.left() + 5.0, zero_y),
            Pos2::new(rect.right() - 5.0, zero_y),
        ],
        Stroke::new(1.0, GRID_BEAT),
    );
    let pts: Vec<Pos2> = points
        .iter()
        .map(|p| {
            let x = rect.left() + 6.0 + (p.offset_tick as f32 - min_x) / dx * (rect.width() - 12.0);
            let y =
                rect.bottom() - 7.0 - (p.value_milli as f32 - min_v) / dv * (rect.height() - 14.0);
            Pos2::new(x, y)
        })
        .collect();
    if pts.len() >= 2 {
        painter.add(Shape::line(pts.clone(), Stroke::new(2.0, color)));
    }
    for p in pts {
        painter.circle_filled(p, 2.3, color);
    }
}

fn draw_checkbox(ui: &mut egui::Ui, checked: bool, enabled: bool, tip: &str) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(22.0, 24.0), Sense::click());
    let box_rect = Rect::from_center_size(rect.center(), Vec2::splat(15.0));
    let fill = if !enabled {
        WELL_BG
    } else if checked {
        HUMAN_GOLD
    } else {
        WELL_BG
    };
    let stroke = if !enabled {
        Stroke::new(1.0, BORDER_SUBTLE)
    } else if checked {
        Stroke::new(1.0, HUMAN_GOLD)
    } else if resp.hovered() {
        Stroke::new(1.0, BORDER_CONTROL)
    } else {
        Stroke::new(1.0, Color32::from_rgb(120, 132, 155))
    };
    ui.painter().rect_filled(box_rect, cr(3.0), fill);
    ui.painter()
        .rect_stroke(box_rect, cr(3.0), stroke, StrokeKind::Inside);
    if checked && enabled {
        icons::draw_icon(
            ui.painter(),
            Rect::from_center_size(box_rect.center(), Vec2::splat(11.0)),
            Icon::Check,
            TEXT_ON_AMBER,
        );
    }
    let clicked = enabled && resp.clicked();
    let _ = resp.on_hover_text(tip);
    clicked
}

impl Editor {
    pub fn draw_inspector_panel(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let full = ui.available_rect_before_wrap();
        let header =
            Rect::from_min_max(full.left_top(), Pos2::new(full.right(), full.top() + 40.0));
        self.draw_inspector_tabs(ui, header);

        let plan_nonempty = self
            .receipt_plan
            .as_ref()
            .is_some_and(|p| !p.items.is_empty());
        let healed_undo_available = self.check_cache.as_ref().is_some_and(|c| c.track_passed)
            && self.last_repatch_done.is_some()
            && self
                .last_repatch_done
                .as_ref()
                .is_some_and(|l| l.cursor_after == self.session.history_pin());

        let footer_h = if self.inspector_tab == InspectorTab::Receipt && self.preview_node.is_none()
        {
            if plan_nonempty {
                let (selected_count, has_degrade) = self
                    .receipt_plan
                    .as_ref()
                    .map(|p| {
                        let sc = p
                            .items
                            .iter()
                            .filter(|i| {
                                i.action != RepatchAction::Degrade
                                    && !self.receipt_unchecked.contains(&i.old_patch_id)
                            })
                            .count();
                        let hd = p.items.iter().any(|i| i.action == RepatchAction::Degrade);
                        (sc, hd)
                    })
                    .unwrap_or((0, false));
                if selected_count > 0 {
                    if has_degrade { 126.0 } else { 96.0 }
                } else if has_degrade {
                    122.0
                } else {
                    52.0
                }
            } else if healed_undo_available {
                68.0
            } else {
                0.0
            }
        } else {
            0.0
        };

        let footer_rect = Rect::from_min_max(
            Pos2::new(full.left(), full.bottom() - footer_h),
            full.right_bottom(),
        );
        let body_rect = Rect::from_min_max(
            Pos2::new(full.left(), header.bottom()),
            Pos2::new(full.right(), footer_rect.top()),
        );

        let content_width = (body_rect.width() - 34.0).max(210.0);
        let mut body_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(body_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        body_ui.set_clip_rect(body_rect);
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("inspector_scroll")
            .auto_shrink([false, false]);
        if let Some(offset) = self.inspector_scroll_offset.take() {
            scroll = scroll.vertical_scroll_offset(offset);
        }
        scroll.show(&mut body_ui, |ui| {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                ui.vertical(|ui| {
                    ui.set_width(content_width);
                    if self.preview_node.is_some() {
                        self.draw_preview_snapshot_content(ui, ctx);
                    } else {
                        match self.inspector_tab {
                            InspectorTab::Props => self.draw_props_content(ui, ctx),
                            InspectorTab::Receipt => self.draw_receipt_content(ui, ctx),
                        }
                    }
                });
            });
            ui.add_space(10.0);
        });

        if footer_h > 0.0 {
            ui.painter().rect_filled(footer_rect, 0.0, PANEL_BG);
            ui.painter().line_segment(
                [footer_rect.left_top(), footer_rect.right_top()],
                Stroke::new(1.0, BORDER_SUBTLE),
            );
            let mut fui = ui.new_child(
                egui::UiBuilder::new().max_rect(footer_rect.shrink2(Vec2::new(12.0, 8.0))),
            );
            fui.vertical(|ui| {
                ui.set_width(footer_rect.width() - 24.0);
                self.draw_receipt_footer(ui, ctx, healed_undo_available);
            });
        }
    }

    fn draw_preview_snapshot_content(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some((pin, snap)) = self.preview_node.clone() else {
            return;
        };
        let nodes = self.session.history_nodes();
        let label = nodes
            .iter()
            .find(|n| n.pin == pin)
            .and_then(|n| n.label.clone());
        well_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(rich_semi("只读历史快照 · 工程未改动", 13.0, SKY));
            ui.add_space(4.0);
            ui.label(rich(
                format!("版本内容：{}", history_label_zh(label.as_deref())),
                12.0,
                TEXT_PRIMARY,
            ));
            let host = self.pin_host();
            if let Ok(check) = self.session.inspect_pins_at(pin, &self.track, &host) {
                ui.add_space(2.0);
                ui.label(rich(
                    format!(
                        "手调状态{} · 生效 {} / {} 笔",
                        if check.track_passed {
                            "全部通过"
                        } else {
                            "部分待确认"
                        },
                        check.effective_count(),
                        check.pins.len()
                    ),
                    11.5,
                    if check.track_passed { GOOD_GREEN } else { SAND },
                ));
            }
        });

        ui.add_space(10.0);
        if let Some(tr) = snap.track(&self.track) {
            ui.label(rich(
                format!(
                    "{} · 当时有 {} 个音符",
                    track_display_name(&self.track),
                    tr.notes.len()
                ),
                12.5,
                TEXT_PRIMARY,
            ));
            ui.add_space(4.0);
            well_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                let tpqn = snap.timeline.tpqn.max(1) as f64;
                for n in tr.notes.iter().take(10) {
                    ui.horizontal(|ui| {
                        let lyric = if n.content.melisma_flag {
                            "–".to_owned()
                        } else {
                            n.content.lyric.clone().unwrap_or_else(|| "—".to_owned())
                        };
                        let lyric_w = 34.0f32;
                        ui.allocate_ui(Vec2::new(lyric_w, 18.0), |ui| {
                            ui.label(rich(lyric, 12.5, TEXT_PRIMARY));
                        });
                        let beats = (n.end_tick - n.start_tick) as f64 / tpqn;
                        ui.label(rich_mono(
                            format!("{:<4} {:>4.1} 拍", note_name(n.content.pitch), beats),
                            11.0,
                            TEXT_SECONDARY,
                        ));
                    });
                }
            });
        }

        ui.add_space(10.0);
        ui.label(rich("同一乐句 A/B 对比试听：", 12.0, TEXT_PRIMARY));
        ui.add_space(4.0);
        if button_styled(ui, "A · 听当前工程", false, true, false).clicked() {
            self.audition_mode_at(AuditionMode::CurrentProjectNow, 0, ctx);
        }
        ui.add_space(4.0);
        if button_styled(ui, "B · 听预览快照", false, true, false).clicked() {
            self.audition_mode_at(AuditionMode::CurrentPins, 0, ctx);
        }
        ui.add_space(6.0);
        ui.add(
            egui::Label::new(rich(
                "先点 A 再点 B 对比；Esc 或上方按钮退出预览（只读不改工程）。",
                11.5,
                TEXT_MUTED,
            ))
            .wrap(),
        );
    }

    fn draw_inspector_tabs(&mut self, ui: &mut egui::Ui, rect: Rect) {
        if self.preview_node.is_some() {
            ui.painter().rect_filled(rect, 0.0, PANEL_BG);
            ui.painter().line_segment(
                [rect.left_bottom(), rect.right_bottom()],
                Stroke::new(1.0, BORDER_SUBTLE),
            );
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                "历史快照预览",
                semi_font(13.0),
                SKY,
            );
            ui.painter().line_segment(
                [
                    Pos2::new(rect.left() + 12.0, rect.bottom() - 1.0),
                    Pos2::new(rect.right() - 12.0, rect.bottom() - 1.0),
                ],
                Stroke::new(2.0, SKY),
            );
            return;
        }
        ui.painter().rect_filled(rect, 0.0, PANEL_BG);
        ui.painter().line_segment(
            [
                Pos2::new(rect.left(), rect.bottom() - 0.5),
                Pos2::new(rect.right(), rect.bottom() - 0.5),
            ],
            Stroke::new(1.0, BORDER_SUBTLE),
        );
        let non_effective = self
            .check_cache
            .as_ref()
            .map(|c| {
                c.pins
                    .iter()
                    .filter(|p| {
                        matches!(p.status, PinStatus::NeedsReview | PinStatus::Inapplicable)
                    })
                    .count()
            })
            .unwrap_or(0);

        let tab_w = (rect.width() / 2.0).floor();
        for (i, (tab, title)) in [
            (InspectorTab::Props, "音符属性".to_owned()),
            (InspectorTab::Receipt, "手调对账".to_owned()),
        ]
        .into_iter()
        .enumerate()
        {
            let r = Rect::from_min_size(
                Pos2::new(rect.left() + tab_w * i as f32, rect.top()),
                Vec2::new(tab_w, rect.height()),
            );
            let active = self.inspector_tab == tab;
            let resp = ui.interact(r, ui.id().with(("inspector_tab", i)), Sense::click());
            if resp.clicked() {
                self.inspector_tab = tab;
            }
            ui.painter().text(
                r.center()
                    + Vec2::new(
                        if tab == InspectorTab::Receipt && non_effective > 0 {
                            -10.0
                        } else {
                            0.0
                        },
                        0.0,
                    ),
                Align2::CENTER_CENTER,
                title,
                if active {
                    semi_font(12.5)
                } else {
                    sans_font(12.5)
                },
                if active { TEXT_PRIMARY } else { TEXT_SECONDARY },
            );
            if tab == InspectorTab::Receipt && non_effective > 0 {
                let badge = Rect::from_center_size(
                    r.center() + Vec2::new(36.0, 0.0),
                    Vec2::new(20.0, 17.0),
                );
                ui.painter().rect_filled(badge, cr(8.0), CORAL_BG);
                ui.painter().rect_stroke(
                    badge,
                    cr(8.0),
                    Stroke::new(1.0, CORAL.gamma_multiply(0.7)),
                    StrokeKind::Inside,
                );
                text_center(
                    ui.painter(),
                    badge,
                    &non_effective.to_string(),
                    mono_font(10.0),
                    CORAL,
                );
            }
            if active {
                ui.painter().line_segment(
                    [
                        Pos2::new(r.left() + 12.0, r.bottom() - 1.0),
                        Pos2::new(r.right() - 12.0, r.bottom() - 1.0),
                    ],
                    Stroke::new(2.0, HUMAN_GOLD),
                );
            }
        }
    }

    fn draw_props_content(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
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

        let current_track = self.track.clone();
        let draft_valid = self.draft.as_ref().is_some_and(|d| {
            self.session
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
                let snap = self.session.snapshot();
                let end_max = snap
                    .track(&current_track)
                    .map(|t| t.notes.iter().map(|n| n.end_tick).max().unwrap_or(0))
                    .unwrap_or(0);
                let start = (end_max / self.snap) * self.snap;
                let id = self
                    .session
                    .next_available_note_id(&current_track, "note")
                    .unwrap_or_else(|_| format!("note_{}", self.session.history_pin().value()));
                let mut note = parhelion_app::NewNote::new(&id, start, start + 480, 64);
                note.content.lyric = Some("啦".to_owned());
                let res = self
                    .session
                    .insert_note(self.displayed_pin, &current_track, note);
                if res.is_ok() {
                    self.select_single_on(&current_track, &id);
                }
                self.report_edit(res, "已在乐句末尾插入音符", ctx);
            }
            return;
        }

        let mut draft = self.draft.clone().unwrap();
        let note_view = self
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
                ui.label(rich(
                    format!("音符 ID · {}", draft.note_id),
                    10.5,
                    TEXT_MUTED,
                ));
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
                    note_name(draft.pitch),
                    mono_font(13.5),
                    HUMAN_GOLD,
                );
                ui.painter().text(
                    badge.center() + Vec2::new(0.0, 9.0),
                    Align2::CENTER_CENTER,
                    format!("MIDI {}", draft.pitch),
                    mono_font(9.5),
                    TEXT_MUTED,
                );
            });
        });

        // 该音符手调状态胶囊
        let note_pins: Vec<PinView> = self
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
                    let text = format!("{} · {status_label}", pin.kind.label());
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
                        self.inspector_tab = InspectorTab::Receipt;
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
                self.draft = self.make_draft(&draft.track_id, &draft.note_id);
                self.draft_error = None;
                return;
            }
            ui.add_space(6.0);
        }

        if let Some(err) = &self.draft_error {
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
        if lyric_resp.lost_focus()
            && ui.input(|i| i.key_pressed(egui::Key::Enter))
            && !ime_now
            && !self.ime_composing
            && draft.note_dirty()
            && !is_stale
        {
            self.draft = Some(draft.clone());
            self.apply_note_draft(false, ctx);
            return;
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
                let label = if self.phoneme_ipa_mode {
                    token.ipa_label()
                } else {
                    token.pinyin_label()
                };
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
                    if self.phoneme_ipa_mode {
                        "IPA → 拼音"
                    } else {
                        "拼音 → IPA"
                    },
                    true,
                )
                .clicked()
                {
                    self.phoneme_ipa_mode = !self.phoneme_ipa_mode;
                }
            });
        });
        ui.add(
            egui::TextEdit::singleline(&mut draft.explicit_text)
                .font(mono_font(11.5))
                .hint_text(rich(
                    "留空按词典发音；也可填 IPA：tʂʰ uɑ ŋ",
                    10.5,
                    TEXT_MUTED,
                ))
                .desired_width(ui.available_width()),
        );

        // 多音字读音快捷切换只对「长」字显示：避免在「云」上误点按钮把歌词改写成「长」。
        if draft.lyric.trim() == "长" {
            ui.add_space(3.0);
            ui.label(rich(
                "多音字「长」对照：弯音不动、时长待确认",
                11.0,
                TEXT_MUTED,
            ));
            ui.horizontal(|ui| {
                if small_button(ui, "读 cháng（长短）", true).clicked() {
                    self.draft = Some(draft.clone());
                    self.apply_pronunciation("chang2", ctx);
                    return;
                }
                if small_button(ui, "读 zhǎng（生长）", true).clicked() {
                    self.draft = Some(draft.clone());
                    self.apply_pronunciation("zhang3", ctx);
                }
            });
        }

        section_divider(ui);
        ui.label(rich_semi("音高与时值", 12.5, TEXT_PRIMARY));
        ui.horizontal(|ui| {
            ui.label(rich("MIDI 音高", 11.5, TEXT_SECONDARY));
            ui.add(
                egui::DragValue::new(&mut draft.pitch)
                    .range(36..=96)
                    .speed(0.3),
            );
            ui.label(rich_mono(note_name(draft.pitch), 12.5, HUMAN_GOLD));
            if small_button(ui, "-1", true).clicked() {
                draft.pitch = (draft.pitch - 1).max(36);
            }
            if small_button(ui, "+1", true).clicked() {
                draft.pitch = (draft.pitch + 1).min(96);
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
                    let res = self.session.retime_notes(
                        self.displayed_pin,
                        vec![parhelion_app::NoteRetime::new(
                            draft.track_id.clone(),
                            draft.note_id.clone(),
                            s as u64,
                            e as u64,
                            draft.pitch,
                        )],
                    );
                    self.report_edit(res, "已修改音符时值（1 步记录）", ctx);
                    self.draft = self.make_draft(&draft.track_id, &draft.note_id);
                    return;
                }
            }
        });

        ui.horizontal(|ui| {
            ui.checkbox(
                &mut draft.melisma,
                rich("连音延续（只唱韵母）", 11.5, TEXT_SECONDARY),
            )
            .on_hover_text("连音延续音符只唱韵母、不重复声母；合并回非连音字后可恢复声母");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let can_apply = draft.note_dirty() && !is_stale && self.preview_node.is_none();
                if button_styled(ui, "应用修改", false, can_apply, can_apply).clicked() {
                    self.draft = Some(draft.clone());
                    self.apply_note_draft(false, ctx);
                    return;
                }
                ui.label(rich(
                    if draft.note_dirty() {
                        "1 步撤销"
                    } else {
                        "未修改"
                    },
                    10.5,
                    TEXT_MUTED,
                ));
            });
        });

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
            well_frame().show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (_, color, _) = pin_status_style(pin.status);
                    ui.vertical(|ui| {
                        let pin_lyric = self
                            .display_snapshot()
                            .note(&self.track, &pin.note_id)
                            .and_then(|n| n.content.lyric.clone())
                            .unwrap_or_else(|| "手调".to_owned());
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
                                let res = self.session.discard_pins(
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
            });
            ui.add_space(2.0);
        }

        ui.add_space(4.0);
        ui.label(rich_semi("音素时长编辑", 12.5, TEXT_PRIMARY));
        let dur_tok_label = preview_tokens
            .get(draft.duration_index as usize)
            .map(|t| {
                let role = match t.role {
                    phonetics::SegmentRole::Onset => "前发声声母",
                    phonetics::SegmentRole::Nucleus => "韵母",
                    phonetics::SegmentRole::Coda => "韵尾",
                };
                let lbl = if self.phoneme_ipa_mode {
                    t.ipa_label()
                } else {
                    t.pinyin_label()
                };
                format!("{} · {}", role, lbl)
            })
            .unwrap_or_else(|| format!("第 {} 个音素", draft.duration_index));
        ui.horizontal(|ui| {
            ui.label(rich(dur_tok_label, 11.5, TEXT_MUTED));
            if small_button(ui, "换音素", preview_tokens.len() > 1).clicked() {
                let n = preview_tokens.len().max(1) as u64;
                draft.duration_index = (draft.duration_index + 1) % n;
            }
        });
        if preview_tokens
            .get(draft.duration_index as usize)
            .is_some_and(|t| t.role == phonetics::SegmentRole::Onset)
        {
            ui.add(
                egui::Label::new(rich("前发声拖左缘只改提前量，主韵起点不动。", 11.0, SKY)).wrap(),
            );
            // 让下方 tick 输入行在 1080p 视口折叠线以下留足间距，影片静态帧不露出半截按钮边。
            ui.add_space(8.0);
        }
        ui.horizontal(|ui| {
            ui.add(
                egui::DragValue::new(&mut draft.duration_value)
                    .range(12..=360)
                    .speed(1.0)
                    .suffix(" tick"),
            );
            let ms = draft.duration_value as f64 * tick_ms_at(self.project_bpm());
            ui.label(rich(format!("≈ {ms:.0} ms"), 11.5, HUMAN_GOLD));
            let enabled = draft.duration_dirty() && draft.opened_pin == self.displayed_pin;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if small_button(ui, "应用时长", enabled).clicked() {
                    self.draft = Some(draft.clone());
                    self.apply_duration_draft(ctx);
                }
            });
        });

        section_divider(ui);
        ui.horizontal(|ui| {
            if small_button(ui, "拆分 (S)", true).clicked() {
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

        if self.developer_mode {
            section_divider(ui);
            self.draw_developer_block(ui, &note_view);
            ui.add_space(16.0);
        }

        self.draft = Some(draft);
    }

    fn draw_developer_block(&self, ui: &mut egui::Ui, note: &NoteView) {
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
                format!("#{}", self.session.history_pin().value()),
                TEXT_SECONDARY,
            );
            kv(
                ui,
                "最新历史序号",
                format!("#{}", self.session.tip_pin().value()),
                TEXT_SECONDARY,
            );
            kv(
                ui,
                "历史版本数",
                format!("{} 个", self.session.history_nodes().len()),
                TEXT_SECONDARY,
            );
            kv(ui, "音符 ID", note.id.clone(), TEXT_SECONDARY);
            kv(
                ui,
                "音符区间",
                format!("{}–{} tick", note.start_tick, note.end_tick),
                TEXT_SECONDARY,
            );
            if let Some(check) = &self.check_cache {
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

    fn draw_receipt_content(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let check = self.check_cache.clone().unwrap_or_default();
        let plan = self.receipt_plan.clone();
        if let Some(plan) = plan.filter(|p| !p.items.is_empty()) {
            well_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    draw_glyph(
                        ui.painter(),
                        Pos2::new(ui.cursor().left() + 8.0, ui.cursor().center().y + 2.0),
                        5.0,
                        Glyph::Pending,
                        SAND,
                    );
                    ui.add_space(20.0);
                    ui.label(rich_semi(
                        format!("{} 笔手调等待确认", plan.items.len()),
                        15.0,
                        TEXT_PRIMARY,
                    ));
                });
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(rich(
                        "原手调完整保留；待确认项暂停发声，其余照常唱。",
                        12.0,
                        TEXT_SECONDARY,
                    ))
                    .wrap(),
                );
                ui.add_space(4.0);
                ui.label(rich(
                    format!(
                        "当前生效 {} / {} 笔手调",
                        check.effective_count(),
                        check.pins.len()
                    ),
                    12.0,
                    TEXT_PRIMARY,
                ));
                ui.add_space(4.0);
                let has_checkable = plan
                    .items
                    .iter()
                    .any(|i| i.action != RepatchAction::Degrade);
                let has_deg = plan
                    .items
                    .iter()
                    .any(|i| i.action == RepatchAction::Degrade);
                let tip = if !has_checkable {
                    "超范围项无勾选，点下方主按钮收进即可。"
                } else if has_deg {
                    "上方勾选后一起确认；超范围项点下方收进。"
                } else {
                    "勾选的项一起确认；未勾选不动，可撤销。"
                };
                ui.add(egui::Label::new(rich(tip, 11.5, SAND)).wrap());
            });

            ui.add_space(8.0);
            for (idx, item) in plan.items.iter().enumerate() {
                self.draw_receipt_item(ui, ctx, idx, item);
                ui.add_space(6.0);
            }

            if let Some(run) = &self.last_degraded_run {
                let box_frame = egui::Frame::new()
                    .fill(Color32::from_rgb(24, 36, 50))
                    .stroke(Stroke::new(1.0, SKY.gamma_multiply(0.65)))
                    .corner_radius(cr(6.0))
                    .inner_margin(egui::Margin::symmetric(11, 9));
                box_frame.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(rich_semi("已验证：不缩放就放不下", 12.5, SKY));
                    ui.add_space(2.0);
                    ui.add(
                        egui::Label::new(rich(
                            "乐谱与手调数据都没改动，原手调完整保留。",
                            11.5,
                            TEXT_PRIMARY,
                        ))
                        .wrap(),
                    );
                    ui.label(rich_mono(
                        format!(
                            "历史版本数 {} → {}（未变）",
                            run.node_count_before, run.node_count_after
                        ),
                        10.5,
                        TEXT_MUTED,
                    ));
                    if self.developer_mode {
                        ui.label(rich_mono(
                            format!(
                                "before={} after={} nodes {}→{}",
                                run.history_pin_before.value(),
                                run.history_pin_after.value(),
                                run.node_count_before,
                                run.node_count_after
                            ),
                            10.0,
                            TEXT_MUTED,
                        ));
                    }
                });
            }
            return;
        }

        if check.track_passed && !check.pins.is_empty() {
            let ok_frame = egui::Frame::new()
                .fill(Color32::from_rgb(24, 40, 38))
                .stroke(Stroke::new(1.0, GOOD_GREEN.gamma_multiply(0.55)))
                .corner_radius(cr(6.0))
                .inner_margin(egui::Margin::symmetric(12, 11));
            ok_frame.show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    draw_glyph(
                        ui.painter(),
                        Pos2::new(ui.cursor().left() + 8.0, ui.cursor().center().y + 2.0),
                        4.5,
                        Glyph::Keep,
                        GOOD_GREEN,
                    );
                    ui.add_space(20.0);
                    ui.label(rich_semi("全部手调已生效", 14.5, TEXT_PRIMARY));
                });
                ui.add_space(5.0);
                ui.add(
                    egui::Label::new(rich(
                        format!(
                            "{} 笔手调全部通过检查、参与试听。位置与参数见下方卡片。",
                            check.pins.len()
                        ),
                        12.0,
                        TEXT_SECONDARY,
                    ))
                    .wrap(),
                );
                if let Some(last) = self
                    .last_repatch_done
                    .as_ref()
                    .filter(|l| l.cursor_after == self.session.history_pin())
                {
                    ui.add_space(4.0);
                    ui.add(
                        egui::Label::new(rich(
                            format!(
                                "刚刚经勾选确认应用 {} 笔（含改挂项），记入 1 条历史、可整组撤销。",
                                last.applied_count
                            ),
                            11.5,
                            GOOD_GREEN,
                        ))
                        .wrap(),
                    );
                }
            });

            ui.add_space(8.0);
            well_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(rich_semi("A/B 对比试听（同一乐句）", 12.5, TEXT_PRIMARY));
                ui.add_space(5.0);
                let has_ref = self.conflict_reference.is_some();
                if button_styled(ui, "A · 调整前（手调暂停）", false, has_ref, false)
                    .on_hover_text(if has_ref {
                        "播放刚才手调暂停时的状态"
                    } else {
                        "本次尚未捕获到暂停参照"
                    })
                    .clicked()
                {
                    self.audition_mode_at(AuditionMode::ConflictReference, 0, ctx);
                }
                ui.add_space(4.0);
                if button_styled(ui, "B · 现在（手调生效）", false, true, false)
                    .on_hover_text("播放当前全部生效手调的状态")
                    .clicked()
                {
                    self.audition_mode_at(AuditionMode::CurrentPins, 0, ctx);
                }
                ui.add_space(4.0);
                if button_styled(ui, "试听纯基底（无手调）", false, true, false).clicked()
                {
                    self.audition_mode_at(AuditionMode::BaseOnly, 0, ctx);
                }
                if !has_ref {
                    ui.label(rich(
                        "未捕获到调整前音频，可先撤销一次听暂停态。",
                        10.5,
                        TEXT_MUTED,
                    ));
                }
            });

            ui.add_space(10.0);
            ui.label(rich_semi("生效中的手调", 13.0, TEXT_PRIMARY));
            ui.add_space(4.0);
            for pin in &check.pins {
                self.draw_effective_pin_row(ui, pin);
                ui.add_space(6.0);
            }
            if self.developer_mode {
                let fallback_note = NoteView {
                    id: String::new(),
                    start_tick: 0,
                    end_tick: 0,
                    content: parhelion_app::NoteContent::new(60),
                };
                let target = self.selected.first().and_then(|id| {
                    self.session
                        .snapshot()
                        .note(&self.track.clone(), id)
                        .cloned()
                });
                self.draw_developer_block(ui, target.as_ref().unwrap_or(&fallback_note));
            }
            return;
        }

        well_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let (rect, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 64.0), Sense::hover());
            let c = rect.center();
            ui.painter().circle_stroke(
                c + Vec2::new(-10.0, 0.0),
                10.0,
                Stroke::new(1.4, BORDER_CONTROL),
            );
            ui.painter()
                .circle_filled(c + Vec2::new(14.0, -4.0), 6.5, HUMAN_GOLD);
            ui.vertical_centered(|ui| {
                ui.label(rich_semi("这条轨道还没有手调", 13.0, TEXT_PRIMARY));
            });
        });
        ui.add_space(8.0);
        ui.add(egui::Label::new(rich(
            "机器先把歌唱出来，你负责改到心动。每一道手调都会记住自己绑在哪个音、哪个字音上；乐谱变了，它会告诉你哪笔跟得上、哪笔需要确认、哪笔放不下。",
            12.5,
            TEXT_SECONDARY,
        )).wrap());
        ui.add_space(10.0);
        if button_styled(
            ui,
            "给选中音符写「尾音上挑」",
            false,
            self.selected.len() == 1,
            true,
        )
        .clicked()
        {
            self.apply_pitch_preset("lift", ctx);
        }
        ui.add_space(4.0);
        if small_button(ui, "开启开发者诊断信息", true).clicked() {
            self.developer_mode = !self.developer_mode;
        }
    }

    fn draw_receipt_item(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        idx: usize,
        item: &RepatchItemView,
    ) {
        let (accent, glyph, plan_label) = match item.action {
            RepatchAction::Keep => (SKY, Glyph::Keep, "方案：保留局部参数"),
            RepatchAction::Redirect => (AMBER_ORANGE, Glyph::Redirect, "方案：重新挂到目标位置"),
            RepatchAction::Degrade => (CORAL, Glyph::Degrade, "方案：暂不生效，原样保留"),
        };
        let bg = if item.action == RepatchAction::Degrade {
            CORAL_BG
        } else {
            WELL_BG
        };
        let bpm = self.project_bpm();
        let check = self.check_cache.clone().unwrap_or_default();
        let pin_view = check.pin(&item.old_patch_id).cloned();
        let frame = egui::Frame::new()
            .fill(bg)
            .stroke(Stroke::new(
                1.0,
                if item.action == RepatchAction::Degrade {
                    CORAL.gamma_multiply(0.55)
                } else {
                    BORDER_SUBTLE
                },
            ))
            .corner_radius(cr(6.0))
            .inner_margin(egui::Margin::symmetric(10, 8));

        let mut toggle_clicked = false;
        let mut start_explain = false;
        let mut target_note_id = item.note_id.clone();
        let shown = frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            let target_lyric = self
                .session
                .snapshot()
                .note(&self.track, &item.note_id)
                .and_then(|n| n.content.lyric.clone())
                .unwrap_or_else(|| "目标音符".to_owned());

            // 第一行：勾选框 + 手调类型与归属音符
            ui.horizontal(|ui| {
                let checked = !self.receipt_unchecked.contains(&item.old_patch_id);
                if item.action != RepatchAction::Degrade {
                    let cb_rect = Rect::from_min_size(ui.cursor().min, Vec2::new(22.0, 24.0));
                    self.ui_hit_rects.insert(format!("receipt_check_{idx}"), cb_rect);
                    toggle_clicked = draw_checkbox(
                        ui,
                        checked,
                        true,
                        "勾选后包含在本次恢复调整中（多笔一次写入，可整组撤销）",
                    );
                } else {
                    ui.allocate_exact_size(Vec2::new(22.0, 20.0), Sense::hover());
                }
                ui.label(rich_semi(
                    format!("{} · 「{target_lyric}」", item.kind.label()),
                    13.0,
                    TEXT_PRIMARY,
                ));
            });
            // 第二行：左方案（蓝/橙/红几何图标+文字），右当前状态胶囊（几何图标+状态字），一眼区分「方案 vs 现状」。
            let cur_status = pin_view.as_ref().map(|p| p.status).unwrap_or(PinStatus::NeedsReview);
            let (sglyph, scol, _slbl) = pin_status_style(cur_status);
            let full_stext = match cur_status {
                PinStatus::Effective => "生效中 · 参与试听",
                PinStatus::NeedsReview => "待确认 · 暂停发声",
                PinStatus::Inapplicable => "超范围 · 暂停发声",
                PinStatus::Paused => "随整轨暂停",
            };
            ui.horizontal(|ui| {
                let (gr, _) = ui.allocate_exact_size(Vec2::new(18.0, 20.0), Sense::hover());
                draw_glyph(ui.painter(), gr.center(), 3.8, glyph, accent);
                ui.label(rich(plan_label, 11.5, accent));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let tw = ui.painter().layout_no_wrap(full_stext.to_owned(), sans_font(10.0), scol).size().x;
                    let (r, _) = ui.allocate_exact_size(Vec2::new(tw + 25.0, 20.0), Sense::hover());
                    ui.painter().rect_filled(r, cr(10.0), scol.gamma_multiply(0.14));
                    ui.painter().rect_stroke(r, cr(10.0), Stroke::new(1.0, scol.gamma_multiply(0.6)), StrokeKind::Inside);
                    draw_glyph(ui.painter(), Pos2::new(r.left() + 9.5, r.center().y), 2.7, sglyph, scol);
                    ui.painter().text(Pos2::new(r.left() + 17.5, r.center().y), Align2::LEFT_CENTER, full_stext, sans_font(10.0), scol);
                });
            });

            if let Some(pv) = &pin_view
                && !pv.reasons.is_empty()
            {
                let why = pv
                    .reasons
                    .iter()
                    .map(|r| reason_short_zh(r, bpm))
                    .collect::<Vec<_>>()
                    .join("；");
                ui.add(egui::Label::new(rich(format!("原因：{why}"), 11.0, TEXT_SECONDARY)).wrap());
            }

            if self.developer_mode {
                ui.label(rich_mono(
                    format!("patch {}… · {}", short_id(&item.old_patch_id), item.note_id),
                    9.5,
                    TEXT_MUTED,
                ));
            }

            ui.add_space(3.0);

            match item.action {
                RepatchAction::Keep => {
                    if !item.points.is_empty() {
                        let (line_pos, line_val) = points_summary_lines(&item.points);
                        ui.horizontal(|ui| {
                            let (rect, _) = ui.allocate_exact_size(Vec2::new(88.0, 42.0), Sense::hover());
                            draw_mini_curve(ui.painter(), rect, &item.points, HUMAN_GOLD);
                            ui.add_space(8.0);
                            ui.vertical(|ui| {
                                ui.label(rich(line_pos, 11.5, TEXT_PRIMARY));
                                ui.label(rich(line_val, 11.5, HUMAN_GOLD));
                            });
                        });
                        ui.add_space(2.0);
                        ui.add(egui::Label::new(rich(
                            "半音偏移数值不变，随字首位置对齐。",
                            11.5,
                            TEXT_SECONDARY,
                        )).wrap());
                    } else {
                        let info = item.duration_after.as_ref().or(item.duration_before.as_ref());
                        if let Some(d) = info {
                            let tok_label = self
                                .phoneme_cache
                                .get(&item.note_id)
                                .and_then(|ts| ts.get(d.index as usize))
                                .map(|t| {
                                    if self.phoneme_ipa_mode {
                                        t.ipa_label()
                                    } else {
                                        t.pinyin_label()
                                    }
                                })
                                .unwrap_or_else(|| format!("#{}", d.index));
                            let ms = d.duration_tick as f64 * tick_ms_at(bpm);
                            ui.label(rich(
                                format!("音素 {tok_label} 目标 {ms:.0} ms 不变，确认后恢复发声。"),
                                12.0,
                                TEXT_PRIMARY,
                            ));
                        }
                    }
                }
                RepatchAction::Redirect => {
                    if let (Some(b), Some(a)) = (&item.duration_before, &item.duration_after) {
                        // after 音素：从当前合并后音符的真实 token 表取 a.index
                        let tokens_after = self
                            .phoneme_cache
                            .get(&item.note_id)
                            .cloned()
                            .unwrap_or_default();
                        let (after_label, after_role) = tokens_after
                            .get(a.index as usize)
                            .map(|t| {
                                let role = match t.role {
                                    phonetics::SegmentRole::Onset => "声母",
                                    phonetics::SegmentRole::Nucleus => "韵母",
                                    phonetics::SegmentRole::Coda => "韵尾",
                                };
                                let lbl = if self.phoneme_ipa_mode { t.ipa_label() } else { t.pinyin_label() };
                                (lbl, role)
                            })
                            .unwrap_or_else(|| (format!("#{}", a.index), "音素"));

                        // before 音素：从合并前按 member 缓存的音素表取 b.index（真实拆分前快照）
                        let (before_desc, before_label, before_role) = self
                            .member_labels_before
                            .get(&b.member)
                            .map(|(desc, toks)| {
                                let d = if desc.starts_with("右半") { "右半".to_owned() } else { desc.clone() };
                                toks.get(b.index as usize)
                                    .map(|(ipa, py, r)| {
                                        let lbl = if self.phoneme_ipa_mode { ipa.clone() } else { py.clone() };
                                        (d.clone(), lbl, r.clone())
                                    })
                                    .unwrap_or_else(|| (d, format!("#{}", b.index), "音素".to_owned()))
                            })
                            .unwrap_or_else(|| {
                                (format!("成员 {}", b.member), format!("#{}", b.index), "音素".to_owned())
                            });

                        let ms = b.duration_tick as f64 * tick_ms_at(bpm);
                        ui.label(rich(
                            format!("{before_role} {before_label}  →  {after_role} {after_label}"),
                            14.0,
                            TEXT_PRIMARY,
                        ));
                        if self.redirect_cross_role(item) {
                            ui.add(egui::Label::new(rich(
                                format!("改挂后作用于{after_role} {after_label}，不再是{before_role}调法，听感不同。"),
                                11.5,
                                AMBER_ORANGE,
                            )).wrap());
                        } else if before_role != after_role {
                            ui.add(egui::Label::new(rich(
                                format!("作用音素改变（{before_role}→{after_role}）；时长参数 {ms:.0} ms 不变。"),
                                11.5,
                                AMBER_ORANGE,
                            )).wrap());
                        } else {
                            ui.label(rich(
                                format!("音素角色不变（{after_role}），时长保持 {ms:.0} ms 不变。"),
                                11.5,
                                TEXT_SECONDARY,
                            ));
                        }

                        // 左右槽位图：左 = 合并前归属，右 = 合回后归属；箭头左→右，动画 dot 也左→右移动并同步渐隐。
                        let (rect, _) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 56.0),
                            Sense::hover(),
                        );
                        ui.painter().rect_filled(rect, cr(5.0), PANEL_BG);
                        let gap_w = 42.0f32;
                        let box_w = ((rect.width() - gap_w - 20.0) * 0.5).max(48.0);
                        let slot_l = Rect::from_min_size(
                            Pos2::new(rect.left() + 10.0, rect.top() + 19.0),
                            Vec2::new(box_w, 28.0),
                        );
                        let slot_r = Rect::from_min_size(
                            Pos2::new(rect.right() - box_w - 10.0, rect.top() + 19.0),
                            Vec2::new(box_w, 28.0),
                        );
                        ui.painter().with_clip_rect(Rect::from_min_max(
                            Pos2::new(rect.left() + 2.0, rect.top()),
                            Pos2::new(slot_l.right() + 2.0, rect.top() + 20.0),
                        )).text(
                            Pos2::new(slot_l.center().x, rect.top() + 8.5),
                            Align2::CENTER_CENTER,
                            format!("合并前 · {before_desc}"),
                            sans_font(10.0),
                            TEXT_MUTED,
                        );
                        ui.painter().text(
                            Pos2::new(slot_r.center().x, rect.top() + 8.5),
                            Align2::CENTER_CENTER,
                            format!("合回后「{target_lyric}」"),
                            sans_font(10.0),
                            TEXT_MUTED,
                        );
                        let l_text = format!("{before_role} {before_label}");
                        let r_text = format!("{after_role} {after_label}");
                        for (sr, txt, hot) in [(slot_l, l_text, false), (slot_r, r_text, true)] {
                            ui.painter().rect_filled(
                                sr,
                                cr(4.0),
                                if hot { Color32::from_rgb(48, 38, 24) } else { WELL_BG },
                            );
                            ui.painter().rect_stroke(
                                sr,
                                cr(4.0),
                                Stroke::new(1.1, if hot { AMBER_ORANGE.gamma_multiply(0.85) } else { BORDER_CONTROL.gamma_multiply(0.8) }),
                                StrokeKind::Inside,
                            );
                            ui.painter().with_clip_rect(sr.shrink(2.0)).text(
                                sr.center(),
                                Align2::CENTER_CENTER,
                                txt,
                                sans_font(11.0),
                                if hot { TEXT_PRIMARY } else { TEXT_SECONDARY },
                            );
                        }

                        // 常驻方向箭头（静态也指明左→右）
                        let ax0 = slot_l.right() + 4.0;
                        let ax1 = slot_r.left() - 4.0;
                        let ay = slot_l.center().y;
                        ui.painter().line_segment(
                            [Pos2::new(ax0, ay), Pos2::new(ax1, ay)],
                            Stroke::new(1.2, BORDER_CONTROL),
                        );
                        ui.painter().add(Shape::convex_polygon(
                            vec![
                                Pos2::new(ax1 + 1.5, ay),
                                Pos2::new(ax1 - 3.0, ay - 2.8),
                                Pos2::new(ax1 - 3.0, ay + 2.8),
                            ],
                            BORDER_CONTROL,
                            Stroke::NONE,
                        ));

                        // 解释动画：同一生命周期 alpha 渐隐，绝不在绘制中途清状态跳没
                        if let Some(anim) = self.explain_anim.as_ref().filter(|a| a.item_index == idx) {
                            let (progress, alpha) = crate::explain_phase(now_elapsed(self, ctx, anim.started_at));
                            if alpha > 0.005 {
                                let from_c = Pos2::new(ax0, ay);
                                let to_c = Pos2::new(ax1, ay);
                                let eased = progress;
                                let mut arc_pts = Vec::new();
                                let steps = ((eased * 20.0).round() as usize).max(1);
                                for k in 0..=steps {
                                    let u = eased * (k as f32 / steps as f32);
                                    arc_pts.push(Pos2::new(
                                        from_c.x + (to_c.x - from_c.x) * u,
                                        ay - (4.0 * u * (1.0 - u)) * 14.0,
                                    ));
                                }
                                ui.painter().add(Shape::line(
                                    arc_pts,
                                    Stroke::new(2.0, HUMAN_GOLD.gamma_multiply(alpha * 0.9)),
                                ));
                                let pos = Pos2::new(
                                    from_c.x + (to_c.x - from_c.x) * eased,
                                    ay - (4.0 * eased * (1.0 - eased)) * 14.0,
                                );
                                ui.painter().circle_filled(pos, 7.5, Color32::from_rgba_unmultiplied(255, 217, 112, (60.0 * alpha) as u8));
                                ui.painter().circle_filled(pos, 4.5, HUMAN_GOLD.gamma_multiply(alpha));
                            }
                        }

                        ui.add_space(2.0);
                        ui.add(egui::Label::new(rich(
                            if self.redirect_cross_role(item) {
                                "内核按音素序号给方案；跨角色改挂由你勾选决定。"
                            } else {
                                "参数数值不变，只调整引用的位置。"
                            },
                            11.0,
                            TEXT_SECONDARY,
                        )).wrap());
                        ui.add_space(3.0);
                        let rex = small_button(ui, "演示移动过程", true);
                        self.ui_hit_rects.insert(format!("explain_{idx}"), rex.rect);
                        if rex.clicked() {
                            start_explain = true;
                            target_note_id = item.note_id.clone();
                        }
                    }
                }
                RepatchAction::Degrade => {
                    if let Some(reason) = &item.reason {
                        ui.add(egui::Label::new(rich(reason_text_zh(reason, bpm), 12.0, TEXT_PRIMARY)).wrap());
                    }
                    if self.developer_mode {
                        ui.label(rich_mono(
                            format!("原始手调：{} 个点未删改", item.points.len()),
                            10.0,
                            TEXT_MUTED,
                        ));
                    }
                    if !item.points.is_empty() {
                        let span = reason_span(item.reason.as_ref()).max(1) as f32;
                        let cont_ticks = {
                            let snap = self.session.snapshot();
                            snap.note(&self.track, &item.note_id)
                                .and_then(|n| {
                                    snap.track(&self.track).and_then(|t| {
                                        t.notes
                                            .iter()
                                            .find(|m| m.start_tick == n.end_tick)
                                            .map(|m| (m.end_tick - m.start_tick) as f32)
                                    })
                                })
                                .unwrap_or(0.0)
                        };
                        let max_off = item
                            .points
                            .iter()
                            .map(|p| p.offset_tick.max(0) as f32)
                            .fold(0.0f32, f32::max);
                        let rect_w = ui.available_width().max(180.0);
                        let (rect, _) = ui.allocate_exact_size(Vec2::new(rect_w, 124.0), Sense::hover());
                        ui.painter().rect_filled(rect, cr(5.0), PANEL_BG);

                        let usable_w = rect.width() - 28.0;
                        let domain = (span + cont_ticks)
                            .max(span * 1.36)
                            .max(max_off * 1.14)
                            .max(1.0);
                        let scale = usable_w / domain;
                        let bar_left = rect.left() + 12.0;
                        let bar_w = span * scale;
                        let bar_top = rect.top() + 58.0;
                        let bar = Rect::from_min_size(Pos2::new(bar_left, bar_top), Vec2::new(bar_w, 18.0));
                        let over_tick = (max_off as i64 - span as i64).max(0);
                        let over_ms = over_tick as f64 * tick_ms_at(bpm);
                        let span_ms = span as f64 * tick_ms_at(bpm);

                        // 顶部小标题：音符长度与净超出量（不再把 300 点位置当成超出量）
                        ui.painter().text(
                            Pos2::new(bar_left, rect.top() + 12.0),
                            Align2::LEFT_CENTER,
                            format!("当前绑定段 {span_ms:.0} ms"),
                            sans_font(10.5),
                            TEXT_SECONDARY,
                        );
                        ui.painter().text(
                            Pos2::new(rect.right() - 10.0, rect.top() + 12.0),
                            Align2::RIGHT_CENTER,
                            format!("超出 {over_ms:.0} ms"),
                            sans_font(10.5),
                            CORAL,
                        );

                        // 音符条
                        ui.painter().rect_filled(bar, cr(3.0), NOTE_FILL);
                        ui.painter().rect_stroke(bar, cr(3.0), Stroke::new(1.0, NOTE_BORDER), StrokeKind::Inside);
                        if bar.width() > 44.0 {
                            ui.painter().text(
                                Pos2::new(bar.left() + 7.0, bar.center().y),
                                Align2::LEFT_CENTER,
                                &target_lyric,
                                lyric_font(11.0),
                                TEXT_PRIMARY,
                            );
                        }
                        // 右半延续音符（只作空间参照，当前 pin 未绑在它上面）
                        if cont_ticks > 0.0 {
                            let ext_x0 = bar.right() + 1.5;
                            let ext_w = (cont_ticks * scale - 1.5).max(4.0);
                            let ext_r = Rect::from_min_max(
                                Pos2::new(ext_x0, bar_top),
                                Pos2::new((ext_x0 + ext_w).min(rect.right() - 8.0), bar_top + 18.0),
                            );
                            ui.painter().rect_filled(ext_r, cr(3.0), Color32::from_rgb(36, 46, 64));
                            ui.painter().rect_stroke(ext_r, cr(3.0), Stroke::new(1.0, BORDER_CONTROL.gamma_multiply(0.7)), StrokeKind::Inside);
                            if ext_r.width() > 16.0 {
                                text_center(ui.painter(), ext_r, "–", sans_font(11.0), TEXT_MUTED);
                            }
                        }
                        // 当前绑定段末尾红线
                        ui.painter().line_segment(
                            [Pos2::new(bar.right(), rect.top() + 20.0), Pos2::new(bar.right(), bar.bottom() + 4.0)],
                            Stroke::new(1.6, CORAL),
                        );

                        // 控制点真实比例绘制：曲线路径在上方，界内金点、界外空心珊瑚圈
                        let min_v = item.points.iter().map(|p| p.value_milli).min().unwrap_or(0) as f32;
                        let max_v = item.points.iter().map(|p| p.value_milli).max().unwrap_or(1000) as f32;
                        let dv = (max_v - min_v).max(600.0);
                        let curve_pts: Vec<Pos2> = item.points.iter().map(|p| {
                            let px = bar_left + (p.offset_tick.max(0) as f32) * scale;
                            let py = rect.top() + 46.0 - ((p.value_milli as f32 - min_v) / dv) * 22.0;
                            Pos2::new(px, py)
                        }).collect();
                        if curve_pts.len() >= 2 {
                            ui.painter().add(Shape::line(curve_pts.clone(), Stroke::new(1.8, HUMAN_GOLD.gamma_multiply(0.85))));
                        }
                        let mut out_px = bar.right();
                        for (i, p) in item.points.iter().enumerate() {
                            let pc = curve_pts[i];
                            if (p.offset_tick as f32) >= span {
                                ui.painter().circle_filled(pc, 5.0, PANEL_BG);
                                ui.painter().circle_stroke(pc, 4.2, Stroke::new(1.8, CORAL));
                                ui.painter().line_segment(
                                    [Pos2::new(pc.x, pc.y + 5.0), Pos2::new(pc.x, rect.top() + 88.0)],
                                    Stroke::new(1.0, CORAL.gamma_multiply(0.7)),
                                );
                                out_px = pc.x.max(out_px);
                            } else {
                                ui.painter().circle_filled(pc, 3.2, HUMAN_GOLD);
                            }
                        }

                        // 下方尺寸双箭头（字尾 → 最远越界点）与 ms 标签（单独一行居中，不压线）
                        let y_dim = rect.top() + 88.0;
                        if out_px > bar.right() + 4.0 {
                            ui.painter().line_segment(
                                [Pos2::new(bar.right(), y_dim), Pos2::new(out_px, y_dim)],
                                Stroke::new(1.4, CORAL),
                            );
                            for x in [bar.right(), out_px] {
                                ui.painter().line_segment(
                                    [Pos2::new(x, y_dim - 4.0), Pos2::new(x, y_dim + 4.0)],
                                    Stroke::new(1.2, CORAL),
                                );
                            }
                            let label_cx = ((bar.right() + out_px) * 0.5)
                                .max(rect.left() + 64.0)
                                .min((rect.right() - 64.0).max(rect.left() + 64.0));
                            ui.painter().text(
                                Pos2::new(label_cx, rect.top() + 108.0),
                                Align2::CENTER_CENTER,
                                format!("超出绑定段 {over_tick} tick（{over_ms:.0} ms）"),
                                sans_font(10.5),
                                CORAL,
                            );
                        }
                    }
                    ui.add_space(3.0);
                    ui.add(egui::Label::new(rich(
                        "不会自动截断；点下方「按比例收进」恢复发声。",
                        11.0,
                        TEXT_SECONDARY,
                    )).wrap());
                }
            }
        });

        // 卡片外高亮：spotlight 与 explain 共用平滑渐隐 alpha，绝不瞬跳
        let now = self.now_seconds(ctx);
        let mut glow_alpha = 0.0f32;
        for (ci, at) in &self.card_spotlight {
            if *ci == idx {
                glow_alpha = glow_alpha.max(crate::explain_phase(now - *at).1);
            }
        }
        if let Some(anim) = self.explain_anim.as_ref().filter(|a| a.item_index == idx) {
            glow_alpha = glow_alpha.max(crate::explain_phase(now - anim.started_at).1 * 0.8);
        }
        if self
            .explain_anim
            .as_ref()
            .is_some_and(|a| a.item_index == idx)
        {
            ui.scroll_to_rect(shown.response.rect, Some(egui::Align::Center));
        }
        if glow_alpha > 0.01 {
            let r = shown.response.rect;
            ui.painter().rect_stroke(
                r.expand(1.5),
                cr(7.0),
                Stroke::new(1.8, accent.gamma_multiply(glow_alpha * 0.85)),
                StrokeKind::Outside,
            );
        }

        if toggle_clicked {
            if self.receipt_unchecked.contains(&item.old_patch_id) {
                self.receipt_unchecked.remove(&item.old_patch_id);
            } else {
                self.receipt_unchecked.insert(item.old_patch_id.clone());
            }
        }
        if start_explain {
            self.explain_anim = Some(crate::ExplainAnim {
                item_index: idx,
                started_at: now,
            });
            self.highlight_note = Some((target_note_id, now));
            self.bottom_lane = BottomLane::Duration;
        }
    }

    fn draw_effective_pin_row(&self, ui: &mut egui::Ui, pin: &PinView) {
        well_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    let lyric = self
                        .display_snapshot()
                        .note(&self.track, &pin.note_id)
                        .and_then(|n| n.content.lyric.clone())
                        .unwrap_or_else(|| "音符".to_owned());
                    ui.label(rich_semi(
                        format!("{} · 「{lyric}」", pin.kind.label()),
                        12.5,
                        TEXT_PRIMARY,
                    ));
                    ui.label(rich(self.pin_summary_text(pin), 11.5, GOOD_GREEN));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if pin.points.is_empty() {
                        // 目标 ms 已写在左侧摘要中，不重复打印。
                    } else {
                        let (rect, _) =
                            ui.allocate_exact_size(Vec2::new(84.0, 28.0), Sense::hover());
                        draw_mini_curve(ui.painter(), rect, &pin.points, HUMAN_GOLD);
                    }
                });
            });
        });
    }

    fn pin_summary_text(&self, pin: &PinView) -> String {
        match pin.kind {
            PinKind::PitchOffset => format!("{} 个控制点 · 相对基准半音偏移", pin.points.len()),
            PinKind::ScorePitch => format!("{} 个控制点 · 绝对音高", pin.points.len()),
            PinKind::Duration => {
                pin.durations
                    .first()
                    .map_or("音素时长手调".to_owned(), |d| {
                        let tok_info = self
                            .phoneme_cache
                            .get(&pin.note_id)
                            .and_then(|ts| ts.get(d.index as usize))
                            .map(|t| {
                                let role = match t.role {
                                    phonetics::SegmentRole::Onset => "前发声",
                                    phonetics::SegmentRole::Nucleus => "韵母",
                                    phonetics::SegmentRole::Coda => "韵尾",
                                };
                                let lbl = if self.phoneme_ipa_mode {
                                    t.ipa_label()
                                } else {
                                    t.pinyin_label()
                                };
                                format!("{role} {lbl}")
                            })
                            .unwrap_or_else(|| format!("第 {} 音素", d.index));
                        let ms = d.duration_tick as f64 * tick_ms_at(self.project_bpm());
                        format!("{tok_info} · 目标 {ms:.0} ms")
                    })
            }
            PinKind::PitchCurve => format!("{} 个曲线控制点", pin.points.len()),
            PinKind::ModelOutput => "模型输出手调".to_owned(),
        }
    }

    fn draw_receipt_footer(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        healed_undo_available: bool,
    ) {
        if let Some(plan) = self.receipt_plan.as_ref().filter(|p| !p.items.is_empty()) {
            let selected_count = plan
                .items
                .iter()
                .filter(|i| {
                    i.action != RepatchAction::Degrade
                        && !self.receipt_unchecked.contains(&i.old_patch_id)
                })
                .count();
            let has_degrade = plan
                .items
                .iter()
                .any(|i| i.action == RepatchAction::Degrade);
            let can_click = self.preview_node.is_none();

            if selected_count > 0 {
                let btn = egui::Button::new(rich_semi(
                    format!("确认应用 {selected_count} 笔调整"),
                    13.5,
                    TEXT_ON_AMBER,
                ))
                .fill(HUMAN_GOLD)
                .stroke(Stroke::new(1.0, HUMAN_GOLD))
                .corner_radius(cr(5.0))
                .min_size(Vec2::new(ui.available_width(), 34.0));
                let ra = add_plain_button(ui, btn, can_click);
                self.ui_hit_rects
                    .insert("receipt_apply".to_owned(), ra.rect);
                if ra.clicked() {
                    self.apply_repatch_checked(ctx);
                }
                ui.add_space(3.0);
                ui.label(rich(
                    "未勾选的不动 · 记入 1 条记录 · 可 Ctrl+Z 撤销",
                    10.5,
                    TEXT_SECONDARY,
                ));
                if has_degrade {
                    ui.add_space(4.0);
                    let rsub = button_styled(ui, "把放不下的点按比例收进", false, can_click, false);
                    self.ui_hit_rects
                        .insert("receipt_rescale_secondary".to_owned(), rsub.rect);
                    if rsub.clicked() {
                        self.rescale_all_degraded(ctx);
                    }
                }
            } else if has_degrade {
                // 纯越界（Degrade）场景：主按钮解决问题（比例收进），辅助按钮只验证不改数据，主次分明。
                let btn = egui::Button::new(rich_semi("按比例收进音符时长", 13.5, TEXT_ON_AMBER))
                    .fill(HUMAN_GOLD)
                    .stroke(Stroke::new(1.0, HUMAN_GOLD))
                    .corner_radius(cr(5.0))
                    .min_size(Vec2::new(ui.available_width(), 34.0));
                let rr = add_plain_button(ui, btn, can_click);
                self.ui_hit_rects
                    .insert("receipt_rescale".to_owned(), rr.rect);
                if rr.clicked() {
                    self.rescale_all_degraded(ctx);
                }
                ui.label(rich(
                    "按手调形状缩进当前绑定段并恢复发声（可撤销）",
                    10.5,
                    TEXT_SECONDARY,
                ));
                ui.add_space(4.0);
                let verify_label = if self.last_degraded_run.is_some() {
                    "已验证零改动 · 再验一次"
                } else {
                    "验证不缩放（不改数据）"
                };
                let rv = small_button(ui, verify_label, can_click);
                self.ui_hit_rects
                    .insert("receipt_verify".to_owned(), rv.rect);
                if rv.clicked() {
                    self.run_all_degraded_to_prove_zero_edge(ctx);
                }
            } else {
                ui.label(rich("未勾选任何调整 · 本次不会改动乐谱", 11.5, TEXT_MUTED));
            }
            return;
        }

        if healed_undo_available && let Some(last) = &self.last_repatch_done {
            let n = last.applied_count;
            let label = if n > 1 {
                format!("撤销这 {n} 笔调整（恢复调整前）")
            } else {
                "撤销这次调整（恢复调整前）".to_owned()
            };
            let btn = egui::Button::new(rich_semi(label, 12.5, TEXT_PRIMARY))
                .fill(Color32::from_rgb(36, 44, 60))
                .stroke(Stroke::new(1.0, BORDER_CONTROL))
                .corner_radius(cr(5.0))
                .min_size(Vec2::new(ui.available_width(), 30.0));
            let ru = ui.add(btn);
            self.ui_hit_rects.insert("receipt_undo".to_owned(), ru.rect);
            if ru.clicked() {
                self.undo(ctx);
            }
            ui.add_space(2.0);
            ui.label(rich(
                "回到确认前的状态（也可以按 Ctrl+Z）",
                10.5,
                TEXT_MUTED,
            ));
        }
    }
}

fn now_elapsed(editor: &Editor, ctx: &egui::Context, started_at: f64) -> f64 {
    editor.now_seconds(ctx) - started_at
}

fn add_plain_button(ui: &mut egui::Ui, btn: egui::Button, enabled: bool) -> egui::Response {
    if enabled {
        ui.add(btn)
    } else {
        ui.add(btn.sense(Sense::hover()))
    }
}

fn section_divider(ui: &mut egui::Ui) {
    ui.add_space(5.0);
    let y = ui.cursor().top();
    ui.painter().line_segment(
        [
            Pos2::new(ui.max_rect().left(), y),
            Pos2::new(ui.max_rect().right(), y),
        ],
        Stroke::new(1.0, BORDER_SUBTLE),
    );
    ui.add_space(6.0);
}

fn short_id(id: &str) -> String {
    if id.chars().count() > 12 {
        format!("{}…", id.chars().take(10).collect::<String>())
    } else {
        id.to_owned()
    }
}

fn points_summary_lines(points: &[LocalPoint]) -> (String, String) {
    let take = points.len().min(4);
    let mut offsets: Vec<String> = points
        .iter()
        .take(take)
        .map(|p| p.offset_tick.to_string())
        .collect();
    let mut vals: Vec<String> = points
        .iter()
        .take(take)
        .map(|p| format!("{:+.2}", p.value_milli as f64 / 1000.0))
        .collect();
    if points.len() > take {
        offsets.push(format!("…共{}点", points.len()));
        vals.push("…".to_owned());
    }
    (
        format!("位置：{} tick", offsets.join(" / ")),
        format!("偏移：{} 半音", vals.join(" / ")),
    )
}

fn reason_span(reason: Option<&PinIssueReason>) -> i64 {
    match reason {
        Some(PinIssueReason::PitchOutOfRange { span_tick, .. }) => *span_tick,
        _ => 240,
    }
}
