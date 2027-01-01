//! 右侧检查器：音符属性（IME 友好、陈旧保护）与重适配三态对账单。

use eframe::egui::{
    self, Align2, Color32, CornerRadius, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Vec2,
};
use parhelion::pin_lifecycle::pin_channel;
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
    ui::curve_channels::{CURVE_NOT_CONSUMED_HINT, curve_channel_consumed, is_custom_scalar_pin},
};

fn cr(r: f32) -> CornerRadius {
    CornerRadius::same(r.clamp(0.0, 255.0) as u8)
}

const GOOD_GREEN: Color32 = Color32::from_rgb(108, 204, 158);

fn tick_ms_at(bpm: f64) -> f64 {
    60_000.0 / (bpm.max(1.0) * 480.0)
}

fn reason_short_zh(reason: &PinIssueReason, channel: &str) -> String {
    match reason {
        PinIssueReason::PitchOutOfRange { .. } if channel != pin_channel::PITCH_OFFSET => {
            "字内偏移超出音符范围（未截断）".to_owned()
        }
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
        PinIssueReason::SeamSchemaUnavailable(_) => "接缝 schema 不可用".to_owned(),
        PinIssueReason::SeamIncompatible(issues) => format!("接缝契约失配（{} 项）", issues.len()),
        PinIssueReason::SeamChannelUnrouted(_) => "手调通道未接入接缝".to_owned(),
        PinIssueReason::UnknownSeamSource(source) => format!("未知接缝来源 {source}"),
    }
}

fn reason_text_zh(reason: &PinIssueReason, channel: &str) -> String {
    match reason {
        PinIssueReason::PitchOutOfRange { .. } if channel != pin_channel::PITCH_OFFSET => {
            "曲线的字内偏移点超出了当前音符长度，不会自动截断。".to_owned()
        }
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
        PinIssueReason::SeamSchemaUnavailable(message) => format!(
            "轨道已绑定接缝，但宿主无法按当前快照的生成图解析到接缝 schema：{message}。不会退回默认音系。"
        ),
        PinIssueReason::SeamIncompatible(issues) => format!(
            "当前通道的接缝路由与绑定图的接缝声明不兼容（共 {} 项）：{issues:?}。不会退回默认音系，可修改路由或撤销换图恢复。",
            issues.len()
        ),
        PinIssueReason::SeamChannelUnrouted(channel) => {
            format!("手调所在通道 {channel} 未在轨道接缝中声明或未接线到输入槽，未按默认来源生效。")
        }
        PinIssueReason::UnknownSeamSource(source) => {
            format!(
                "接缝槽显式指向逻辑来源 {source}，但来源表未提供该来源的音系摘要，未回退默认音系。"
            )
        }
    }
}

fn pin_status_style(status: PinStatus) -> (Glyph, Color32, &'static str) {
    let label = crate::ui::theme::pin_status_short_label(status);
    match status {
        PinStatus::Effective => (Glyph::Keep, GOOD_GREEN, label),
        PinStatus::NeedsReview => (Glyph::Pending, SAND, label),
        PinStatus::Inapplicable => (Glyph::Degrade, CORAL, label),
        PinStatus::Paused => (Glyph::Paused, SAND, label),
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
    let min_v = points
        .iter()
        .map(crate::pitch_support::local_milli)
        .min()
        .unwrap_or(-500) as f32;
    let max_v = points
        .iter()
        .map(crate::pitch_support::local_milli)
        .max()
        .unwrap_or(500) as f32;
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
            let y = rect.bottom()
                - 7.0
                - (crate::pitch_support::local_milli(p) as f32 - min_v) / dv
                    * (rect.height() - 14.0);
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
            .cache
            .receipt_plan
            .as_ref()
            .is_some_and(|p| !p.items.is_empty());
        let healed_undo_available = self
            .cache
            .check_cache
            .as_ref()
            .is_some_and(|c| c.track_passed)
            && self.receipt.last_repatch_done.is_some()
            && self
                .receipt
                .last_repatch_done
                .as_ref()
                .is_some_and(|l| l.cursor_after == self.controller.session.history_pin());

        let footer_h =
            if self.panels.inspector_tab == InspectorTab::Receipt && self.preview_node.is_none() {
                if plan_nonempty {
                    let (selected_count, has_degrade) = self
                        .cache
                        .receipt_plan
                        .as_ref()
                        .map(|p| {
                            let sc = p
                                .items
                                .iter()
                                .filter(|i| {
                                    i.action != RepatchAction::Degrade
                                        && !self.receipt.receipt_unchecked.contains(&i.old_patch_id)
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
        if let Some(offset) = self.panels.inspector_scroll_offset.take() {
            scroll = scroll.vertical_scroll_offset(offset);
        }
        scroll.show(&mut body_ui, |ui| {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                ui.vertical(|ui| {
                    ui.set_width(content_width);
                    match (self.panels.inspector_tab, self.preview_node.is_some()) {
                        (InspectorTab::Seam, _) => self.draw_seam_content(ui, ctx),
                        (InspectorTab::Props | InspectorTab::Receipt, true) => {
                            self.draw_preview_snapshot_content(ui, ctx);
                        }
                        (InspectorTab::Props, false) => self.draw_props_content(ui, ctx),
                        (InspectorTab::Receipt, false) => self.draw_receipt_content(ui, ctx),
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

    fn draw_preview_snapshot_content(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context) {
        let Some((pin, snap)) = self.preview_node.clone() else {
            return;
        };
        let label = self
            .cache
            .history
            .node(pin.value())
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
            if let Ok(check) =
                self.controller
                    .session
                    .inspect_pins_at(pin, &self.editing.track, &host)
            {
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
        if let Some(tr) = snap.track(&self.editing.track) {
            ui.label(rich(
                format!(
                    "{} · 当时有 {} 个音符",
                    track_display_name(&snap, &self.editing.track),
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
                        let lyric = crate::roll::note_lyric_text(n);
                        let lyric_w = 34.0f32;
                        ui.allocate_ui(Vec2::new(lyric_w, 18.0), |ui| {
                            ui.label(rich(lyric, 12.5, TEXT_PRIMARY));
                        });
                        let beats = (n.end_tick - n.start_tick) as f64 / tpqn;
                        ui.label(rich_mono(
                            format!(
                                "{:<4} {:>4.1} 拍",
                                note_name(crate::pitch_support::midi_key(&n.content.pitch)),
                                beats
                            ),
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
            self.audition_mode_at(AuditionMode::CurrentProjectNow, 0);
        }
        ui.add_space(4.0);
        if button_styled(ui, "B · 听预览快照", false, true, false).clicked() {
            self.audition_mode_at(AuditionMode::CurrentPins, 0);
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
            .cache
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

        let tab_w = (rect.width() / 3.0).floor();
        let tabs = [
            (InspectorTab::Props, "音符属性", "inspector_tab_props"),
            (InspectorTab::Receipt, "手调对账", "inspector_tab_receipt"),
            (InspectorTab::Seam, "声库", "inspector_tab_seam"),
        ];
        let tab_count = tabs.len();
        for (i, (tab, title, key)) in tabs.into_iter().enumerate() {
            let right = if i + 1 == tab_count {
                rect.right()
            } else {
                rect.left() + tab_w * (i + 1) as f32
            };
            let left = rect.left() + tab_w * i as f32;
            let r =
                Rect::from_min_max(Pos2::new(left, rect.top()), Pos2::new(right, rect.bottom()));
            let active = self.panels.inspector_tab == tab;
            let resp = ui.interact(r, ui.id().with(("inspector_tab", i)), Sense::click());
            self.ui_hit_rects.insert(key.to_owned(), r);
            if resp.clicked() {
                self.panels.inspector_tab = tab;
            }
            let has_badge = tab == InspectorTab::Receipt && non_effective > 0;
            let badge_center_x = r.right() - 15.0;
            let text_center_pos = if has_badge {
                Pos2::new((r.left() + (badge_center_x - 10.0)) * 0.5, r.center().y)
            } else {
                r.center()
            };
            ui.painter().text(
                text_center_pos,
                Align2::CENTER_CENTER,
                title,
                if active {
                    semi_font(12.5)
                } else {
                    sans_font(12.5)
                },
                if active { TEXT_PRIMARY } else { TEXT_SECONDARY },
            );
            if has_badge {
                let badge = Rect::from_center_size(
                    Pos2::new(badge_center_x, r.center().y),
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
}

mod footer;
mod item;
mod properties;
mod receipt;
mod seam;

fn now_elapsed(editor: &Editor, _ctx: &egui::Context, started_at: f64) -> f64 {
    editor.now_seconds() - started_at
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
        .map(|p| {
            format!(
                "{:+.2}",
                crate::pitch_support::local_milli(p) as f64 / 1000.0
            )
        })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pitch_out_of_range_wording_is_channel_aware() {
        let reason = PinIssueReason::PitchOutOfRange {
            offset_tick: 600,
            span_tick: 480,
        };
        assert_eq!(
            reason_short_zh(&reason, pin_channel::PITCH_OFFSET),
            "超出当前绑定音符长度（未截断）"
        );
        assert_eq!(
            reason_text_zh(&reason, pin_channel::PITCH_OFFSET),
            "手调只绑左半；超出的点落在右半延续音里。\n不截断，先整笔暂停。"
        );

        let short_custom = reason_short_zh(&reason, "demo/detune");
        let text_custom = reason_text_zh(&reason, "demo/detune");
        assert!(
            short_custom.contains("字内偏移超出音符范围"),
            "{short_custom}"
        );
        assert!(
            text_custom.contains("字内偏移点超出了当前音符长度"),
            "{text_custom}"
        );
        assert!(!text_custom.contains("右半延续音"));
    }
}
