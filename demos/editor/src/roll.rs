//! 钢琴卷帘、共享时间轴泳道（标尺 / 音高偏移 / 发音音素）与历史时光机胶片带。
//!
//! 横向坐标共享 `TimelineGeom`，竖直网格按像素取整，细分网格过密时隐藏防 Moiré。
//! 拖动只在松手提交一次 `session` 原子用例；提交使用拖动开始时或本帧开始时的
//! `HistoryPin`，绝不偷换新游标掩盖陈旧输入。

use eframe::egui::{
    self, Align2, Color32, CornerRadius, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Vec2,
};
use parhelion_app::{
    LocalPoint, NewNote, NoteContent, NoteRetime, NoteView, PinDraft, PinKind, PinStatus,
    SessionSnapshot,
};

use crate::{
    BottomLane, BoundaryHit, CurveStroke, DurationBoundaryDrag, Editor, HIGH_PITCH, InlineLyric,
    InspectorTab, KEY_GUTTER, LOW_PITCH, NoteDragKind, NoteDragState, ParamPointDrag, RULER_H,
    StatusKind, TimelineGeom, ToolMode, app_error_zh, curve, history_label_zh,
    icons::{self, Icon},
    phonetics::{self, SegmentRole},
    pipeline::LEAD_IN_SEC,
    synth::PlaybackState,
    theme::*,
};

const TPQN_F: f64 = 480.0;

fn cr(r: f32) -> CornerRadius {
    CornerRadius::same(r.clamp(0.0, 255.0) as u8)
}

fn is_black_key(pitch: i64) -> bool {
    matches!(pitch.rem_euclid(12), 1 | 3 | 6 | 8 | 10)
}

/// D 大调音阶（默认示例的调内高亮）：D E F# G A B C#。
fn in_scale(pitch: i64) -> bool {
    matches!(pitch.rem_euclid(12), 1 | 2 | 4 | 6 | 7 | 9 | 11)
}

/// 音高（MIDI，可为小数）到屏幕 y：对应音高行的垂直中心（与 SV2/V6 一致，曲线穿音符中部）。
pub fn pitch_to_y_f(pitch: f32, roll_top: f32, top_pitch: f32, row_h: f32) -> f32 {
    roll_top + (top_pitch - pitch) * row_h + row_h * 0.5
}

fn y_to_pitch(y: f32, roll_top: f32, top_pitch: f32, row_h: f32) -> i64 {
    (top_pitch + 0.5 - (y - roll_top) / row_h).round() as i64
}

pub fn note_rect(
    note: &NoteView,
    geom: &TimelineGeom,
    roll_top: f32,
    top_pitch: f32,
    row_h: f32,
) -> Rect {
    let x0 = geom.tick_to_x(note.start_tick as f64).round();
    let x1 = geom.tick_to_x(note.end_tick as f64).round().max(x0 + 7.0);
    let row_top = pitch_to_y_f(note.content.pitch as f32, roll_top, top_pitch, row_h) - row_h * 0.5;
    let y0 = row_top.round() + 2.0;
    Rect::from_min_max(
        Pos2::new(x0, y0),
        Pos2::new(x1, y0 + (row_h - 4.0).max(10.0)),
    )
}

fn note_span_overlap(a_s: u64, a_e: u64, b_s: u64, b_e: u64) -> bool {
    a_s < b_e && b_s < a_e
}

fn segments_in_view(
    segments: &[Vec<(f64, f32)>],
    geom: &TimelineGeom,
    map_y: impl Fn(f32) -> f32 + Copy,
) -> Vec<Vec<Pos2>> {
    let t0 = geom.x_to_tick(geom.left);
    let t1 = geom.x_to_tick(geom.right);
    segments
        .iter()
        .filter_map(|seg| {
            let pts: Vec<Pos2> = seg
                .iter()
                .filter(|(t, _)| *t >= t0 - 24.0 && *t <= t1 + 24.0)
                .map(|(t, v)| Pos2::new(geom.tick_to_x(*t), map_y(*v)))
                .collect();
            (pts.len() >= 2).then_some(pts)
        })
        .collect()
}

fn draw_poly_or_dashed(painter: &egui::Painter, pts: &[Pos2], stroke: Stroke, dashed: bool) {
    if pts.len() < 2 {
        return;
    }
    if dashed {
        dashed_polyline(painter, pts, false, stroke, 5.0, 4.0);
    } else {
        painter.add(Shape::line(pts.to_vec(), stroke));
    }
}

pub fn simplify_points(
    points: &[LocalPoint],
    epsilon_milli: f32,
    max_points: usize,
) -> Vec<LocalPoint> {
    fn rdp(pts: &[LocalPoint], eps: f32) -> Vec<LocalPoint> {
        if pts.len() <= 2 {
            return pts.to_vec();
        }
        let first = pts[0];
        let last = pts[pts.len() - 1];
        let dx = (last.offset_tick - first.offset_tick) as f32;
        let dy = (last.value_milli - first.value_milli) as f32;
        let denom = (dx * dx + dy * dy).sqrt().max(1e-4);
        let mut best_d = -1.0f32;
        let mut best_idx = 0usize;
        for (i, p) in pts.iter().enumerate().take(pts.len() - 1).skip(1) {
            let d = ((p.offset_tick - first.offset_tick) as f32 * dy
                - (p.value_milli - first.value_milli) as f32 * dx)
                .abs()
                / denom;
            if d > best_d {
                best_d = d;
                best_idx = i;
            }
        }
        if best_d > eps && best_idx > 0 {
            let mut left = rdp(&pts[..=best_idx], eps);
            let right = rdp(&pts[best_idx..], eps);
            left.pop();
            left.extend(right);
            left
        } else {
            vec![first, last]
        }
    }

    let mut sorted = points.to_vec();
    sorted.sort_by_key(|p| p.offset_tick);
    sorted.dedup_by_key(|p| p.offset_tick);
    if sorted.len() <= 2 {
        return sorted;
    }
    let mut simplified = rdp(&sorted, epsilon_milli);
    simplified.sort_by_key(|p| p.offset_tick);
    simplified.dedup_by_key(|p| p.offset_tick);
    if simplified.len() > max_points && max_points >= 2 {
        let len = simplified.len();
        let mut sampled = Vec::with_capacity(max_points);
        for i in 0..max_points {
            let idx = (i * (len - 1) / (max_points - 1)).min(len - 1);
            sampled.push(simplified[idx]);
        }
        sampled.sort_by_key(|p| p.offset_tick);
        sampled.dedup_by_key(|p| p.offset_tick);
        simplified = sampled;
    }
    simplified
}

pub fn merge_stroke_into_points(
    existing: &[LocalPoint],
    stroke: &[LocalPoint],
    span_tick: i64,
) -> Vec<LocalPoint> {
    let stroke_clean = simplify_points(stroke, 70.0, 16);
    if stroke_clean.is_empty() {
        return existing.to_vec();
    }
    let min_o = stroke_clean[0].offset_tick;
    let max_o = stroke_clean[stroke_clean.len() - 1].offset_tick;
    let mut merged: Vec<LocalPoint> = existing
        .iter()
        .copied()
        .filter(|p| p.offset_tick < min_o || p.offset_tick > max_o)
        .collect();
    for point in stroke_clean {
        if point.offset_tick >= 0 && point.offset_tick < span_tick {
            merged.push(point);
        }
    }
    merged.sort_by_key(|p| p.offset_tick);
    merged.dedup_by_key(|p| p.offset_tick);
    merged
}

#[derive(Clone, Debug)]
enum RollHit {
    Note(String),
    LeftEdge(String),
    RightEdge(String),
    Background,
}

impl RollHit {
    fn note_id(&self) -> Option<&str> {
        match self {
            Self::Note(id) | Self::LeftEdge(id) | Self::RightEdge(id) => Some(id.as_str()),
            Self::Background => None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct WorkspaceLayout {
    pub toolbar: Rect,
    pub ruler_rect: Rect,
    pub roll_rect: Rect,
    pub lane_header: Rect,
    pub lane_body: Rect,
    pub row_h: f32,
}

/// 中央工作区唯一布局计算：draw_center_workspace 与 debug_ui_state / 脚本光标共用，绝不漂移。
pub fn compute_workspace_layout(
    area: Rect,
    bottom_lane: BottomLane,
    lane_height: f32,
) -> WorkspaceLayout {
    let toolbar = Rect::from_min_max(
        Pos2::new(area.left(), area.top()),
        Pos2::new(area.right(), area.top() + 34.0),
    );
    let top = toolbar.bottom();
    let bottom_h = if bottom_lane == BottomLane::Hidden {
        30.0
    } else {
        30.0 + lane_height
    };
    let ruler_rect = Rect::from_min_max(
        Pos2::new(area.left(), top),
        Pos2::new(area.right(), top + RULER_H),
    );
    let roll_top = ruler_rect.bottom();
    let roll_bottom = (area.bottom() - bottom_h).max(roll_top + 100.0);
    let roll_rect = Rect::from_min_max(
        Pos2::new(area.left(), roll_top),
        Pos2::new(area.right(), roll_bottom),
    );
    let lane_header = Rect::from_min_max(
        Pos2::new(area.left(), roll_bottom),
        Pos2::new(area.right(), roll_bottom + 30.0),
    );
    let lane_body = Rect::from_min_max(
        Pos2::new(area.left(), lane_header.bottom()),
        Pos2::new(area.right(), area.bottom()),
    );
    let row_h = (roll_rect.height() / 18.0).clamp(15.0, 32.0);
    WorkspaceLayout {
        toolbar,
        ruler_rect,
        roll_rect,
        lane_header,
        lane_body,
        row_h,
    }
}

impl Editor {
    pub fn draw_center_workspace(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let area = ui.available_rect_before_wrap();
        ui.painter().rect_filled(area, 0.0, WELL_BG);

        // 几何恒等：工具栏固定 34px，底部泳道只由 bottom_lane/lane_height 决定。
        // 预检横幅、历史预览横幅、时光机抽屉一律做成覆盖浮层，绝不改变 roll_rect 或 row_h。
        let layout = compute_workspace_layout(area, self.bottom_lane, self.lane_height);
        let toolbar = layout.toolbar;
        self.draw_roll_toolbar(ui, toolbar, ctx);
        let ruler_rect = layout.ruler_rect;
        let roll_rect = layout.roll_rect;
        let lane_header = layout.lane_header;
        let lane_body = layout.lane_body;
        let history_rect = lane_body;

        let display_snap = self.display_snapshot();
        let track_id = self.track.clone();
        if self.auto_fit_view {
            self.auto_fit_view = false;
            let notes = display_snap
                .track(&track_id)
                .map(|t| t.notes.as_slice())
                .unwrap_or(&[]);
            if !notes.is_empty() {
                let min_tick = notes.iter().map(|n| n.start_tick).min().unwrap_or(0);
                let max_tick = notes.iter().map(|n| n.end_tick).max().unwrap_or(1920);
                let min_p = notes.iter().map(|n| n.content.pitch).min().unwrap_or(60);
                let max_p = notes.iter().map(|n| n.content.pitch).max().unwrap_or(67);
                self.view_start_tick = (min_tick as f64 - 96.0).max(0.0);
                let span_ticks = ((max_tick as f64 + 720.0) - self.view_start_tick).max(1920.0);
                let usable_w = (area.width() - KEY_GUTTER - 16.0).max(240.0);
                let raw_ppb = (usable_w * 480.0 / span_ticks as f32 * 2.0).round() / 2.0;
                self.px_per_beat = raw_ppb.clamp(32.0, 160.0);
                self.top_pitch = (max_p + 5)
                    .max(min_p + 12)
                    .clamp(LOW_PITCH + 12, HIGH_PITCH + 2);
                self.top_pitch_frac = 0.0;
            }
        }

        let geom = TimelineGeom::new(
            area.left() + KEY_GUTTER,
            area.right(),
            self.view_start_tick,
            self.px_per_beat,
        );
        let preview_check = self.preview_node.as_ref().and_then(|(pin, _)| {
            self.session
                .inspect_pins_at(*pin, &track_id, &self.pin_host())
                .ok()
        });
        let local_check = self.check_cache.clone().unwrap_or_default();
        let check_ref = preview_check.as_ref().unwrap_or(&local_check);
        let display_curves = if let Some((_, snap)) = &self.preview_node {
            let notes = snap
                .track(&track_id)
                .map(|t| t.notes.as_slice())
                .unwrap_or(&[]);
            curve::sample_display_curves(
                notes,
                snap.timeline.tpqn,
                self.project_bpm(),
                self.pitch_engine,
                check_ref,
            )
        } else {
            self.curves.clone()
        };
        let track_notes_slice = display_snap
            .track(&track_id)
            .map(|t| t.notes.as_slice())
            .unwrap_or(&[]);

        self.draw_ruler(ui, ruler_rect, &geom, ctx, &display_snap);
        self.draw_piano_roll(
            ui,
            roll_rect,
            &geom,
            ctx,
            &display_snap,
            track_notes_slice,
            check_ref,
            &display_curves,
        );
        self.draw_bottom_lane(
            ui,
            lane_header,
            lane_body,
            &geom,
            ctx,
            track_notes_slice,
            check_ref,
        );
        if self.history_open {
            // 时光机抽屉覆盖在底部参数泳道区域上（覆盖浮层，不挤压 roll_rect）。
            ui.painter().rect_filled(
                history_rect.translate(Vec2::new(0.0, -2.0)),
                0.0,
                Color32::from_rgba_unmultiplied(0, 0, 0, 80),
            );
            self.draw_history_strip(ui, history_rect, ctx);
        }

        self.handle_roll_scroll_and_zoom(ui, roll_rect, &geom, ctx);
        self.draw_inline_lyric(ui, ctx, &geom, track_notes_slice, roll_rect);

        // 覆盖式浮层横幅：画在卷帘与泳道之后，几何完全独立。
        if let Some((pin, snap)) = self.preview_node.clone() {
            let w = (roll_rect.width() - 32.0)
                .clamp(380.0, 880.0)
                .min(roll_rect.width() - 16.0);
            let rect = Rect::from_min_size(
                Pos2::new(roll_rect.center().x - w * 0.5, roll_rect.top() + 10.0),
                Vec2::new(w, 50.0),
            );
            self.draw_preview_banner(ui, rect, pin, &snap, ctx);
        }
        if self.pending_gesture.is_some() {
            let w = (roll_rect.width() - 28.0)
                .clamp(380.0, 780.0)
                .min(roll_rect.width() - 12.0);
            let y_off = if self.preview_node.is_some() {
                70.0
            } else {
                12.0
            };
            let rect = Rect::from_min_size(
                Pos2::new(roll_rect.center().x - w * 0.5, roll_rect.top() + y_off),
                Vec2::new(w, 72.0),
            );
            self.draw_gesture_banner(ui, rect, ctx);
        }
    }

    /// 全屏顶层前景叠层：字幕专用底带、虚拟光标、键帽、A/B 胶囊、章节卡与品牌落版。
    pub fn draw_screen_overlays(&self, ctx: &egui::Context) {
        let screen = ctx.screen_rect();
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::new("screen_overlay_layer"),
        ));

        // 字幕专用底带：sequence 模式布局已全局预留底部 62px，底带常显保持边框稳定。
        let is_seq = self.capture.as_ref().is_some_and(|c| c.is_sequence());
        if is_seq || self.capture_caption.is_some() {
            let band = Rect::from_min_max(
                Pos2::new(screen.left(), screen.bottom() - 62.0),
                screen.right_bottom(),
            );
            painter.rect_filled(band, 0.0, Color32::from_rgb(13, 17, 24));
            painter.line_segment(
                [band.left_top(), band.right_top()],
                Stroke::new(1.0, BORDER_SUBTLE),
            );
            if let Some(caption) = &self.capture_caption
                && !caption.trim().is_empty()
            {
                let lines = wrap_caption_lines(caption, 21);
                if lines.len() == 1 {
                    painter.text(
                        Pos2::new(band.center().x, band.center().y + 1.0),
                        Align2::CENTER_CENTER,
                        &lines[0],
                        semi_font(21.0),
                        TEXT_PRIMARY,
                    );
                } else {
                    painter.text(
                        Pos2::new(band.center().x, band.top() + 18.0),
                        Align2::CENTER_CENTER,
                        &lines[0],
                        semi_font(20.0),
                        TEXT_PRIMARY,
                    );
                    painter.text(
                        Pos2::new(band.center().x, band.top() + 43.0),
                        Align2::CENTER_CENTER,
                        lines.get(1).cloned().unwrap_or_default(),
                        semi_font(20.0),
                        TEXT_PRIMARY,
                    );
                }
            }
        }

        // A/B 紧挨对比大胶囊（顶部居中，覆盖在标尺上方但不改变几何）。
        if let Some((text, is_b, _)) = &self.hud.ab_pill {
            let accent = if *is_b { HUMAN_GOLD } else { SKY };
            let w = 250.0;
            let r = Rect::from_center_size(
                Pos2::new(screen.center().x, 56.0 + 28.0),
                Vec2::new(w, 38.0),
            );
            painter.rect_filled(
                r.translate(Vec2::new(0.0, 3.0)),
                cr(19.0),
                Color32::from_rgba_unmultiplied(0, 0, 0, 90),
            );
            painter.rect_filled(
                r,
                cr(19.0),
                Color32::from_rgba_unmultiplied(24, 30, 44, 246),
            );
            painter.rect_stroke(r, cr(19.0), Stroke::new(1.6, accent), StrokeKind::Inside);
            painter.circle_filled(Pos2::new(r.left() + 20.0, r.center().y), 5.0, accent);
            painter.text(
                r.center() + Vec2::new(8.0, 0.0),
                Align2::CENTER_CENTER,
                text,
                semi_font(14.0),
                TEXT_PRIMARY,
            );
        }

        // 键帽组件（Undo / Redo 等）：[Ctrl] + [Z] 下压反色动画。
        if let Some((combo, pressed_at)) = &self.hud.keycaps {
            let now = self.now_seconds(ctx);
            let age = (now - *pressed_at).max(0.0);
            let alpha = if age < 0.85 {
                1.0
            } else {
                (1.0 - (age - 0.85) / 0.35).clamp(0.0, 1.0) as f32
            };
            if alpha > 0.01 {
                let parts: Vec<&str> = combo.split('+').collect();
                let gap = 20.0;
                let mut widths: Vec<f32> = Vec::new();
                for p in &parts {
                    let w = match *p {
                        "Ctrl" => 54.0,
                        "Shift" => 62.0,
                        _ => 38.0,
                    };
                    widths.push(w);
                }
                let total_w: f32 =
                    widths.iter().sum::<f32>() + gap * (parts.len().saturating_sub(1) as f32);
                // 固定在底部 62px 字幕底带右端垂直居中：不跨泳道/右栏边界，也不随字幕有无上下跳。
                let mut x = (screen.right() - 28.0 - total_w).max(screen.left() + 40.0);
                let y = screen.bottom() - 62.0 + (62.0 - 34.0) * 0.5;
                for (i, p) in parts.iter().enumerate() {
                    let down = age < 0.24;
                    let r = Rect::from_min_size(
                        Pos2::new(x, y + if down { 2.0 } else { 0.0 }),
                        Vec2::new(widths[i], 34.0),
                    );
                    let fill = if down {
                        HUMAN_GOLD.gamma_multiply(alpha)
                    } else {
                        Color32::from_rgba_unmultiplied(40, 48, 66, (240.0 * alpha) as u8)
                    };
                    let stroke_c = if down {
                        HUMAN_GOLD
                    } else {
                        BORDER_CONTROL.gamma_multiply(alpha)
                    };
                    painter.rect_filled(
                        r.translate(Vec2::new(0.0, if down { 1.0 } else { 3.0 })),
                        cr(6.0),
                        Color32::from_rgba_unmultiplied(0, 0, 0, (120.0 * alpha) as u8),
                    );
                    painter.rect_filled(r, cr(6.0), fill);
                    painter.rect_stroke(r, cr(6.0), Stroke::new(1.2, stroke_c), StrokeKind::Inside);
                    painter.text(
                        r.center(),
                        Align2::CENTER_CENTER,
                        *p,
                        semi_font(14.0),
                        if down {
                            TEXT_ON_AMBER
                        } else {
                            TEXT_PRIMARY.gamma_multiply(alpha)
                        },
                    );
                    x += widths[i] + gap;
                    if i + 1 < parts.len() {
                        painter.text(
                            Pos2::new(x - gap * 0.5, y + 17.0),
                            Align2::CENTER_CENTER,
                            "+",
                            semi_font(13.0),
                            TEXT_SECONDARY.gamma_multiply(alpha),
                        );
                    }
                }
                // total_w 用于右对齐定位
            }
        }

        // 章节叠化与品牌落版画在字幕底带之上，覆盖完整全屏。
        if let Some((kicker, title, alpha)) = &self.hud.chapter_card
            && *alpha > 0.005
        {
            let a = alpha.clamp(0.0, 1.0);
            painter.rect_filled(
                screen,
                0.0,
                Color32::from_rgba_unmultiplied(10, 13, 20, (218.0 * a) as u8),
            );
            let cy = screen.center().y;
            painter.text(
                Pos2::new(screen.center().x, cy - 30.0),
                Align2::CENTER_CENTER,
                kicker,
                semi_font(15.0),
                HUMAN_GOLD.gamma_multiply(a),
            );
            painter.text(
                Pos2::new(screen.center().x, cy + 12.0),
                Align2::CENTER_CENTER,
                title,
                semi_font(36.0),
                TEXT_PRIMARY.gamma_multiply(a),
            );
            let line_w = 120.0 * a;
            painter.line_segment(
                [
                    Pos2::new(screen.center().x - line_w, cy + 54.0),
                    Pos2::new(screen.center().x + line_w, cy + 54.0),
                ],
                Stroke::new(1.5, HUMAN_GOLD.gamma_multiply(a)),
            );
        }

        if let Some(alpha) = self.hud.end_card {
            let a = alpha.clamp(0.0, 1.0);
            if a > 0.005 {
                painter.rect_filled(
                    screen,
                    0.0,
                    Color32::from_rgba_unmultiplied(12, 16, 24, (255.0 * a) as u8),
                );
                let cx = screen.center().x;
                let cy = screen.center().y - 20.0;
                // 品牌小徽标：幻日光环圆环 + 金点
                painter.circle_stroke(
                    Pos2::new(cx, cy - 96.0),
                    18.0,
                    Stroke::new(2.0, HUMAN_GOLD.gamma_multiply(a)),
                );
                painter.circle_filled(
                    Pos2::new(cx + 5.0, cy - 101.0),
                    5.5,
                    Color32::from_rgba_unmultiplied(255, 236, 170, (255.0 * a) as u8),
                );
                painter.text(
                    Pos2::new(cx, cy - 40.0),
                    Align2::CENTER_CENTER,
                    "Parhelion Studio · 幻日调声台",
                    semi_font(32.0),
                    TEXT_PRIMARY.gamma_multiply(a),
                );
                painter.text(
                    Pos2::new(cx, cy + 8.0),
                    Align2::CENTER_CENTER,
                    "手调不丢，去向可查，随时可退",
                    semi_font(21.0),
                    HUMAN_GOLD.gamma_multiply(a),
                );
                let pills = [
                    ("手调跟着音符走", 0usize),
                    ("冲突先明牌，确认再生效", 1),
                    ("历史只读可回看", 2),
                ];
                for (text, idx) in pills {
                    let px = cx + (idx as f32 - 1.0) * 240.0;
                    let r =
                        Rect::from_center_size(Pos2::new(px, cy + 64.0), Vec2::new(224.0, 38.0));
                    painter.rect_filled(
                        r,
                        cr(19.0),
                        Color32::from_rgba_unmultiplied(38, 48, 70, (230.0 * a) as u8),
                    );
                    painter.rect_stroke(
                        r,
                        cr(19.0),
                        Stroke::new(1.0, HUMAN_GOLD.gamma_multiply(a * 0.6)),
                        StrokeKind::Inside,
                    );
                    painter.text(
                        r.center(),
                        Align2::CENTER_CENTER,
                        text,
                        semi_font(13.5),
                        TEXT_PRIMARY.gamma_multiply(a),
                    );
                }
                painter.text(
                    Pos2::new(cx, cy + 128.0),
                    Align2::CENTER_CENTER,
                    "基于 Lean NeumeCore 纯内核语义与 Chimera 物理建模声道",
                    sans_font(13.0),
                    TEXT_SECONDARY.gamma_multiply(a),
                );
            }
        }

        if self.hud.end_card.is_none()
            && self.hud.chapter_card.as_ref().is_none_or(|c| c.2 < 0.55)
            && let Some((pos, pressed)) = self.virtual_cursor
        {
            let ring_r = if pressed { 13.0 } else { 9.0 };
            painter.circle_filled(
                pos,
                ring_r,
                Color32::from_rgba_unmultiplied(255, 217, 112, if pressed { 64 } else { 36 }),
            );
            painter.circle_stroke(pos, ring_r, Stroke::new(1.6, HUMAN_GOLD));
            let pts = vec![
                pos,
                pos + Vec2::new(0.0, 17.0),
                pos + Vec2::new(4.5, 13.0),
                pos + Vec2::new(8.0, 19.0),
                pos + Vec2::new(10.5, 17.5),
                pos + Vec2::new(7.0, 11.5),
                pos + Vec2::new(12.5, 11.5),
            ];
            painter.add(Shape::convex_polygon(
                pts,
                Color32::WHITE,
                Stroke::new(1.2, WELL_BG),
            ));
        }
    }

    fn draw_preview_banner(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        pin: parhelion_app::HistoryPin,
        snap: &SessionSnapshot,
        ctx: &egui::Context,
    ) {
        let _ = snap;
        ui.painter().rect_filled(
            rect.translate(Vec2::new(0.0, 3.0)),
            cr(8.0),
            Color32::from_rgba_unmultiplied(0, 0, 0, 100),
        );
        ui.painter()
            .rect_filled(rect, cr(8.0), Color32::from_rgb(28, 35, 50));
        ui.painter().rect_stroke(
            rect,
            cr(8.0),
            Stroke::new(1.2, SKY.gamma_multiply(0.75)),
            StrokeKind::Inside,
        );
        let label = self
            .session
            .history_nodes()
            .into_iter()
            .find(|n| n.pin == pin)
            .map(|n| history_label_zh(n.label.as_deref()))
            .unwrap_or("历史节点");
        let text_rect = Rect::from_min_max(
            rect.left_top(),
            Pos2::new(rect.right() - 322.0, rect.bottom()),
        )
        .shrink2(Vec2::new(14.0, 0.0));
        let tp = ui.painter().with_clip_rect(text_rect);
        tp.text(
            Pos2::new(text_rect.left(), rect.top() + 17.0),
            Align2::LEFT_CENTER,
            format!("只读预览「{label}」"),
            semi_font(12.5),
            SKY,
        );
        tp.text(
            Pos2::new(text_rect.left(), rect.top() + 35.0),
            Align2::LEFT_CENTER,
            "正在查看历史快照，当前工程未改动",
            sans_font(10.5),
            TEXT_SECONDARY,
        );
        let mut ui_row = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(Rect::from_min_max(
                    Pos2::new(rect.right() - 314.0, rect.top()),
                    rect.right_bottom(),
                ))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        ui_row.spacing_mut().item_spacing.x = 8.0;
        let re = button_styled(&mut ui_row, "退出预览，回到现在 (Esc)", true, true, true);
        self.ui_hit_rects.insert("preview_exit".to_owned(), re.rect);
        if re.clicked() {
            self.preview_node = None;
        }
        if small_button(&mut ui_row, "跳到此版本编辑", true)
            .on_hover_text(
                "把编辑位置移动到此历史版本（不新增历史边）；只想看看请点左侧「退出预览」或 Esc",
            )
            .clicked()
        {
            let target = pin;
            self.preview_node = None;
            let result = self.session.jump_to(self.displayed_pin, target);
            if result.is_ok() {
                self.displayed_pin = self.session.history_pin();
                self.sync_after_history_change();
            }
            self.report_edit(result, "已跳到所选历史版本继续编辑（未新增历史边）", ctx);
        }
    }

    fn draw_roll_toolbar(&mut self, ui: &mut egui::Ui, rect: Rect, ctx: &egui::Context) {
        ui.painter().rect_filled(rect, 0.0, PANEL_BG);
        ui.painter().line_segment(
            [
                Pos2::new(rect.left(), rect.bottom() - 0.5),
                Pos2::new(rect.right(), rect.bottom() - 0.5),
            ],
            Stroke::new(1.0, BORDER_SUBTLE),
        );
        // 三档宽度自适应，保证窗口最小宽度 1120（中央区 566 逻辑点）时仍不重叠：
        // full: >=800，compact: 660..800（去快捷键角标与「吸附」字样），tiny: <660（收起对半拆/合并小按钮）。
        let w = rect.width();
        let compact = w < 800.0;
        let tiny = w < 660.0;
        let margin_x = if compact { 5.0 } else { 8.0 };
        let gap = if compact { 4.0 } else { 5.0 };
        let mut row = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect.shrink2(Vec2::new(margin_x, 3.0)))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        row.spacing_mut().item_spacing.x = gap;

        for (tool, icon, label, shortcut, tip) in [
            (
                ToolMode::Select,
                Icon::Select,
                "选择",
                "V",
                "选择工具（V）· Shift 加选",
            ),
            (
                ToolMode::DrawPitch,
                Icon::Pencil,
                "手绘",
                "B",
                "手绘音高工具（B）· 在音符上拖动写出弯音",
            ),
            (
                ToolMode::Split,
                Icon::Split,
                "拆分",
                "S",
                "拆分工具（S）· 悬停看切点，点击拆分",
            ),
        ] {
            let tresp = tool_button(
                &mut row,
                icon,
                label,
                shortcut,
                self.tool == tool,
                tip,
                !compact,
            );
            let key = match tool {
                ToolMode::Select => "tool_select",
                ToolMode::DrawPitch => "tool_draw",
                ToolMode::Split => "tool_split",
            };
            self.ui_hit_rects.insert(key.to_owned(), tresp.rect);
            if tresp.clicked() {
                self.tool = tool;
            }
        }

        if !tiny {
            row.separator();
            let rs = small_button(
                &mut row,
                "对半拆",
                self.selected.len() == 1 && self.preview_node.is_none(),
            )
            .on_hover_text("在选中音符中点拆分（有手调时先出预检）");
            self.ui_hit_rects.insert("split_btn".to_owned(), rs.rect);
            if rs.clicked() {
                self.split_selected_midpoint(ctx);
            }
            let rm = small_button(
                &mut row,
                "合并",
                !self.selected.is_empty() && self.preview_node.is_none(),
            )
            .on_hover_text("合并所选相邻音符；单选时与下一相邻音符合并（M）");
            self.ui_hit_rects.insert("merge_btn".to_owned(), rm.rect);
            if rm.clicked() {
                self.merge_selection_or_next(ctx);
            }
        }

        row.separator();
        if !compact {
            row.label(rich("吸附", 11.0, TEXT_MUTED));
        }
        egui::ComboBox::from_id_salt("snap_combo")
            .selected_text(rich(snap_label(self.snap), 11.5, TEXT_PRIMARY))
            .width(if compact { 52.0 } else { 58.0 })
            .show_ui(&mut row, |ui| {
                for tick in [60u64, 120, 240, 480] {
                    ui.selectable_value(&mut self.snap, tick, snap_label(tick));
                }
            });

        if button_styled(&mut row, "调内", self.scale_highlight, true, false)
            .on_hover_text("调式内音高行高亮（D 大调）· 时间轴网格吸附见左侧下拉")
            .clicked()
        {
            self.scale_highlight = !self.scale_highlight;
        }

        row.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = gap;
            let hbtn = button_styled(
                ui,
                if compact {
                    "历史".to_owned()
                } else {
                    format!("历史 ({})", self.session.history_nodes().len())
                },
                self.history_open,
                true,
                false,
            )
            .on_hover_text(format!(
                "打开/收起时光机胶片抽屉（共 {} 个历史版本）",
                self.session.history_nodes().len()
            ));
            self.ui_hit_rects
                .insert("history_btn".to_owned(), hbtn.rect);
            if hbtn.clicked() {
                self.history_open = !self.history_open;
            }
            if button_styled(
                ui,
                if compact { "诊断" } else { "开发者" },
                self.developer_mode,
                true,
                false,
            )
            .on_hover_text("显示手调摘要短码、版本编号与原始校验计数")
            .clicked()
            {
                self.developer_mode = !self.developer_mode;
            }
            if small_button(ui, "+", true)
                .on_hover_text("放大横向时间轴（也可 Ctrl+滚轮）")
                .clicked()
            {
                self.auto_fit_view = false;
                self.px_per_beat = (self.px_per_beat * 1.18).clamp(24.0, 240.0);
            }
            ui.label(rich(
                format!("{}%", (self.px_per_beat / 76.0 * 100.0).round() as i32),
                11.0,
                TEXT_MUTED,
            ))
            .on_hover_text("横向缩放百分比（Ctrl+滚轮围绕鼠标位置缩放）");
            if small_button(ui, "-", true)
                .on_hover_text("缩小横向时间轴（也可 Ctrl+滚轮）")
                .clicked()
            {
                self.auto_fit_view = false;
                self.px_per_beat = (self.px_per_beat / 1.18).clamp(24.0, 240.0);
            }
            if icons::icon_button(ui, Icon::Fit, "适应乐句宽度与音高范围", true, false).clicked()
            {
                self.auto_fit_view = true;
            }
        });
    }

    fn draw_gesture_banner(&mut self, ui: &mut egui::Ui, rect: Rect, ctx: &egui::Context) {
        let Some(pending) = &self.pending_gesture else {
            return;
        };
        let risky = pending.preview.non_effective_pins_after > 0;
        let accent = if risky { HUMAN_GOLD } else { SKY };
        let p = ui.painter();
        p.rect_filled(
            rect.translate(Vec2::new(0.0, 4.0)),
            cr(8.0),
            Color32::from_rgba_unmultiplied(0, 0, 0, 110),
        );
        p.rect_filled(rect, cr(8.0), Color32::from_rgb(28, 35, 50));
        p.rect_stroke(rect, cr(8.0), Stroke::new(1.2, accent), StrokeKind::Inside);
        p.rect_filled(
            Rect::from_min_max(
                Pos2::new(rect.left() + 1.0, rect.top() + 8.0),
                Pos2::new(rect.left() + 4.0, rect.bottom() - 8.0),
            ),
            0.0,
            accent,
        );

        let text_rect = Rect::from_min_max(
            rect.left_top(),
            Pos2::new(rect.right() - 228.0, rect.bottom()),
        )
        .shrink2(Vec2::new(14.0, 0.0));
        let tp = p.with_clip_rect(text_rect);
        tp.text(
            Pos2::new(text_rect.left(), rect.top() + 16.0),
            Align2::LEFT_CENTER,
            format!("操作影响预览 · 尚未修改乐谱（{}）", pending.title),
            semi_font(12.0),
            accent,
        );
        let summary = if pending.preview.pins_before == 0 {
            "当前轨道还没有手调 · 确认后仅记录结构修改".to_owned()
        } else {
            let total = pending.preview.pins_before;
            let paused = pending.preview.non_effective_pins_after.min(total);
            let ok = total - paused;
            format!("共 {total} 笔手调：{ok} 笔不受影响，{paused} 笔将暂停发声")
        };
        tp.text(
            Pos2::new(text_rect.left(), rect.top() + 38.0),
            Align2::LEFT_CENTER,
            summary,
            semi_font(12.5),
            TEXT_PRIMARY,
        );
        tp.text(
            Pos2::new(text_rect.left(), rect.top() + 57.0),
            Align2::LEFT_CENTER,
            if risky {
                "原数据不截断、不删除；执行后可在对账单逐项确认"
            } else {
                "纯函数预演结果，点确认后才会写入乐谱"
            },
            sans_font(11.0),
            TEXT_SECONDARY,
        );

        let confirm_label = match &pending.request {
            parhelion_app::GestureRequest::Merge { .. } => {
                if risky {
                    "仍要合并并查看对账"
                } else {
                    "确认合并"
                }
            }
            parhelion_app::GestureRequest::Split { .. } => {
                if risky {
                    "仍要拆分并查看影响"
                } else {
                    "确认拆分"
                }
            }
            parhelion_app::GestureRequest::DragAcross { .. } => "确认移动",
        };
        let btn_rect = Rect::from_min_max(
            Pos2::new(rect.right() - 220.0, rect.top()),
            rect.right_bottom(),
        );
        let mut row = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(btn_rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        row.set_clip_rect(btn_rect);
        row.spacing_mut().item_spacing.x = 8.0;
        let rc = button_styled(&mut row, confirm_label, true, true, true);
        self.ui_hit_rects
            .insert("preflight_confirm".to_owned(), rc.rect);
        if rc.clicked() {
            self.confirm_pending_gesture(ctx);
        }
        let rx = small_button(&mut row, "取消", true);
        self.ui_hit_rects
            .insert("preflight_cancel".to_owned(), rx.rect);
        if rx.clicked() {
            self.pending_gesture = None;
        }
    }

    fn draw_ruler(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        geom: &TimelineGeom,
        ctx: &egui::Context,
        snap: &SessionSnapshot,
    ) {
        let painter = ui.painter().clone();
        painter.rect_filled(rect, 0.0, PANEL_BG);
        painter.line_segment(
            [
                Pos2::new(rect.left(), rect.bottom() - 0.5),
                Pos2::new(rect.right(), rect.bottom() - 0.5),
            ],
            Stroke::new(1.0, BORDER_SUBTLE),
        );
        let gutter = Rect::from_min_max(rect.left_top(), Pos2::new(geom.left, rect.bottom()));
        painter.rect_filled(gutter, 0.0, PANEL_BG);
        painter.line_segment(
            [
                Pos2::new(geom.left - 0.5, rect.top()),
                Pos2::new(geom.left - 0.5, rect.bottom()),
            ],
            Stroke::new(1.0, BORDER_SUBTLE),
        );
        painter.text(
            gutter.center(),
            Align2::CENTER_CENTER,
            "小节 · 拍",
            sans_font(10.5),
            TEXT_MUTED,
        );

        let clip = Rect::from_min_max(
            Pos2::new(geom.left, rect.top()),
            Pos2::new(geom.right, rect.bottom()),
        );
        let p = painter.with_clip_rect(clip);
        let tick_start = geom.x_to_tick(geom.left).floor() as i64;
        let tick_end = geom.x_to_tick(geom.right).ceil() as i64;

        // 标尺只标小节号（1 2 3…），拍位置用小刻度线表达，避免一排 `2 3 4` 误读。
        let beat_step: i64 = if geom.px_per_tick * 480.0 >= 30.0 {
            480
        } else {
            960
        };
        let first_beat = (tick_start.max(0) / beat_step) * beat_step;
        for tick in (first_beat..=tick_end.max(0)).step_by(beat_step as usize) {
            let x = geom.tick_to_x(tick as f64).round();
            let bar_line = tick % 1920 == 0;
            p.line_segment(
                [
                    Pos2::new(
                        x,
                        if bar_line {
                            rect.top() + 20.0
                        } else {
                            rect.bottom() - 7.0
                        },
                    ),
                    Pos2::new(x, rect.bottom()),
                ],
                Stroke::new(1.0, if bar_line { GRID_BAR } else { GRID_BEAT }),
            );
            if bar_line {
                p.text(
                    Pos2::new(x + 6.0, rect.top() + 14.0),
                    Align2::LEFT_CENTER,
                    format!("{}", tick / 1920 + 1),
                    semi_font(12.5),
                    TEXT_PRIMARY,
                );
            }
        }

        if geom.px_per_tick * self.snap as f32 >= 14.0 {
            let sub = self.snap.max(60) as i64;
            let start_sub = (tick_start.max(0) / sub) * sub;
            for tick in (start_sub..=tick_end.max(0)).step_by(sub as usize) {
                if tick % 480 == 0 {
                    continue;
                }
                let x = geom.tick_to_x(tick as f64).round();
                p.line_segment(
                    [
                        Pos2::new(x, rect.bottom() - 4.0),
                        Pos2::new(x, rect.bottom()),
                    ],
                    Stroke::new(1.0, BORDER_CONTROL.gamma_multiply(0.5)),
                );
            }
        }

        // 全局 tempo 事件只在标尺下缘画小菱形标记，不压小节与拍数字。
        for event in &snap.timeline.tempo_events {
            let x = geom.tick_to_x(event.tick as f64).round();
            if x < geom.left - 6.0 || x > geom.right + 6.0 {
                continue;
            }
            let cy = rect.bottom() - 5.0;
            let diamond = vec![
                Pos2::new(x, cy - 3.5),
                Pos2::new(x + 3.5, cy),
                Pos2::new(x, cy + 3.5),
                Pos2::new(x - 3.5, cy),
            ];
            p.add(Shape::convex_polygon(diamond, SKY, Stroke::NONE));
        }

        let hit_rect = Rect::from_min_max(
            Pos2::new(geom.left, rect.top()),
            Pos2::new(geom.right, rect.bottom()),
        );
        let hit = ui.interact(
            hit_rect,
            ui.id().with("ruler_seek"),
            Sense::click_and_drag(),
        );
        if (hit.clicked() || hit.dragged())
            && let Some(pos) = ui.input(|i| i.pointer.interact_pos())
        {
            let tick = (geom.x_to_tick(pos.x) / 60.0).round().max(0.0) * 60.0;
            self.cursor_tick = tick as u64;
            if self.player.state() != PlaybackState::Idle {
                self.player.stop();
                self.was_playing = false;
                self.toggle_playback(ctx);
            }
        }

        let play_tick = self.playhead_tick().unwrap_or(self.cursor_tick as f64);
        let px = geom.tick_to_x(play_tick).round();
        if px >= geom.left && px <= geom.right {
            painter.line_segment(
                [
                    Pos2::new(px, rect.top() + 5.0),
                    Pos2::new(px, rect.bottom()),
                ],
                Stroke::new(1.4, PLAYHEAD),
            );
            let tri = vec![
                Pos2::new(px - 4.5, rect.top()),
                Pos2::new(px + 4.5, rect.top()),
                Pos2::new(px, rect.top() + 5.5),
            ];
            painter.add(Shape::convex_polygon(tri, PLAYHEAD, Stroke::NONE));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_piano_roll(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        geom: &TimelineGeom,
        ctx: &egui::Context,
        snap: &SessionSnapshot,
        track_notes: &[NoteView],
        check: &parhelion_app::PinCheckReport,
        curves: &curve::DisplayCurves,
    ) {
        let painter = ui.painter().clone();
        let row_h = (rect.height() / 18.0).clamp(15.0, 32.0);
        let top_pitch = self.top_pitch_f();
        let roll_top = rect.top();
        let timeline_rect = Rect::from_min_max(
            Pos2::new(geom.left, rect.top()),
            Pos2::new(geom.right, rect.bottom()),
        );
        let tp = painter.with_clip_rect(timeline_rect);

        let mut pitch = top_pitch.ceil() as i64;
        loop {
            let y_row = roll_top + (top_pitch - pitch as f32) * row_h;
            if y_row >= rect.bottom() {
                break;
            }
            let row_rect = Rect::from_min_max(
                Pos2::new(geom.left, y_row),
                Pos2::new(geom.right, (y_row + row_h).min(rect.bottom())),
            );
            let scale_row = self.scale_highlight && in_scale(pitch);
            let color = match (pitch.rem_euclid(2) == 0, scale_row) {
                (true, true) => ROW_SCALE_DARK,
                (false, true) => ROW_SCALE_LIGHT,
                (true, false) => ROW_DARK,
                (false, false) => ROW_LIGHT,
            };
            let color = if self.scale_highlight && !scale_row {
                color.gamma_multiply(0.88)
            } else {
                color
            };
            tp.rect_filled(row_rect, 0.0, color);
            pitch -= 1;
        }

        let tick_start = geom.x_to_tick(geom.left).floor() as i64;
        let tick_end = geom.x_to_tick(geom.right).ceil() as i64;
        if self.snap >= 60 && geom.px_per_tick * self.snap as f32 >= 11.0 {
            let start_sub = (tick_start.max(0) / self.snap as i64) * self.snap as i64;
            for tick in (start_sub..=tick_end.max(0)).step_by(self.snap as usize) {
                if tick % 480 != 0 {
                    let x = geom.tick_to_x(tick as f64).round();
                    tp.line_segment(
                        [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                        Stroke::new(1.0, GRID_SUB),
                    );
                }
            }
        }
        let first_beat = (tick_start.max(0) / 480) * 480;
        for beat_tick in (first_beat..=tick_end.max(0)).step_by(480usize) {
            let x = geom.tick_to_x(beat_tick as f64).round();
            let bar = beat_tick % 1920 == 0;
            tp.line_segment(
                [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                Stroke::new(1.0, if bar { GRID_BAR } else { GRID_BEAT }),
            );
        }

        let ph_tick = self.playhead_tick();
        let active_pitch = ph_tick.and_then(|t| {
            track_notes
                .iter()
                .find(|n| t >= n.start_tick as f64 && t < n.end_tick as f64)
                .map(|n| n.content.pitch)
        });

        // 键盘侧栏（固定 sticky，不随横向滚动移动）
        let gutter = Rect::from_min_max(rect.left_top(), Pos2::new(geom.left, rect.bottom()));
        painter.rect_filled(gutter, 0.0, PANEL_BG);
        let gp = painter.with_clip_rect(gutter);
        let mut pitch = top_pitch.ceil() as i64;
        loop {
            let y = roll_top + (top_pitch - pitch as f32) * row_h;
            if y >= rect.bottom() {
                break;
            }
            // 调内高亮只染卷帘行背景，不染琴键本体：白键恒亮、黑键恒深并带右缘高光。
            if !is_black_key(pitch) {
                let key_rect = Rect::from_min_max(
                    Pos2::new(rect.left() + 1.0, y),
                    Pos2::new(geom.left - 1.0, y + row_h - 0.5),
                );
                gp.rect_filled(key_rect, cr(1.5), Color32::from_rgb(213, 218, 227));
                gp.line_segment(
                    [key_rect.left_bottom(), key_rect.right_bottom()],
                    Stroke::new(1.0, Color32::from_rgb(88, 96, 112)),
                );
                if pitch.rem_euclid(12) == 0 {
                    gp.text(
                        Pos2::new(geom.left - 6.0, y + row_h * 0.5),
                        Align2::RIGHT_CENTER,
                        note_name(pitch),
                        mono_font((row_h * 0.44).clamp(9.0, 11.5)),
                        Color32::from_rgb(28, 34, 46),
                    );
                }
            } else {
                let key_rect = Rect::from_min_max(
                    Pos2::new(rect.left(), y + 0.5),
                    Pos2::new(rect.left() + KEY_GUTTER * 0.64, y + row_h * 0.92),
                );
                gp.rect_filled(key_rect, cr(1.5), Color32::from_rgb(20, 24, 33));
                gp.line_segment(
                    [key_rect.right_top(), key_rect.right_bottom()],
                    Stroke::new(1.4, Color32::from_rgb(82, 92, 112)),
                );
            }
            if active_pitch == Some(pitch) {
                gp.rect_filled(
                    Rect::from_min_max(
                        Pos2::new(geom.left - 5.0, y),
                        Pos2::new(geom.left - 1.0, y + row_h),
                    ),
                    0.0,
                    HUMAN_GOLD,
                );
            }
            pitch -= 1;
        }
        painter.line_segment(
            [
                Pos2::new(geom.left - 0.5, rect.top()),
                Pos2::new(geom.left - 0.5, rect.bottom()),
            ],
            Stroke::new(1.0, BORDER_CONTROL),
        );

        if self.show_other_tracks {
            for other in &snap.tracks {
                if other.id == self.track {
                    continue;
                }
                for note in &other.notes {
                    let r = note_rect(note, geom, roll_top, top_pitch, row_h);
                    tp.rect_filled(r, cr(2.0), Color32::from_rgba_unmultiplied(72, 92, 122, 38));
                    tp.rect_stroke(
                        r,
                        cr(2.0),
                        Stroke::new(1.0, Color32::from_rgba_unmultiplied(126, 150, 184, 64)),
                        StrokeKind::Inside,
                    );
                    if r.width() > 30.0 {
                        tp.text(
                            r.center(),
                            Align2::CENTER_CENTER,
                            format!("· {}", note.content.lyric.as_deref().unwrap_or("")),
                            sans_font(10.5),
                            Color32::from_rgba_unmultiplied(167, 177, 196, 90),
                        );
                    }
                }
            }
        }

        let mut sorted_notes = track_notes.to_vec();
        sorted_notes.sort_by_key(|n| (n.start_tick, n.id.clone()));
        let mut hit_list: Vec<(Rect, String)> = Vec::new();

        // 只有真实渲染过的 peaks 才画波形参考；在填充之后、曲线之前绘制。
        let real_peaks = self.player.peaks();
        let use_real_peaks = !real_peaks.is_empty()
            && self.preview_node.is_none()
            && self.player.last_start_tick() == 0;
        let wave_color = Color32::from_rgba_unmultiplied(186, 206, 236, 78);

        for note in &sorted_notes {
            let r = note_rect(note, geom, roll_top, top_pitch, row_h);
            let selected = self.preview_node.is_none() && self.selected.contains(&note.id);
            let dimmed_by_drag = self
                .note_drag
                .as_ref()
                .is_some_and(|d| d.note_id == note.id && d.track_id == self.track);

            let mut fill = if selected {
                NOTE_SELECTED_FILL
            } else {
                NOTE_FILL
            };
            if dimmed_by_drag {
                fill = NOTE_FILL.gamma_multiply(0.55);
            } else if ph_tick
                .is_some_and(|t| t >= note.start_tick as f64 && t < note.end_tick as f64)
            {
                fill = Color32::from_rgb(62, 120, 192);
            }
            if selected {
                tp.rect_filled(
                    r.expand(2.0),
                    cr(6.5),
                    Color32::from_rgba_unmultiplied(104, 178, 242, 42),
                );
            }
            tp.rect_filled(r, cr(5.0), fill);
            // 顶部极细镜面高光带，赋予音符玻璃质感与纵深层次。
            if r.width() > 8.0 && r.height() > 6.0 {
                let spec = Rect::from_min_max(
                    Pos2::new(r.left() + 3.0, r.top() + 1.0),
                    Pos2::new(r.right() - 3.0, r.top() + 2.5),
                );
                tp.rect_filled(
                    spec,
                    cr(1.0),
                    Color32::from_rgba_unmultiplied(186, 224, 255, if selected { 95 } else { 52 }),
                );
            }
            tp.rect_stroke(
                r,
                cr(5.0),
                Stroke::new(
                    if selected { 1.5 } else { 1.0 },
                    if selected {
                        SELECTION
                    } else {
                        NOTE_BORDER.gamma_multiply(0.78)
                    },
                ),
                StrokeKind::Inside,
            );

            if use_real_peaks {
                let inner = r.shrink2(Vec2::new(4.0, 5.0));
                if inner.height() > 6.0 && inner.width() > 4.0 {
                    let wp = tp.with_clip_rect(inner);
                    let bars = ((inner.width() / 4.0).round() as usize).clamp(4, 80);
                    let beat_sec = 60.0 / self.playback_bpm();
                    let t0 = LEAD_IN_SEC + note.start_tick as f64 / TPQN_F * beat_sec;
                    let t1 = LEAD_IN_SEC + note.end_tick as f64 / TPQN_F * beat_sec;
                    let dur = self.player.last_duration_sec().max(0.01);
                    for i in 0..bars {
                        let frac = (i as f32 + 0.5) / bars as f32;
                        let t = t0 + (t1 - t0) * f64::from(frac);
                        let idx = ((t / dur) * real_peaks.len() as f64) as usize;
                        let amp = real_peaks.get(idx).copied().unwrap_or(0.0);
                        let half_h = (amp * inner.height() * 0.44).max(0.6);
                        let x = inner.left() + inner.width() * frac;
                        wp.line_segment(
                            [
                                Pos2::new(x, r.center().y - half_h),
                                Pos2::new(x, r.center().y + half_h),
                            ],
                            Stroke::new(2.0, wave_color),
                        );
                    }
                }
            }

            // 音符右上角只标「非生效」状态小图标（不再画误导成弯音的金顶线）。
            if let Some(pin) = check
                .pins_for_note(&note.id)
                .into_iter()
                .find(|p| p.status != PinStatus::Effective)
            {
                let (glyph, color) = match pin.status {
                    PinStatus::NeedsReview => (Glyph::Pending, SAND),
                    PinStatus::Inapplicable => (Glyph::Degrade, CORAL),
                    PinStatus::Paused => (Glyph::Paused, SAND),
                    PinStatus::Effective => (Glyph::Keep, SKY),
                };
                draw_glyph(
                    &tp,
                    Pos2::new(r.right() - 8.5, r.top() + 8.0),
                    3.0,
                    glyph,
                    color,
                );
            }

            hit_list.push((r, note.id.clone()));
        }

        // 连音桥接：延续音符与主字之间缝桥接 + 底部连音线，读作同一字的延伸而非独立加减号。
        for pair in sorted_notes.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            if !b.content.melisma_flag {
                continue;
            }
            let ra = note_rect(a, geom, roll_top, top_pitch, row_h);
            let rb = note_rect(b, geom, roll_top, top_pitch, row_h);
            let seam_x0 = ra.right() - 1.0;
            let seam_x1 = rb.left() + 1.0;
            if (seam_x1 - seam_x0).abs() < 4.0
                && (ra.center().y - rb.center().y).abs() < row_h * 0.5
            {
                let y0 = ra.top().min(rb.top()) + 2.0;
                let y1 = ra.bottom().max(rb.bottom()) - 2.0;
                tp.rect_filled(
                    Rect::from_min_max(
                        Pos2::new(seam_x0.min(seam_x1), y0),
                        Pos2::new(seam_x0.max(seam_x1), y1),
                    ),
                    0.0,
                    NOTE_FILL,
                );
            }
            let bridge_y = ra.bottom().max(rb.bottom()) + 2.0;
            tp.line_segment(
                [
                    Pos2::new(ra.left() + 6.0, bridge_y),
                    Pos2::new(rb.right() - 6.0, bridge_y),
                ],
                Stroke::new(1.8, SKY.gamma_multiply(0.75)),
            );
        }

        if self.show_base_curve {
            for pts in segments_in_view(&curves.base_segments, geom, |m| {
                pitch_to_y_f(m, roll_top, top_pitch, row_h)
            }) {
                draw_glow_polyline(&tp, &pts, CURVE_BASE.gamma_multiply(0.78), 1.4, 38);
            }
        }

        if self.show_final_curve && curves.has_effective_human {
            let effective_notes: Vec<String> = check
                .lowered_pitch_offsets
                .iter()
                .map(|(id, _)| id.clone())
                .chain(check.lowered_score_pitch.iter().map(|(id, _)| id.clone()))
                .collect();
            for seg in &curves.final_segments {
                let Some((first_tick, _)) = seg.first() else {
                    continue;
                };
                let belongs = effective_notes.iter().any(|id| {
                    track_notes
                        .iter()
                        .find(|n| &n.id == id)
                        .is_some_and(|n| (n.start_tick as f64 - *first_tick).abs() < 0.01)
                });
                let pts: Vec<Pos2> = seg
                    .iter()
                    .map(|(t, m)| {
                        Pos2::new(
                            geom.tick_to_x(*t),
                            pitch_to_y_f(*m, roll_top, top_pitch, row_h),
                        )
                    })
                    .collect();
                if pts.len() >= 2 {
                    if belongs {
                        draw_glow_polyline(&tp, &pts, HUMAN_GOLD, 2.5, 76);
                    } else {
                        draw_glow_polyline(&tp, &pts, HUMAN_GOLD.gamma_multiply(0.82), 1.8, 42);
                    }
                }
            }
            for (_, pts) in &check.lowered_pitch_offsets {
                for p in pts {
                    if let Some(m) = curves.final_at(p.tick as f64) {
                        let pos = Pos2::new(
                            geom.tick_to_x(p.tick as f64),
                            pitch_to_y_f(m, roll_top, top_pitch, row_h),
                        );
                        tp.circle_filled(
                            pos,
                            7.0,
                            Color32::from_rgba_unmultiplied(255, 214, 102, 42),
                        );
                        tp.circle_filled(pos, 4.6, WELL_BG);
                        tp.circle_filled(pos, 3.2, HUMAN_GOLD);
                    }
                }
            }
        }

        // 未生效手调幽灵虚线：用与有效曲线相同的 offset_value_at 求值，平滑且形状真实。
        for pin in &check.pins {
            if pin.status == PinStatus::Effective || pin.points.is_empty() {
                continue;
            }
            let Some(note) = track_notes.iter().find(|n| n.id == pin.note_id) else {
                continue;
            };
            let base_color = match pin.status {
                PinStatus::Inapplicable => CORAL,
                PinStatus::NeedsReview => SAND,
                _ => TEXT_MUTED,
            };
            let dim_k = if self.explain_anim.is_some() {
                0.45
            } else {
                1.0
            };
            let color = base_color.gamma_multiply(dim_k);
            let tpqn = self.session.snapshot().timeline.tpqn.max(1);
            let beat_sec = 60.0 / self.project_bpm();
            let ghost_track =
                curve::ghost_offset_track(note, &pin.points, tpqn, self.project_bpm());
            let max_pt_tick = pin
                .points
                .iter()
                .map(|p| note.start_tick as f64 + p.offset_tick.max(0) as f64)
                .fold(note.end_tick as f64, f64::max);
            let sample_end = max_pt_tick.max(note.end_tick as f64);
            let base_at_ext = |tk: f64| {
                curves
                    .base_at(tk)
                    .or_else(|| curves.base_at(note.end_tick as f64 - 1.0))
                    .unwrap_or(note.content.pitch as f32)
            };
            let mut sample_ticks: Vec<f64> = Vec::new();
            let mut tick = note.start_tick as f64;
            while tick <= sample_end {
                sample_ticks.push(tick);
                tick += 4.0;
            }
            for p in &pin.points {
                let rt = (note.start_tick as f64 + p.offset_tick.max(0) as f64)
                    .clamp(note.start_tick as f64, sample_end);
                sample_ticks.push(rt);
            }
            sample_ticks.sort_by(|a, b| a.total_cmp(b));
            sample_ticks.dedup_by(|a, b| (*a - *b).abs() < 0.05);
            // 采样时间用 ghost_track 的全局秒域（start_sec + 相对音符秒），不再误传局部秒导致恒 0。
            let curve_pts: Vec<Pos2> = sample_ticks
                .iter()
                .map(|&tk| {
                    let t_sec = ghost_track.start_sec
                        + ((tk - note.start_tick as f64) / tpqn as f64) * beat_sec;
                    let m = base_at_ext(tk) + curve::offset_value_at(&ghost_track, t_sec);
                    Pos2::new(
                        geom.tick_to_x(tk),
                        pitch_to_y_f(m, roll_top, top_pitch, row_h),
                    )
                })
                .collect();
            draw_poly_or_dashed(&tp, &curve_pts, Stroke::new(1.8, color), true);
            for p in &pin.points {
                let raw_tick = (note.start_tick as f64 + p.offset_tick as f64).min(sample_end);
                let t_sec = ghost_track.start_sec
                    + ((raw_tick - note.start_tick as f64) / tpqn as f64) * beat_sec;
                let m = base_at_ext(raw_tick) + curve::offset_value_at(&ghost_track, t_sec);
                let pos = Pos2::new(
                    geom.tick_to_x(note.start_tick as f64 + p.offset_tick as f64),
                    pitch_to_y_f(m, roll_top, top_pitch, row_h),
                );
                tp.circle_filled(pos, 4.2, WELL_BG);
                tp.circle_stroke(
                    pos,
                    3.5,
                    Stroke::new(1.5, base_color.gamma_multiply(0.85 * dim_k)),
                );
            }
            let note_right_x = geom.tick_to_x(note.end_tick as f64);
            let span = (note.end_tick - note.start_tick) as i64;
            let overflow_pts: Vec<LocalPoint> = pin
                .points
                .iter()
                .filter(|p| p.offset_tick > span)
                .copied()
                .collect();
            if !overflow_pts.is_empty() {
                let note_top_y =
                    pitch_to_y_f(note.content.pitch as f32, roll_top, top_pitch, row_h)
                        - row_h * 0.5;
                tp.line_segment(
                    [
                        Pos2::new(note_right_x, note_top_y - 4.0),
                        Pos2::new(note_right_x, note_top_y + row_h + 4.0),
                    ],
                    Stroke::new(1.5, CORAL),
                );
                let max_local = overflow_pts
                    .iter()
                    .map(|p| p.offset_tick)
                    .max()
                    .unwrap_or(span);
                let last_x = geom.tick_to_x((note.start_tick as i64 + max_local) as f64);
                let dim_y = (note_top_y - 20.0).max(roll_top + 14.0);
                let line_col = CORAL.gamma_multiply(0.95);
                // 尺寸界线 + 双箭头横线（把超出的 tick 距离明确画出来）。
                for x in [note_right_x, last_x] {
                    tp.line_segment(
                        [Pos2::new(x, dim_y - 5.0), Pos2::new(x, dim_y + 6.0)],
                        Stroke::new(1.1, line_col),
                    );
                }
                tp.line_segment(
                    [Pos2::new(note_right_x, dim_y), Pos2::new(last_x, dim_y)],
                    Stroke::new(1.3, line_col),
                );
                if last_x > note_right_x + 8.0 {
                    let ah = 4.5;
                    tp.add(Shape::convex_polygon(
                        vec![
                            Pos2::new(note_right_x, dim_y),
                            Pos2::new(note_right_x + ah, dim_y - 2.6),
                            Pos2::new(note_right_x + ah, dim_y + 2.6),
                        ],
                        line_col,
                        Stroke::NONE,
                    ));
                    tp.add(Shape::convex_polygon(
                        vec![
                            Pos2::new(last_x, dim_y),
                            Pos2::new(last_x - ah, dim_y - 2.6),
                            Pos2::new(last_x - ah, dim_y + 2.6),
                        ],
                        line_col,
                        Stroke::NONE,
                    ));
                }
                let over_tick = max_local - span;
                let ms = over_tick as f64 * 60_000.0 / (self.project_bpm() * tpqn as f64);
                let label = format!("超出 {over_tick} tick（{ms:.0} ms）");
                let label_center = Pos2::new(
                    ((note_right_x + last_x) * 0.5).max(note_right_x + 52.0),
                    (dim_y - 16.0).max(roll_top + 11.0),
                );
                let tag_rect = Rect::from_center_size(label_center, Vec2::new(142.0, 20.0));
                tp.rect_filled(tag_rect, cr(4.0), CORAL_BG);
                tp.rect_stroke(
                    tag_rect,
                    cr(4.0),
                    Stroke::new(1.0, CORAL.gamma_multiply(0.8)),
                    StrokeKind::Inside,
                );
                text_center(&tp, tag_rect, &label, sans_font(10.5), CORAL);
            } else if pin.status == PinStatus::NeedsReview
                && !self.explain_anim.as_ref().is_some_and(|a| {
                    self.receipt_plan
                        .as_ref()
                        .and_then(|p| p.items.get(a.item_index))
                        .is_some_and(|it| it.note_id == pin.note_id)
                })
                && let Some(mid) = curve_pts.get(curve_pts.len() / 2)
            {
                let tag_rect =
                    Rect::from_center_size(*mid + Vec2::new(0.0, -20.0), Vec2::new(122.0, 21.0));
                tp.rect_filled(tag_rect, cr(4.0), WELL_BG);
                tp.rect_stroke(
                    tag_rect,
                    cr(4.0),
                    Stroke::new(1.0, SAND.gamma_multiply(0.8)),
                    StrokeKind::Inside,
                );
                text_center(&tp, tag_rect, "待确认 · 暂停发声", sans_font(10.5), SAND);
            }
        }

        // 拖动 ghost
        if let Some(drag) = &self.note_drag
            && let Some(orig) = track_notes.iter().find(|n| n.id == drag.note_id)
        {
            let ghost_note = NoteView {
                id: orig.id.clone(),
                start_tick: drag.preview_start,
                end_tick: drag.preview_end,
                content: NoteContent {
                    pitch: drag.preview_pitch,
                    ..orig.content()
                },
            };
            let gr = note_rect(&ghost_note, geom, roll_top, top_pitch, row_h);
            let overlaps = track_notes.iter().any(|other| {
                other.id != drag.note_id
                    && note_span_overlap(
                        other.start_tick,
                        other.end_tick,
                        drag.preview_start,
                        drag.preview_end,
                    )
            });
            let border_color = if overlaps { CORAL } else { HUMAN_GOLD };
            tp.rect_filled(
                gr,
                cr(2.0),
                Color32::from_rgba_unmultiplied(255, 217, 112, 42),
            );
            tp.rect_stroke(
                gr,
                cr(2.0),
                Stroke::new(2.0, border_color),
                StrokeKind::Inside,
            );
            let label = if overlaps {
                "与相邻音符重叠 · 松手将被拒绝（工程不变）".to_owned()
            } else {
                format!(
                    "{} · {}–{} tick",
                    note_name(drag.preview_pitch),
                    drag.preview_start,
                    drag.preview_end
                )
            };
            let tag_rect = Rect::from_min_size(
                Pos2::new(gr.left(), (gr.top() - 24.0).max(rect.top() + 2.0)),
                Vec2::new(
                    (label.chars().count() as f32 * 11.0 + 16.0).max(170.0),
                    21.0,
                ),
            );
            tp.rect_filled(tag_rect, cr(3.0), WELL_BG);
            tp.rect_stroke(
                tag_rect,
                cr(3.0),
                Stroke::new(1.0, border_color),
                StrokeKind::Inside,
            );
            text_center(&tp, tag_rect, &label, sans_font(10.5), TEXT_PRIMARY);
        }

        if let Some(stroke) = &self.curve_stroke
            && !stroke.from_lane
            && let Some(note) = track_notes.iter().find(|n| n.id == stroke.note_id)
        {
            let simplified = simplify_points(&stroke.points, 50.0, 24);
            let pts: Vec<Pos2> = simplified
                .iter()
                .map(|p| {
                    let tick = note.start_tick as f64 + p.offset_tick as f64;
                    let m = curves.base_at(tick).unwrap_or(note.content.pitch as f32)
                        + p.value_milli as f32 / 1000.0;
                    Pos2::new(
                        geom.tick_to_x(tick),
                        pitch_to_y_f(m, roll_top, top_pitch, row_h),
                    )
                })
                .collect();
            draw_poly_or_dashed(&tp, &pts, Stroke::new(2.6, HUMAN_GOLD), false);
            for pos in &pts {
                tp.circle_filled(*pos, 2.5, HUMAN_GOLD);
            }
        }

        // 歌词标签统一画在曲线之后，避免弯音盖住字；连音延续按 SVS 惯例显示短横而非重复汉字。
        for note in &sorted_notes {
            let r = note_rect(note, geom, roll_top, top_pitch, row_h);
            let r_clipped = r.intersect(timeline_rect);
            if r_clipped.width() < 4.0 {
                continue;
            }
            let center_x = (r.left().max(geom.left) + r.right().min(geom.right)) * 0.5;
            let lyric_y = r.bottom() - 9.5;
            let ltp = tp.with_clip_rect(r.shrink2(Vec2::new(2.0, 1.5)));
            let (ltxt, lfont, lcol) = if note.content.melisma_flag {
                ("–".to_owned(), sans_font(15.0), TEXT_SECONDARY)
            } else {
                let s = note
                    .content
                    .lyric
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("—");
                let fs = if r.width() >= 24.0 { 15.0 } else { 11.5 };
                (s.to_owned(), lyric_font(fs), TEXT_PRIMARY)
            };
            let ltw = ltp
                .layout_no_wrap(ltxt.clone(), lfont.clone(), lcol)
                .size()
                .x;
            let lr =
                Rect::from_center_size(Pos2::new(center_x, lyric_y), Vec2::new(ltw + 7.0, 18.0));
            ltp.rect_filled(
                lr,
                cr(3.0),
                Color32::from_rgba_unmultiplied(16, 23, 36, 188),
            );
            ltp.text(
                Pos2::new(center_x, lyric_y),
                Align2::CENTER_CENTER,
                ltxt,
                lfont,
                lcol,
            );
        }

        // 前发声尾翼：严格按声母真实区间 [t0, t1] 画成主音符左侧的低半高半透明影区（不像小音符）。
        let mut pre_tips: Vec<(Rect, String)> = Vec::new();
        let pre_ipa_mode = self.phoneme_ipa_mode;
        for note in &sorted_notes {
            if note.content.melisma_flag {
                continue;
            }
            let r = note_rect(note, geom, roll_top, top_pitch, row_h);
            let tokens = self
                .phoneme_cache
                .get(&note.id)
                .cloned()
                .unwrap_or_else(|| phonetics::note_tokens(note));
            let Some(spans) = self.token_timing_map.get(&note.id) else {
                continue;
            };
            if spans.len() != tokens.len() {
                continue;
            }
            let mut pre_s = note.start_tick as f64;
            let mut pre_e = 0.0f64;
            let mut onset_label = String::new();
            for (i, tok) in tokens.iter().enumerate() {
                if tok.role != SegmentRole::Onset {
                    continue;
                }
                let sp = &spans[i];
                if onset_label.is_empty() {
                    onset_label = if pre_ipa_mode {
                        tok.ipa_label()
                    } else {
                        tok.pinyin_label()
                    };
                }
                pre_s = pre_s.min(sp.t0_tick);
                pre_e = pre_e.max(sp.t1_tick);
            }
            if pre_e <= pre_s + 0.5 || pre_s >= geom.right as f64 {
                continue;
            }
            let tick_to_x_local = |tk: f64| geom.tick_to_x(tk);
            let wx0 = tick_to_x_local(pre_s).max(geom.left + 1.0);
            let wx1 = tick_to_x_local(pre_e).min(geom.right - 1.0);
            if wx1 - wx0 < 4.0 {
                continue;
            }
            let cy = r.center().y;
            let half_h = (row_h * 0.21).max(3.5);
            let band = Rect::from_min_max(Pos2::new(wx0, cy - half_h), Pos2::new(wx1, cy + half_h));
            tp.rect_filled(
                band,
                cr(3.0),
                Color32::from_rgba_unmultiplied(54, 108, 148, 72),
            );
            let hp = tp.with_clip_rect(band);
            let mut hx = band.left() - band.height();
            while hx < band.right() {
                hp.line_segment(
                    [
                        Pos2::new(hx, band.bottom()),
                        Pos2::new(hx + band.height(), band.top()),
                    ],
                    Stroke::new(0.8, SKY.gamma_multiply(0.24)),
                );
                hx += 6.0;
            }
            dashed_polyline(
                &tp,
                &[
                    band.left_top(),
                    band.right_top(),
                    band.right_bottom(),
                    band.left_bottom(),
                ],
                true,
                Stroke::new(1.0, SKY.gamma_multiply(0.55)),
                3.0,
                2.5,
            );
            if band.width() >= 44.0 {
                text_center(
                    &tp,
                    band,
                    &onset_label,
                    sans_font(10.0),
                    Color32::from_rgb(188, 224, 246),
                );
            }
            let tick_ms = 60_000.0 / (self.project_bpm() * 480.0);
            let pre_ms = (pre_e - pre_s) * tick_ms;
            let lead_ms = (note.start_tick as f64 - pre_s).max(0.0) * tick_ms;
            pre_tips.push((
                band.expand(3.0),
                format!("前发声「{onset_label}」时长约 {pre_ms:.0} ms，起点提前约 {lead_ms:.0} ms（拍点前唱）"),
            ));
        }

        // 解释动画与音符高亮：同一 1.2s 生命周期，进度与 alpha 全部来自 explain_phase。
        let now_sec = self.now_seconds(ui.ctx());
        if let Some((hl_id, started_at)) = self.highlight_note.clone() {
            let (prog, alpha) = crate::explain_phase(now_sec - started_at);
            if alpha > 0.005
                && let Some(note) = track_notes.iter().find(|n| n.id == hl_id)
            {
                let r = note_rect(note, geom, roll_top, top_pitch, row_h).expand(2.5 + prog * 3.0);
                tp.rect_stroke(
                    r,
                    cr(5.0),
                    Stroke::new(1.8, HUMAN_GOLD.gamma_multiply(alpha * 0.9)),
                    StrokeKind::Outside,
                );
            }
        }

        if let Some(anim) = self.explain_anim.as_ref()
            && let Some(plan) = self.receipt_plan.as_ref()
            && let Some(item) = plan.items.get(anim.item_index)
            && item.action == parhelion_app::RepatchAction::Redirect
            && let Some(note) = track_notes.iter().find(|n| n.id == item.note_id)
            && let Some(a) = item.duration_after.as_ref()
        {
            let (eased, alpha) = crate::explain_phase(now_sec - anim.started_at);
            if alpha > 0.005 {
                let tokens = self
                    .phoneme_cache
                    .get(&note.id)
                    .cloned()
                    .unwrap_or_else(|| phonetics::note_tokens(note));
                let span_pair = self
                    .token_timing_map
                    .get(&note.id)
                    .and_then(|ts| ts.iter().find(|t| t.index == a.index))
                    .map(|t| (t.t0_tick, t.t1_tick))
                    .or_else(|| {
                        phonetics::segment_tick_ranges_with_weights(
                            note.start_tick,
                            note.end_tick,
                            &tokens,
                            Some(&[(a.index, a.duration_tick)]),
                            self.token_dur_map.get(&note.id).map(Vec::as_slice),
                        )
                        .get(a.index as usize)
                        .map(|(s, e)| (*s as f64, *e as f64))
                    });
                if let Some((seg_s, seg_e)) = span_pair
                    && seg_e > seg_s
                {
                    let r = note_rect(note, geom, roll_top, top_pitch, row_h);
                    let xs0 = geom.tick_to_x(seg_s);
                    let xs1 = geom.tick_to_x(seg_e);
                    let seg_rect = Rect::from_min_max(
                        Pos2::new(xs0, r.top()),
                        Pos2::new(xs1.max(xs0 + 4.0), r.bottom()),
                    );
                    tp.rect_filled(seg_rect, cr(2.0), HUMAN_GOLD.gamma_multiply(alpha * 0.16));
                    tp.rect_stroke(
                        seg_rect,
                        cr(2.0),
                        Stroke::new(1.4, HUMAN_GOLD.gamma_multiply(alpha * 0.85)),
                        StrokeKind::Inside,
                    );

                    let from_x = (r.right() - 6.0).min(geom.right - 6.0);
                    let to_x = ((xs0 + xs1) * 0.5).clamp(geom.left + 6.0, geom.right - 6.0);
                    let tag_y = (r.top() - 28.0).max(rect.top() + 12.0);
                    let base_y = tag_y + 12.0;
                    let target_y = (r.top() + r.bottom()) * 0.5 - 4.0;
                    let pos_at = |u: f32| {
                        Pos2::new(
                            from_x + (to_x - from_x) * u,
                            base_y + (target_y - base_y) * u - (4.0 * u * (1.0 - u)) * 24.0,
                        )
                    };
                    let steps = ((eased * 24.0).round() as usize).max(1);
                    let mut trail = Vec::with_capacity(steps + 1);
                    for k in 0..=steps {
                        trail.push(pos_at(eased * k as f32 / steps as f32));
                    }
                    tp.add(Shape::line(
                        trail,
                        Stroke::new(1.8, HUMAN_GOLD.gamma_multiply(alpha * 0.85)),
                    ));
                    let pos = pos_at(eased);
                    tp.circle_filled(pos, 4.0, HUMAN_GOLD.gamma_multiply(alpha));

                    let (phon_label, is_pre) = tokens
                        .get(a.index as usize)
                        .map(|t| {
                            let lbl = if self.phoneme_ipa_mode {
                                t.ipa_label()
                            } else {
                                t.pinyin_label()
                            };
                            (lbl, t.role == SegmentRole::Onset)
                        })
                        .unwrap_or_else(|| (format!("#{}", a.index), false));
                    let ms = a.duration_tick as f64 * 60_000.0 / (self.project_bpm() * 480.0);
                    let tag_text = if is_pre {
                        format!("前发声 {phon_label} · 目标 {ms:.0} ms")
                    } else {
                        format!("{phon_label} · 目标 {ms:.0} ms")
                    };
                    let tag_rect = Rect::from_center_size(
                        Pos2::new(
                            pos.x
                                .clamp(geom.left + 70.0, (geom.right - 70.0).max(geom.left + 70.0)),
                            tag_y,
                        ),
                        Vec2::new(136.0, 21.0),
                    );
                    tp.rect_filled(tag_rect, cr(4.0), ELEVATED_BG.gamma_multiply(alpha));
                    tp.rect_stroke(
                        tag_rect,
                        cr(4.0),
                        Stroke::new(1.0, HUMAN_GOLD_DIM.gamma_multiply(alpha)),
                        StrokeKind::Inside,
                    );
                    text_center(
                        &tp,
                        tag_rect,
                        &tag_text,
                        sans_font(10.5),
                        TEXT_PRIMARY.gamma_multiply(alpha),
                    );
                }
            }
        }

        // 拆分工具切线
        let hover_pos = ui.input(|i| i.pointer.hover_pos());
        if self.preview_node.is_none()
            && self.tool == ToolMode::Split
            && let Some(pos) = hover_pos.filter(|p| timeline_rect.contains(*p))
            && let Some((_, id)) = hit_list.iter().rev().find(|(r, _)| r.contains(pos))
            && let Some(note) = track_notes.iter().find(|n| &n.id == id)
        {
            let raw_t = geom
                .x_to_tick(pos.x)
                .clamp(note.start_tick as f64 + 1.0, note.end_tick as f64 - 1.0);
            let snap_tick = ((raw_t / self.snap as f64).round() * self.snap as f64)
                .clamp(note.start_tick as f64 + 12.0, note.end_tick as f64 - 12.0);
            let x = geom.tick_to_x(snap_tick).round();
            tp.line_segment(
                [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                Stroke::new(2.0, HUMAN_GOLD),
            );
            let label = format!("点击在 {} tick 拆分", snap_tick.round() as u64);
            let tag = Rect::from_center_size(
                Pos2::new(x + 76.0, rect.top() + 20.0),
                Vec2::new(160.0, 22.0),
            );
            tp.rect_filled(tag, cr(3.0), WELL_BG);
            tp.rect_stroke(
                tag,
                cr(3.0),
                Stroke::new(1.0, HUMAN_GOLD_DIM),
                StrokeKind::Inside,
            );
            text_center(&tp, tag, &label, sans_font(11.0), HUMAN_GOLD);
        }

        // 播放头总线（覆盖曲线之上，深衬边 + 象牙白芯，0ms 跟随）
        let play_x = geom
            .tick_to_x(ph_tick.unwrap_or(self.cursor_tick as f64))
            .round();
        if play_x >= geom.left && play_x <= geom.right {
            tp.line_segment(
                [
                    Pos2::new(play_x, rect.top()),
                    Pos2::new(play_x, rect.bottom()),
                ],
                Stroke::new(6.0, Color32::from_rgba_unmultiplied(120, 200, 255, 28)),
            );
            tp.line_segment(
                [
                    Pos2::new(play_x, rect.top()),
                    Pos2::new(play_x, rect.bottom()),
                ],
                Stroke::new(1.6, PLAYHEAD),
            );
        }

        let response = ui.interact(
            timeline_rect,
            ui.id().with("piano_roll_canvas"),
            Sense::click_and_drag(),
        );

        if self.capture.as_ref().is_none_or(|c| !c.is_sequence())
            && response.hovered()
            && self.note_drag.is_none()
            && self.curve_stroke.is_none()
            && let Some(pos) = hover_pos
            && let Some((_, msg)) = pre_tips.iter().find(|(rr, _)| rr.contains(pos))
        {
            let tl = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("preutterance_hover_tip"),
            ));
            let tw = tl
                .layout_no_wrap(msg.clone(), sans_font(11.0), TEXT_PRIMARY)
                .size()
                .x;
            let tx = (pos.x + 14.0)
                .min(geom.right - tw - 22.0)
                .max(geom.left + 4.0);
            let tr = Rect::from_min_size(
                Pos2::new(tx, (pos.y + 22.0).min(rect.bottom() - 30.0)),
                Vec2::new(tw + 20.0, 26.0),
            );
            tl.rect_filled(
                tr,
                cr(4.0),
                Color32::from_rgba_unmultiplied(18, 24, 36, 244),
            );
            tl.rect_stroke(
                tr,
                cr(4.0),
                Stroke::new(1.0, SKY.gamma_multiply(0.8)),
                StrokeKind::Inside,
            );
            tl.text(
                Pos2::new(tr.left() + 10.0, tr.center().y),
                Align2::LEFT_CENTER,
                msg,
                sans_font(11.0),
                TEXT_PRIMARY,
            );
        }
        let find_hit = |pos: Pos2| -> RollHit {
            for (r, id) in hit_list.iter().rev() {
                if r.contains(pos) {
                    if pos.x < r.left() + 6.0 {
                        return RollHit::LeftEdge(id.clone());
                    }
                    if pos.x > r.right() - 6.0 {
                        return RollHit::RightEdge(id.clone());
                    }
                    return RollHit::Note(id.clone());
                }
            }
            RollHit::Background
        };

        if let Some(pos) = hover_pos.filter(|p| timeline_rect.contains(*p)) {
            let cursor = match (self.tool, find_hit(pos)) {
                (ToolMode::Split, h) if h.note_id().is_some() => egui::CursorIcon::Crosshair,
                (ToolMode::DrawPitch, _) => egui::CursorIcon::Crosshair,
                (_, RollHit::LeftEdge(_) | RollHit::RightEdge(_)) => {
                    egui::CursorIcon::ResizeHorizontal
                }
                _ => egui::CursorIcon::Default,
            };
            ctx.set_cursor_icon(cursor);
        }

        if response.drag_started()
            && self.preview_node.is_none()
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            match self.tool {
                ToolMode::DrawPitch => {
                    if let Some(note) = hit_note_at(&hit_list, track_notes, origin) {
                        let span = (note.end_tick - note.start_tick) as i64;
                        let off = (geom.x_to_tick(origin.x) as i64 - note.start_tick as i64)
                            .clamp(0, span - 1);
                        let base_m = curves
                            .base_at(geom.x_to_tick(origin.x))
                            .unwrap_or(note.content.pitch as f32);
                        let cur_m = top_pitch - (origin.y - roll_top - row_h * 0.5) / row_h;
                        // 量化到 0.05 半音（50 milli）步进：先按步长取整再乘回步长（之前漏乘 50 导致偏移缩小 50 倍）。
                        let val_milli = (((cur_m - base_m) * 1000.0 / 50.0).round() * 50.0)
                            .clamp(-7000.0, 7000.0) as i64;
                        self.curve_stroke = Some(CurveStroke {
                            track_id: self.track.clone(),
                            note_id: note.id.clone(),
                            points: vec![LocalPoint {
                                offset_tick: off,
                                value_milli: val_milli,
                            }],
                            expected: self.displayed_pin,
                            from_lane: false,
                        });
                    }
                }
                ToolMode::Split => {}
                ToolMode::Select => match find_hit(origin) {
                    RollHit::LeftEdge(id) | RollHit::RightEdge(id) => {
                        if let Some(n) = track_notes.iter().find(|n| n.id == id) {
                            let kind = if matches!(find_hit(origin), RollHit::LeftEdge(_)) {
                                NoteDragKind::ResizeLeft
                            } else {
                                NoteDragKind::ResizeRight
                            };
                            self.note_drag = Some(NoteDragState {
                                track_id: self.track.clone(),
                                note_id: id.clone(),
                                kind,
                                origin_mouse: origin,
                                origin_start: n.start_tick,
                                origin_end: n.end_tick,
                                origin_pitch: n.content.pitch,
                                expected: self.displayed_pin,
                                preview_start: n.start_tick,
                                preview_end: n.end_tick,
                                preview_pitch: n.content.pitch,
                            });
                            if !self.selected.contains(&id) {
                                self.select_single(&id);
                            }
                        }
                    }
                    RollHit::Note(id) => {
                        if !self.selected.contains(&id) {
                            if ui.input(|i| i.modifiers.shift) {
                                self.toggle_select(&id);
                            } else {
                                self.select_single(&id);
                            }
                        }
                        if let Some(n) = track_notes.iter().find(|n| n.id == id) {
                            self.note_drag = Some(NoteDragState {
                                track_id: self.track.clone(),
                                note_id: id,
                                kind: NoteDragKind::Move,
                                origin_mouse: origin,
                                origin_start: n.start_tick,
                                origin_end: n.end_tick,
                                origin_pitch: n.content.pitch,
                                expected: self.displayed_pin,
                                preview_start: n.start_tick,
                                preview_end: n.end_tick,
                                preview_pitch: n.content.pitch,
                            });
                        }
                    }
                    RollHit::Background => {
                        self.top_pitch_frac = 0.0;
                        self.pan_drag = Some((origin, self.view_start_tick, self.top_pitch));
                    }
                },
            }
        }

        if let Some(origin) = response.interact_pointer_pos()
            && response.clicked()
            && self.preview_node.is_none()
        {
            // egui 的 Click.count 不看点击位置：单击 A 音符后 0.3s 内再单击 B 音符或 Shift 加选，
            // 第二下也会带上 count=2，若直接信 double_clicked() 会误开改词框并吞掉多选。
            // 这里按「同一目标身份 + 6px 内 + 0.32s 内」自行配对双击；配对成功后清空记录防三击连发。
            let now_t = ui.input(|i| i.time);
            let hit_id = find_hit(origin).note_id().map(str::to_owned);
            let is_double = self.last_roll_click.as_ref().is_some_and(|(lp, lt, lid)| {
                now_t - *lt < 0.32 && lp.distance(origin) < 6.0 && *lid == hit_id
            });
            if is_double {
                self.last_roll_click = None;
                if self.tool != ToolMode::Split {
                    if let Some(id) = &hit_id {
                        if let Some(note) = track_notes.iter().find(|n| &n.id == id) {
                            self.select_single(id);
                            self.inline_lyric = Some(InlineLyric {
                                track_id: self.track.clone(),
                                note_id: id.to_owned(),
                                text: note.content.lyric.clone().unwrap_or_default(),
                                opened_pin: self.displayed_pin,
                                focus_set: false,
                            });
                        }
                    } else {
                        self.insert_note_at_canvas(origin, geom, roll_top, row_h, track_notes, ctx);
                    }
                }
            } else {
                self.last_roll_click = Some((origin, now_t, hit_id));
                match self.tool {
                    ToolMode::Split => {
                        if let Some(note) = hit_note_at(&hit_list, track_notes, origin) {
                            let raw_t = geom.x_to_tick(origin.x);
                            let mut at = (raw_t / self.snap as f64).round() * self.snap as f64;
                            if at <= note.start_tick as f64 || at >= note.end_tick as f64 {
                                at = raw_t;
                            }
                            self.execute_split_at(&note, at as u64, ctx);
                        }
                    }
                    ToolMode::DrawPitch => {}
                    ToolMode::Select => match find_hit(origin) {
                        RollHit::Note(id) | RollHit::LeftEdge(id) | RollHit::RightEdge(id) => {
                            if ui.input(|i| i.modifiers.shift) {
                                self.toggle_select(&id);
                            } else {
                                self.select_single(&id);
                            }
                        }
                        RollHit::Background => {
                            self.selected.clear();
                            self.draft = None;
                        }
                    },
                }
            }
        }

        if let Some(mut drag) = self.note_drag.take() {
            if ui.input(|i| i.pointer.primary_down()) {
                if let Some(cur) = ui.input(|i| i.pointer.interact_pos()) {
                    let dx_tick = ((cur.x - drag.origin_mouse.x) / geom.px_per_tick) as f64;
                    let dy_pitch = ((drag.origin_mouse.y - cur.y) / row_h).round() as i64;
                    let snapped_ticks =
                        (dx_tick / self.snap as f64).round() as i64 * self.snap as i64;
                    let span = drag.origin_end - drag.origin_start;
                    match drag.kind {
                        NoteDragKind::Move => {
                            let s = (drag.origin_start as i64 + snapped_ticks).max(0) as u64;
                            drag.preview_start = s;
                            drag.preview_end = s + span;
                            drag.preview_pitch =
                                (drag.origin_pitch + dy_pitch).clamp(LOW_PITCH, 96);
                        }
                        NoteDragKind::ResizeRight => {
                            drag.preview_end = (drag.origin_end as i64 + snapped_ticks)
                                .max(drag.origin_start as i64 + 24)
                                as u64;
                        }
                        NoteDragKind::ResizeLeft => {
                            drag.preview_start = (drag.origin_start as i64 + snapped_ticks)
                                .clamp(0, drag.origin_end as i64 - 24)
                                as u64;
                        }
                    }
                }
                self.note_drag = Some(drag);
            } else {
                let mut edits = Vec::new();
                let dtick = drag.preview_start as i64 - drag.origin_start as i64;
                let dpitch = drag.preview_pitch - drag.origin_pitch;
                if drag.kind == NoteDragKind::Move
                    && self.selected.len() > 1
                    && self.selected.contains(&drag.note_id)
                {
                    let snap_now = self.session.snapshot();
                    let track_id = self.track.clone();
                    for id in &self.selected {
                        if let Some(n) = snap_now.note(&track_id, id) {
                            let new_s = (n.start_tick as i64 + dtick).max(0) as u64;
                            edits.push(NoteRetime::new(
                                &track_id,
                                id,
                                new_s,
                                new_s + (n.end_tick - n.start_tick),
                                (n.content.pitch + dpitch).clamp(LOW_PITCH, HIGH_PITCH),
                            ));
                        }
                    }
                } else {
                    edits.push(NoteRetime::new(
                        &drag.track_id,
                        &drag.note_id,
                        drag.preview_start,
                        drag.preview_end,
                        drag.preview_pitch,
                    ));
                }
                let snap_now = self.session.snapshot();
                let changed = edits.iter().any(|e| {
                    snap_now.note(&e.track_id, &e.note_id).is_none_or(|n| {
                        n.start_tick != e.start_tick
                            || n.end_tick != e.end_tick
                            || n.content.pitch != e.pitch
                    })
                });
                if changed {
                    let result = self.session.retime_notes(drag.expected, edits);
                    self.report_edit(result, "已调整音符（一次拖动 = 一步原子撤销）", ctx);
                    if let Some(first) = self.selected.first().cloned() {
                        self.draft = self.make_draft(&self.track.clone(), &first);
                    }
                }
            }
        }

        if let Some(mut stroke) = self.curve_stroke.take() {
            if !stroke.from_lane {
                if ui.input(|i| i.pointer.primary_down()) {
                    if let Some(pos) = ui.input(|i| i.pointer.interact_pos())
                        && let Some(note) = track_notes.iter().find(|n| n.id == stroke.note_id)
                    {
                        let span = (note.end_tick - note.start_tick) as i64;
                        let off = (geom.x_to_tick(pos.x) as i64 - note.start_tick as i64)
                            .clamp(0, span - 1);
                        let base_m = curves
                            .base_at(geom.x_to_tick(pos.x))
                            .unwrap_or(note.content.pitch as f32);
                        let cur_m = top_pitch - (pos.y - roll_top - row_h * 0.5) / row_h;
                        let val_milli = (((cur_m - base_m) * 1000.0 / 50.0).round() * 50.0)
                            .clamp(-7000.0, 7000.0) as i64;
                        if stroke
                            .points
                            .last()
                            .is_none_or(|last| (last.offset_tick - off).abs() >= 6)
                        {
                            stroke.points.push(LocalPoint {
                                offset_tick: off,
                                value_milli: val_milli,
                            });
                        } else if let Some(last) = stroke.points.last_mut() {
                            last.value_milli = val_milli;
                        }
                    }
                    self.curve_stroke = Some(stroke);
                } else if let Some(note) = track_notes.iter().find(|n| n.id == stroke.note_id) {
                    let span = (note.end_tick - note.start_tick) as i64;
                    let merged = merge_stroke_into_points(
                        &self.existing_pitch_points_for(&note.id, check),
                        &stroke.points,
                        span,
                    );
                    let result = self.session.upsert_pin(
                        stroke.expected,
                        &stroke.track_id,
                        &note.id,
                        PinDraft::PitchOffset(merged),
                        &self.pin_host(),
                    );
                    self.report_edit(result, "已画入手调音高曲线（1 步记录）", ctx);
                    self.inspector_tab = InspectorTab::Props;
                }
            } else {
                self.curve_stroke = Some(stroke);
            }
        }

        if let Some((origin, start_tick, start_pitch)) = self.pan_drag {
            if ui.input(|i| i.pointer.primary_down()) {
                if let Some(cur) = ui.input(|i| i.pointer.interact_pos()) {
                    self.view_start_tick =
                        (start_tick - ((cur.x - origin.x) / geom.px_per_tick) as f64).max(-120.0);
                    self.top_pitch = (start_pitch + ((cur.y - origin.y) / row_h).round() as i64)
                        .clamp(LOW_PITCH + 10, 92);
                    self.top_pitch_frac = 0.0;
                }
            } else {
                self.pan_drag = None;
            }
        }
    }

    fn existing_pitch_points_for(
        &self,
        note_id: &str,
        check: &parhelion_app::PinCheckReport,
    ) -> Vec<LocalPoint> {
        check
            .pins
            .iter()
            .find(|p| p.note_id == note_id && p.kind == PinKind::PitchOffset)
            .map(|p| p.points.clone())
            .unwrap_or_default()
    }

    fn execute_split_at(&mut self, note: &NoteView, at_tick: u64, ctx: &egui::Context) {
        if at_tick <= note.start_tick || at_tick >= note.end_tick {
            self.flash("切分点必须严格在音符内部", StatusKind::Warn, ctx);
            return;
        }
        let new_id = match self
            .session
            .next_available_note_id(&self.track.clone(), &note.id)
        {
            Ok(id) => id,
            Err(e) => {
                self.flash(app_error_zh(&e), StatusKind::Error, ctx);
                return;
            }
        };
        self.request_gesture(
            parhelion_app::GestureRequest::Split {
                track_id: self.track.clone(),
                note_id: note.id.clone(),
                new_id,
                at_tick,
            },
            "拆分音符".to_owned(),
            ctx,
        );
    }

    fn insert_note_at_canvas(
        &mut self,
        pos: Pos2,
        geom: &TimelineGeom,
        roll_top: f32,
        row_h: f32,
        track_notes: &[NoteView],
        ctx: &egui::Context,
    ) {
        let raw_tick =
            (geom.x_to_tick(pos.x).max(0.0) / self.snap as f64).floor() * self.snap as f64;
        let start_tick = raw_tick as u64;
        let mut end_tick = start_tick + self.snap.clamp(240, 480);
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
            .session
            .next_available_note_id(&self.track.clone(), "note")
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
        let result = self
            .session
            .insert_note(self.displayed_pin, &self.track.clone(), note);
        if result.is_ok() {
            let track_id = self.track.clone();
            self.select_single_on(&track_id, &id);
            self.inline_lyric = Some(InlineLyric {
                track_id,
                note_id: id,
                text: "啦".to_owned(),
                opened_pin: self.session.history_pin(),
                focus_set: false,
            });
        }
        self.report_edit(result, "已插入音符 · 直接输入歌词后回车", ctx);
    }

    fn handle_roll_scroll_and_zoom(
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
        if self.note_drag.is_some()
            || self.curve_stroke.is_some()
            || ui.input(|i| i.pointer.middle_down())
        {
            return;
        }
        let scroll = ui.input(|i| i.raw_scroll_delta);
        if scroll == Vec2::ZERO {
            return;
        }
        let row_h = (roll_rect.height() / 18.0).clamp(15.0, 32.0);
        if ui.input(|i| i.modifiers.ctrl) {
            let anchor_tick = geom.x_to_tick(pos.x);
            let factor = (1.0 + scroll.y * 0.0018).clamp(0.5, 2.0);
            let new_px_per_beat = (self.px_per_beat * factor).clamp(28.0, 260.0);
            let new_px_per_tick = new_px_per_beat / TPQN_F as f32;
            self.px_per_beat = new_px_per_beat;
            self.view_start_tick =
                (anchor_tick - ((pos.x - geom.left) / new_px_per_tick) as f64).max(-120.0);
        } else if ui.input(|i| i.modifiers.shift) || scroll.x.abs() > scroll.y.abs() {
            let sx = if scroll.x.abs() > scroll.y.abs() {
                scroll.x
            } else {
                scroll.y
            };
            self.view_start_tick =
                (self.view_start_tick - (sx / geom.px_per_tick) as f64).max(-120.0);
        } else {
            let delta_rows = (scroll.y / row_h).round() as i64;
            self.top_pitch = (self.top_pitch + delta_rows).clamp(LOW_PITCH + 8, 94);
            self.top_pitch_frac = 0.0;
        }
        ui.ctx().request_repaint();
    }

    fn draw_inline_lyric(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        geom: &TimelineGeom,
        notes: &[NoteView],
        roll_rect: Rect,
    ) {
        let Some(mut inline) = self.inline_lyric.take() else {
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
            self.inline_lyric = Some(inline);
            return;
        };
        let row_h = (roll_rect.height() / 18.0).clamp(15.0, 32.0);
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
                        let ime_busy = self.ime_composing || ime_event;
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
            let result =
                self.session
                    .update_note(inline.opened_pin, &inline.track_id, &note.id, content);
            let ok = result.is_ok();
            self.report_edit(
                result,
                format!("歌词已改为「{}」（1 步记录）", inline.text.trim()),
                ctx,
            );
            if ok {
                self.draft = self.make_draft(&inline.track_id, &note.id);
                return;
            }
            // 失败保留输入框与草稿，绝不静默丢弃用户输入。
        }
        if !cancel {
            self.inline_lyric = Some(inline);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_bottom_lane(
        &mut self,
        ui: &mut egui::Ui,
        header: Rect,
        body: Rect,
        geom: &TimelineGeom,
        ctx: &egui::Context,
        notes: &[NoteView],
        check: &parhelion_app::PinCheckReport,
    ) {
        let painter = ui.painter().clone();
        painter.rect_filled(header, 0.0, PANEL_BG);
        painter.line_segment(
            [header.left_top(), header.right_top()],
            Stroke::new(1.0, BORDER_SUBTLE),
        );
        painter.line_segment(
            [header.left_bottom(), header.right_bottom()],
            Stroke::new(1.0, BORDER_SUBTLE),
        );

        let gutter = Rect::from_min_max(header.left_top(), Pos2::new(geom.left, header.bottom()));
        painter.text(
            gutter.center(),
            Align2::CENTER_CENTER,
            match self.bottom_lane {
                BottomLane::PitchOffset => "半音",
                BottomLane::Duration => "音素",
                BottomLane::Hidden => "泳道",
            },
            sans_font(10.5),
            TEXT_MUTED,
        );

        let mut row = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(Rect::from_min_max(
                    Pos2::new(geom.left + 6.0, header.top() + 2.0),
                    Pos2::new(geom.right, header.bottom() - 2.0),
                ))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let lpt = lane_tab(
            &mut row,
            "音高偏移",
            self.bottom_lane == BottomLane::PitchOffset,
        );
        self.ui_hit_rects.insert("lane_pitch".to_owned(), lpt.rect);
        if lpt.clicked() {
            self.bottom_lane = BottomLane::PitchOffset;
        }
        let ldu = lane_tab(
            &mut row,
            "音素时长",
            self.bottom_lane == BottomLane::Duration,
        );
        self.ui_hit_rects
            .insert("lane_duration".to_owned(), ldu.rect);
        if ldu.clicked() {
            self.bottom_lane = BottomLane::Duration;
        }
        if button_styled(
            &mut row,
            if self.bottom_lane == BottomLane::Hidden {
                "展开"
            } else {
                "收起"
            },
            self.bottom_lane == BottomLane::Hidden,
            true,
            false,
        )
        .clicked()
        {
            self.bottom_lane = if self.bottom_lane == BottomLane::Hidden {
                BottomLane::PitchOffset
            } else {
                BottomLane::Hidden
            };
        }

        // 右侧：音素模式下放两态分段开关 [ IPA | 拼音 ]；音高偏移模式画带小色线样的图例。
        if self.bottom_lane == BottomLane::Duration {
            let right_left = (geom.left + 230.0).min(geom.right - 230.0);
            let hint_x = row.cursor().min.x + 10.0;
            let legend_txt = "▼ 字首拍点 · 前发声行=声母提前量 · 韵母浅色左端为拍前过渡";
            let leg_font = sans_font(10.5);
            let leg_w = ui
                .painter()
                .layout_no_wrap(legend_txt.to_owned(), leg_font.clone(), TEXT_MUTED)
                .size()
                .x;
            let avail_w = (geom.right - 236.0) - hint_x;
            if avail_w >= leg_w + 12.0 {
                ui.painter()
                    .with_clip_rect(Rect::from_min_max(
                        Pos2::new(hint_x - 4.0, header.top()),
                        Pos2::new(geom.right - 232.0, header.bottom()),
                    ))
                    .text(
                        Pos2::new(hint_x, header.center().y),
                        Align2::LEFT_CENTER,
                        legend_txt,
                        leg_font,
                        TEXT_MUTED,
                    );
            }
            let _ = right_left;
            let right_rect = Rect::from_min_max(
                Pos2::new((geom.left + 230.0).min(geom.right - 230.0), header.top()),
                header.right_bottom(),
            );
            let mut rui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(right_rect)
                    .layout(egui::Layout::right_to_left(egui::Align::Center)),
            );
            rui.spacing_mut().item_spacing.x = 5.0;
            // 左到右视觉顺序为 [ IPA | 拼音 ]：right_to_left 布局先加最右的「拼音」。
            let rpy = button_styled(&mut rui, "拼音", !self.phoneme_ipa_mode, true, false);
            self.ui_hit_rects.insert("lane_pinyin".to_owned(), rpy.rect);
            if rpy.clicked() {
                self.phoneme_ipa_mode = false;
            }
            let rip = button_styled(&mut rui, "IPA", self.phoneme_ipa_mode, true, false);
            self.ui_hit_rects.insert("lane_ipa".to_owned(), rip.rect);
            if rip.clicked() {
                self.phoneme_ipa_mode = true;
            }
            if let Some(sel) = self.selected.first().cloned() {
                let has_pins = check
                    .pins_for_note(&sel)
                    .iter()
                    .any(|p| p.kind == PinKind::Duration);
                if small_button(&mut rui, "清除手调", has_pins).clicked() {
                    let ids: Vec<String> = check
                        .pins_for_note(&sel)
                        .iter()
                        .filter(|p| p.kind == PinKind::Duration)
                        .map(|p| p.id.clone())
                        .collect();
                    let res = self.session.discard_pins(
                        self.displayed_pin,
                        &self.track.clone(),
                        &ids,
                        "discard_pin",
                    );
                    self.report_edit(res, "已清除选中音符的时长手调（可撤销）", ctx);
                    self.draft = self.make_draft(&self.track.clone(), &sel);
                }
            }
        } else if self.bottom_lane == BottomLane::PitchOffset {
            // 图例（带线样）画在 header 右侧，11px 清晰可读，不占卷帘画布。
            let items: [(&str, Color32, bool); 3] = [
                ("基底", CURVE_BASE, false),
                ("生效手调", HUMAN_GOLD, false),
                ("未生效", SAND, true),
            ];
            let font = sans_font(11.0);
            let mut widths = Vec::new();
            for (label, _, _) in &items {
                let tw = painter
                    .layout_no_wrap((*label).to_owned(), font.clone(), TEXT_SECONDARY)
                    .size()
                    .x;
                widths.push(22.0 + 5.0 + tw + 14.0);
            }
            let total_w: f32 = widths.iter().sum();
            let mut x = (geom.right - total_w - 10.0).max(geom.left + 180.0);
            for (label, col, dashed) in &items {
                let cy = header.center().y;
                if *dashed {
                    dashed_line(
                        &painter,
                        Pos2::new(x, cy),
                        Pos2::new(x + 22.0, cy),
                        Stroke::new(1.6, *col),
                        4.0,
                        3.0,
                    );
                } else {
                    painter.line_segment(
                        [Pos2::new(x, cy), Pos2::new(x + 22.0, cy)],
                        Stroke::new(2.0, *col),
                    );
                }
                painter.text(
                    Pos2::new(x + 27.0, cy),
                    Align2::LEFT_CENTER,
                    *label,
                    font.clone(),
                    TEXT_SECONDARY,
                );
                let tw = painter
                    .layout_no_wrap((*label).to_owned(), font.clone(), TEXT_SECONDARY)
                    .size()
                    .x;
                x += 22.0 + 5.0 + tw + 14.0;
            }
        }

        painter.rect_filled(body, 0.0, WELL_BG);
        painter.line_segment(
            [
                Pos2::new(geom.left - 0.5, header.top()),
                Pos2::new(geom.left - 0.5, body.bottom()),
            ],
            Stroke::new(1.0, BORDER_SUBTLE),
        );

        match self.bottom_lane {
            BottomLane::Hidden => {}
            BottomLane::PitchOffset => {
                self.draw_pitch_offset_lane(ui, body, geom, ctx, notes, check)
            }
            BottomLane::Duration => self.draw_duration_lane(ui, body, geom, ctx, notes, check),
        }
    }

    fn draw_pitch_offset_lane(
        &mut self,
        ui: &mut egui::Ui,
        body: Rect,
        geom: &TimelineGeom,
        ctx: &egui::Context,
        notes: &[NoteView],
        check: &parhelion_app::PinCheckReport,
    ) {
        let painter = ui.painter().clone();
        let bp = painter.with_clip_rect(Rect::from_min_max(
            Pos2::new(geom.left, body.top()),
            Pos2::new(geom.right, body.bottom()),
        ));
        let zero_y = body.center().y;
        let max_st = 3.5f32;
        let half_h = body.height() * 0.5 - 14.0;
        let val_to_y = |v: f32| zero_y - (v / max_st) * half_h;
        let y_to_val = |y: f32| ((zero_y - y) / half_h * max_st).clamp(-3.5, 3.5);

        let gutter = Rect::from_min_max(
            Pos2::new(body.left(), body.top()),
            Pos2::new(geom.left, body.bottom()),
        );
        painter.rect_filled(gutter, 0.0, WELL_BG);
        for st in [-2, -1, 0, 1, 2] {
            let y = val_to_y(st as f32).round();
            if y >= body.top() + 6.0 && y <= body.bottom() - 6.0 {
                if st == 0 {
                    dashed_line(
                        &bp,
                        Pos2::new(geom.left, y),
                        Pos2::new(geom.right, y),
                        Stroke::new(1.0, SAND.gamma_multiply(0.55)),
                        4.0,
                        4.0,
                    );
                } else {
                    bp.line_segment(
                        [Pos2::new(geom.left, y), Pos2::new(geom.right, y)],
                        Stroke::new(1.0, GRID_SUB.gamma_multiply(0.8)),
                    );
                }
                painter.text(
                    Pos2::new(geom.left - 7.0, y),
                    Align2::RIGHT_CENTER,
                    format!("{st:+}"),
                    mono_font(10.0),
                    if st == 0 { TEXT_SECONDARY } else { TEXT_MUTED },
                );
            }
        }

        // 竖向只留拍线与小节线，不画密麻 1/16 方格纸。
        let tick_start = geom.x_to_tick(geom.left).floor() as i64;
        let tick_end = geom.x_to_tick(geom.right).ceil() as i64;
        let b0 = (tick_start.max(0) / 480) * 480;
        for t in (b0..=tick_end.max(0)).step_by(480usize) {
            let x = geom.tick_to_x(t as f64).round();
            bp.line_segment(
                [Pos2::new(x, body.top()), Pos2::new(x, body.bottom())],
                Stroke::new(
                    1.0,
                    if t % 1920 == 0 {
                        GRID_BAR.gamma_multiply(0.8)
                    } else {
                        GRID_BEAT.gamma_multiply(0.55)
                    },
                ),
            );
        }

        for note in notes {
            let x0 = geom.tick_to_x(note.start_tick as f64);
            let x1 = geom.tick_to_x(note.end_tick as f64);
            if x1 < geom.left || x0 > geom.right {
                continue;
            }
            bp.rect_filled(
                Rect::from_min_max(Pos2::new(x0, body.top()), Pos2::new(x1, body.bottom())),
                0.0,
                Color32::from_rgba_unmultiplied(
                    126,
                    150,
                    184,
                    if self.selected.contains(&note.id) {
                        18
                    } else {
                        9
                    },
                ),
            );
        }

        let unapplied_pitch = check
            .pins
            .iter()
            .filter(|p| p.kind == PinKind::PitchOffset && p.status != PinStatus::Effective)
            .count();
        if unapplied_pitch > 0 {
            let eff_pitch = check
                .pins
                .iter()
                .filter(|p| p.kind == PinKind::PitchOffset && p.status == PinStatus::Effective)
                .count();
            let text = if eff_pitch > 0 {
                format!("{unapplied_pitch} 笔音高未生效（虚线不发声） · {eff_pitch} 笔照常生效")
            } else {
                format!("{unapplied_pitch} 笔音高曲线未生效（虚线为原手调，不进入发声）")
            };
            let font = sans_font(10.5);
            let tw = bp
                .layout_no_wrap(text.clone(), font.clone(), CORAL)
                .size()
                .x;
            let bw = (tw + 20.0)
                .min((geom.right - geom.left - 16.0).max(120.0))
                .max(120.0);
            let banner = Rect::from_min_size(
                Pos2::new(geom.left + 8.0, body.top() + 6.0),
                Vec2::new(bw, 20.0),
            );
            bp.rect_filled(banner, cr(3.0), CORAL_BG);
            bp.rect_stroke(
                banner,
                cr(3.0),
                Stroke::new(1.0, CORAL.gamma_multiply(0.7)),
                StrokeKind::Inside,
            );
            text_center(&bp, banner, &text, font, CORAL);
        }

        let mut dot_hits: Vec<(Pos2, String, usize, Vec<LocalPoint>)> = Vec::new();
        for pin in &check.pins {
            if pin.kind != PinKind::PitchOffset {
                continue;
            }
            let Some(note) = notes.iter().find(|n| n.id == pin.note_id) else {
                continue;
            };
            if pin.status == PinStatus::Effective {
                let mut seg = Vec::new();
                let mut t = note.start_tick as f64;
                while t <= note.end_tick as f64 {
                    let Some(m_base) = self.curves.base_at(t) else {
                        t += 6.0;
                        continue;
                    };
                    let m_final = self.curves.final_at(t).unwrap_or(m_base);
                    seg.push(Pos2::new(geom.tick_to_x(t), val_to_y(m_final - m_base)));
                    t += 6.0;
                }
                // 0 音分基线与手调偏移曲线之间的半透明暖金面积带，让音高包络一眼可读。
                let zero_y = val_to_y(0.0);
                let area_fill = Color32::from_rgba_unmultiplied(255, 214, 102, 28);
                for pair in seg.windows(2) {
                    let (a, b) = (pair[0], pair[1]);
                    let quad = vec![Pos2::new(a.x, zero_y), a, b, Pos2::new(b.x, zero_y)];
                    bp.add(Shape::convex_polygon(quad, area_fill, Stroke::NONE));
                }
                draw_glow_polyline(&bp, &seg, HUMAN_GOLD, 2.3, 68);
                for (idx, p) in pin.points.iter().enumerate() {
                    let abs_tick = note.start_tick as f64 + p.offset_tick as f64;
                    let pos = Pos2::new(
                        geom.tick_to_x(abs_tick),
                        val_to_y(p.value_milli as f32 / 1000.0),
                    );
                    let hovered = ui
                        .input(|i| i.pointer.hover_pos())
                        .is_some_and(|h| h.distance(pos) < 9.0);
                    bp.circle_filled(pos, if hovered { 6.0 } else { 4.8 }, WELL_BG);
                    bp.circle_filled(pos, if hovered { 4.4 } else { 3.4 }, HUMAN_GOLD);
                    if self.selected.contains(&note.id) || hovered {
                        bp.circle_stroke(
                            pos,
                            4.8,
                            Stroke::new(1.0, HUMAN_GOLD.gamma_multiply(0.7)),
                        );
                    }
                    dot_hits.push((pos, note.id.clone(), idx, pin.points.clone()));
                }
            } else {
                let tpqn_g = self.session.snapshot().timeline.tpqn.max(1);
                let beat_sec_g = 60.0 / self.project_bpm();
                let track =
                    curve::ghost_offset_track(note, &pin.points, tpqn_g, self.project_bpm());
                let max_pt_tk = pin
                    .points
                    .iter()
                    .map(|p| note.start_tick as f64 + p.offset_tick.max(0) as f64)
                    .fold(note.end_tick as f64, f64::max);
                let end_tk = max_pt_tk.max(note.end_tick as f64);
                let mut sample_tks: Vec<f64> = Vec::new();
                let mut tick = note.start_tick as f64;
                while tick <= end_tk {
                    sample_tks.push(tick);
                    tick += 4.0;
                }
                for p in &pin.points {
                    sample_tks.push(
                        (note.start_tick as f64 + p.offset_tick as f64)
                            .clamp(note.start_tick as f64, end_tk),
                    );
                }
                sample_tks.sort_by(|a, b| a.total_cmp(b));
                sample_tks.dedup_by(|a, b| (*a - *b).abs() < 0.05);
                let ghost: Vec<Pos2> = sample_tks
                    .iter()
                    .map(|&tk| {
                        let t_sec = track.start_sec
                            + ((tk - note.start_tick as f64) / tpqn_g as f64) * beat_sec_g;
                        Pos2::new(
                            geom.tick_to_x(tk),
                            val_to_y(curve::offset_value_at(&track, t_sec)),
                        )
                    })
                    .collect();
                let color = if pin.status == PinStatus::Inapplicable {
                    CORAL
                } else {
                    SAND
                };
                draw_poly_or_dashed(&bp, &ghost, Stroke::new(1.8, color), true);
                for (idx, p) in pin.points.iter().enumerate() {
                    let tick = note.start_tick as f64 + p.offset_tick as f64;
                    let pos = Pos2::new(
                        geom.tick_to_x(tick),
                        val_to_y(p.value_milli as f32 / 1000.0),
                    );
                    bp.circle_filled(pos, 4.2, WELL_BG);
                    bp.circle_stroke(pos, 3.5, Stroke::new(1.4, color));
                    dot_hits.push((pos, note.id.clone(), idx, pin.points.clone()));
                }
            }
        }

        if let Some(stroke) = &self.curve_stroke
            && stroke.from_lane
            && let Some(note) = notes.iter().find(|n| n.id == stroke.note_id)
        {
            let pts: Vec<Pos2> = stroke
                .points
                .iter()
                .map(|p| {
                    Pos2::new(
                        geom.tick_to_x(note.start_tick as f64 + p.offset_tick as f64),
                        val_to_y(p.value_milli as f32 / 1000.0),
                    )
                })
                .collect();
            draw_poly_or_dashed(&bp, &pts, Stroke::new(2.4, HUMAN_GOLD), false);
        }

        if let Some(drag) = &self.param_drag
            && let Some(note) = notes.iter().find(|n| n.id == drag.note_id)
        {
            let pts: Vec<Pos2> = drag
                .points
                .iter()
                .map(|p| {
                    Pos2::new(
                        geom.tick_to_x(note.start_tick as f64 + p.offset_tick as f64),
                        val_to_y(p.value_milli as f32 / 1000.0),
                    )
                })
                .collect();
            draw_poly_or_dashed(&bp, &pts, Stroke::new(2.6, HUMAN_GOLD), false);
            for p in &pts {
                bp.circle_filled(*p, 4.2, HUMAN_GOLD);
            }
        }

        let ph = self.playhead_tick().unwrap_or(self.cursor_tick as f64);
        let px = geom.tick_to_x(ph).round();
        if px >= geom.left && px <= geom.right {
            bp.line_segment(
                [Pos2::new(px, body.top()), Pos2::new(px, body.bottom())],
                Stroke::new(3.2, WELL_BG),
            );
            bp.line_segment(
                [Pos2::new(px, body.top()), Pos2::new(px, body.bottom())],
                Stroke::new(1.5, PLAYHEAD),
            );
        }

        let timeline_body = Rect::from_min_max(
            Pos2::new(geom.left, body.top()),
            Pos2::new(geom.right, body.bottom()),
        );
        let response = ui.interact(
            timeline_body,
            ui.id().with("pitch_offset_lane"),
            Sense::click_and_drag(),
        );

        if response.secondary_clicked()
            && self.preview_node.is_none()
            && let Some(pos) = response.interact_pointer_pos()
            && let Some(hit) = dot_hits.iter().find(|h| h.0.distance(pos) < 9.0)
        {
            let mut rest = hit.3.clone();
            if hit.2 < rest.len() {
                rest.remove(hit.2);
            }
            let res = if rest.is_empty() {
                let pin_ids: Vec<String> = check
                    .pins_for_note(&hit.1)
                    .iter()
                    .filter(|p| p.kind == PinKind::PitchOffset)
                    .map(|p| p.id.clone())
                    .collect();
                self.session.discard_pins(
                    self.displayed_pin,
                    &self.track.clone(),
                    &pin_ids,
                    "discard_pin",
                )
            } else {
                self.session.upsert_pin(
                    self.displayed_pin,
                    &self.track.clone(),
                    &hit.1,
                    PinDraft::PitchOffset(rest),
                    &self.pin_host(),
                )
            };
            self.report_edit(res, "已移除控制点（可撤销）", ctx);
        }

        if response.clicked()
            && self.preview_node.is_none()
            && let Some(pos) = response.interact_pointer_pos()
            && local_lane_double(&mut self.last_lane_click, pos, ui.input(|i| i.time))
        {
            let tick = geom.x_to_tick(pos.x);
            if let Some(note) = notes
                .iter()
                .find(|n| tick >= n.start_tick as f64 && tick < n.end_tick as f64)
            {
                let span = (note.end_tick - note.start_tick) as i64;
                let off = (tick as i64 - note.start_tick as i64).clamp(0, span - 1);
                let val_milli = (y_to_val(pos.y) * 1000.0 / 50.0).round() as i64;
                let mut pts = self.existing_pitch_points_for(&note.id, check);
                pts.retain(|p| (p.offset_tick - off).abs() > 3);
                pts.push(LocalPoint {
                    offset_tick: off,
                    value_milli: val_milli,
                });
                pts.sort_by_key(|p| p.offset_tick);
                let res = self.session.upsert_pin(
                    self.displayed_pin,
                    &self.track.clone(),
                    &note.id,
                    PinDraft::PitchOffset(pts),
                    &self.pin_host(),
                );
                self.report_edit(
                    res,
                    format!(
                        "已添加手调点（偏移 {off} tick，{:+.2} 半音）",
                        val_milli as f64 / 1000.0
                    ),
                    ctx,
                );
            }
        }

        if response.drag_started()
            && self.preview_node.is_none()
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            if let Some(hit) = dot_hits.iter().find(|h| h.0.distance(origin) < 10.0) {
                self.param_drag = Some(ParamPointDrag {
                    track_id: self.track.clone(),
                    note_id: hit.1.clone(),
                    point_index: hit.2,
                    points: hit.3.clone(),
                    expected: self.displayed_pin,
                });
            } else {
                let tick = geom.x_to_tick(origin.x);
                if let Some(note) = notes
                    .iter()
                    .find(|n| tick >= n.start_tick as f64 && tick < n.end_tick as f64)
                {
                    let span = (note.end_tick - note.start_tick) as i64;
                    let off = (tick as i64 - note.start_tick as i64).clamp(0, span - 1);
                    let val_milli = (y_to_val(origin.y) * 1000.0 / 50.0).round() as i64;
                    self.curve_stroke = Some(CurveStroke {
                        track_id: self.track.clone(),
                        note_id: note.id.clone(),
                        points: vec![LocalPoint {
                            offset_tick: off,
                            value_milli: val_milli,
                        }],
                        expected: self.displayed_pin,
                        from_lane: true,
                    });
                }
            }
        }

        if let Some(mut drag) = self.param_drag.take() {
            if ui.input(|i| i.pointer.primary_down()) {
                if let Some(pos) = ui.input(|i| i.pointer.interact_pos())
                    && let Some(note) = notes.iter().find(|n| n.id == drag.note_id)
                {
                    let span = (note.end_tick - note.start_tick) as i64;
                    let raw_off =
                        (geom.x_to_tick(pos.x) as i64 - note.start_tick as i64).clamp(0, span - 1);
                    let min_o = if drag.point_index > 0 {
                        drag.points[drag.point_index - 1].offset_tick + 1
                    } else {
                        0
                    };
                    let max_o = drag
                        .points
                        .get(drag.point_index + 1)
                        .map_or(span - 1, |p| p.offset_tick - 1);
                    let off = raw_off.clamp(min_o.min(max_o), max_o.max(min_o));
                    let val_milli = (y_to_val(pos.y) * 1000.0 / 50.0)
                        .round()
                        .clamp(-3500.0, 3500.0) as i64;
                    if let Some(p) = drag.points.get_mut(drag.point_index) {
                        p.offset_tick = off;
                        p.value_milli = val_milli;
                    }
                }
                self.param_drag = Some(drag);
            } else {
                let result = self.session.upsert_pin(
                    drag.expected,
                    &drag.track_id,
                    &drag.note_id,
                    PinDraft::PitchOffset(drag.points.clone()),
                    &self.pin_host(),
                );
                self.report_edit(result, "已移动控制点（1 次拖动 = 1 步撤销）", ctx);
            }
        }

        if let Some(mut stroke) = self.curve_stroke.take() {
            if stroke.from_lane {
                if ui.input(|i| i.pointer.primary_down()) {
                    if let Some(pos) = ui.input(|i| i.pointer.interact_pos())
                        && let Some(note) = notes.iter().find(|n| n.id == stroke.note_id)
                    {
                        let span = (note.end_tick - note.start_tick) as i64;
                        let off = (geom.x_to_tick(pos.x) as i64 - note.start_tick as i64)
                            .clamp(0, span - 1);
                        let val_milli = (y_to_val(pos.y) * 1000.0 / 50.0)
                            .round()
                            .clamp(-3500.0, 3500.0) as i64;
                        if stroke
                            .points
                            .last()
                            .is_none_or(|last| (last.offset_tick - off).abs() >= 6)
                        {
                            stroke.points.push(LocalPoint {
                                offset_tick: off,
                                value_milli: val_milli,
                            });
                        } else if let Some(last) = stroke.points.last_mut() {
                            last.value_milli = val_milli;
                        }
                    }
                    self.curve_stroke = Some(stroke);
                } else if let Some(note) = notes.iter().find(|n| n.id == stroke.note_id) {
                    let span = (note.end_tick - note.start_tick) as i64;
                    let merged = merge_stroke_into_points(
                        &self.existing_pitch_points_for(&note.id, check),
                        &stroke.points,
                        span,
                    );
                    let res = self.session.upsert_pin(
                        stroke.expected,
                        &stroke.track_id,
                        &note.id,
                        PinDraft::PitchOffset(merged),
                        &self.pin_host(),
                    );
                    self.report_edit(res, "已手绘音高偏移（1 步记录，可试听）", ctx);
                }
            } else {
                self.curve_stroke = Some(stroke);
            }
        }
    }

    pub fn duration_row_layout(body: Rect) -> (Rect, Rect, Rect) {
        let lyric = Rect::from_min_max(
            Pos2::new(body.left(), body.top() + 1.0),
            Pos2::new(body.right(), body.top() + 21.0),
        );
        // 前发声行分上下两带：上方横条（中心 body.top()+33，条高 11px），下方独立标签带（中心 body.top()+50.5）。
        let pre = Rect::from_min_max(
            Pos2::new(body.left(), body.top() + 23.0),
            Pos2::new(body.right(), body.top() + 60.0),
        );
        let main_blocks = Rect::from_min_max(
            Pos2::new(body.left(), body.top() + 64.0),
            Pos2::new(body.right(), body.bottom() - 32.0),
        );
        (lyric, pre, main_blocks)
    }

    fn draw_duration_lane(
        &mut self,
        ui: &mut egui::Ui,
        body: Rect,
        geom: &TimelineGeom,
        ctx: &egui::Context,
        notes: &[NoteView],
        check: &parhelion_app::PinCheckReport,
    ) {
        self.ui_hit_rects
            .insert("duration_lane_body".to_owned(), body);
        let painter = ui.painter().clone();
        let dp = painter.with_clip_rect(Rect::from_min_max(
            Pos2::new(geom.left, body.top()),
            Pos2::new(geom.right, body.bottom()),
        ));
        let (lyric_row, pre_row, main_row) = Self::duration_row_layout(body);

        let gutter = Rect::from_min_max(
            Pos2::new(body.left(), body.top()),
            Pos2::new(geom.left, body.bottom()),
        );
        painter.rect_filled(gutter, 0.0, WELL_BG);
        for (lbl, cy) in [
            ("歌词", lyric_row.center().y),
            ("前发声", body.top() + 33.0),
            ("音素", main_row.center().y),
        ] {
            painter.text(
                Pos2::new(geom.left - 6.0, cy),
                Align2::RIGHT_CENTER,
                lbl,
                sans_font(10.0),
                if lbl == "前发声" { SKY } else { TEXT_MUTED },
            );
        }

        let tick_start = geom.x_to_tick(geom.left).floor() as i64;
        let tick_end = geom.x_to_tick(geom.right).ceil() as i64;
        let b0 = (tick_start.max(0) / 480) * 480;
        for t in (b0..=tick_end.max(0)).step_by(480usize) {
            let x = geom.tick_to_x(t as f64).round();
            dp.line_segment(
                [Pos2::new(x, body.top()), Pos2::new(x, body.bottom())],
                Stroke::new(
                    1.0,
                    if t % 1920 == 0 {
                        GRID_BAR.gamma_multiply(0.8)
                    } else {
                        GRID_BEAT.gamma_multiply(0.55)
                    },
                ),
            );
        }

        let mut boundary_hits: Vec<BoundaryHit> = Vec::new();
        let mut all_callouts: Vec<(f32, String, Color32)> = Vec::new();
        let tick_ms = 60_000.0 / (self.project_bpm() * 480.0);
        let ipa_mode = self.phoneme_ipa_mode;

        struct LaneBlock {
            note_id: String,
            index: usize,
            role: SegmentRole,
            ipa_text: String,
            py_text: String,
            s_tick: f64,
            e_tick: f64,
            note_start_tick: i64,
            min_dur_tick: i64,
            max_dur_tick: i64,
            in_pre_row: bool,
            pinned_eff: bool,
            pin_pending: bool,
            is_inapplicable: bool,
            pin_dur_tick: Option<i64>,
        }

        let mut blocks: Vec<LaneBlock> = Vec::new();
        let mut note_beat_xs: Vec<f32> = Vec::new();

        for note in notes {
            let x0 = geom.tick_to_x(note.start_tick as f64);
            let x1 = geom.tick_to_x(note.end_tick as f64);
            if x1 < geom.left || x0 > geom.right {
                continue;
            }
            if x0 >= geom.left && x0 <= geom.right {
                note_beat_xs.push(x0);
            }
            let duration_pin = check
                .pins_for_note(&note.id)
                .into_iter()
                .find(|p| p.kind == PinKind::Duration);

            // 歌词行：音符本身区间细底条 + 歌词 + 状态圆点（不挤文字）。
            let note_bar = Rect::from_min_max(
                Pos2::new(x0.max(geom.left), lyric_row.bottom() - 3.0),
                Pos2::new(x1.min(geom.right), lyric_row.bottom() - 0.5),
            );
            if note_bar.width() > 1.0 {
                dp.rect_filled(note_bar, 0.0, SKY.gamma_multiply(0.24));
            }
            let lc_left = x0.max(geom.left) + 4.0;
            let lc_right = (x1.min(geom.right) - 4.0).max(lc_left + 6.0);
            let dot_col = duration_pin.as_ref().map(|p| match p.status {
                PinStatus::Effective => HUMAN_GOLD,
                PinStatus::NeedsReview => SAND,
                _ => CORAL,
            });
            let dot_reserve = if dot_col.is_some() { 12.0 } else { 0.0 };
            if lc_right - lc_left > 8.0 {
                let ltext = if note.content.melisma_flag {
                    "–".to_owned()
                } else {
                    note.content.lyric.as_deref().unwrap_or("—").to_owned()
                };
                dp.with_clip_rect(Rect::from_min_max(
                    Pos2::new(lc_left, lyric_row.top()),
                    Pos2::new(
                        (lc_right - dot_reserve).max(lc_left + 8.0),
                        lyric_row.bottom(),
                    ),
                ))
                .text(
                    Pos2::new(lc_left, lyric_row.center().y - 0.5),
                    Align2::LEFT_CENTER,
                    ltext,
                    lyric_font(12.0),
                    TEXT_SECONDARY,
                );
            }
            if let Some(sc) = dot_col {
                dp.circle_filled(
                    Pos2::new(lc_right - 5.0, lyric_row.center().y - 0.5),
                    3.0,
                    sc,
                );
            }

            let tokens = self
                .phoneme_cache
                .get(&note.id)
                .cloned()
                .unwrap_or_else(|| phonetics::note_tokens(note));
            let eff_dur = check
                .lowered_durations
                .iter()
                .find(|(id, _)| id == &note.id)
                .map(|(_, v)| v.as_slice());

            let mut spans_f: Vec<(f64, f64, i64, i64)> = Vec::new();
            let real_spans = if self.preview_node.is_none() {
                self.token_timing_map
                    .get(&note.id)
                    .filter(|ts| ts.len() == tokens.len())
            } else {
                None
            };
            if let Some(ts) = real_spans {
                for t in ts {
                    spans_f.push((t.t0_tick, t.t1_tick, t.min_dur_tick, t.max_dur_tick));
                }
            } else {
                let weights = self.token_dur_map.get(&note.id).map(Vec::as_slice);
                let rr = phonetics::segment_tick_ranges_with_weights(
                    note.start_tick,
                    note.end_tick,
                    &tokens,
                    eff_dur,
                    weights,
                );
                for (s, e) in rr {
                    let span = (e - s) as i64;
                    spans_f.push((
                        s as f64,
                        e as f64,
                        (span / 3).max(12),
                        (span * 4).max(span + 16),
                    ));
                }
            }

            for (idx, (token, (sf, ef, mind, maxd))) in
                tokens.iter().zip(spans_f.iter()).enumerate()
            {
                let (s, e) = (*sf, *ef);
                if e <= s {
                    continue;
                }
                let pin_seg = duration_pin
                    .as_ref()
                    .and_then(|p| p.durations.iter().find(|d| d.index as usize == idx));
                let pinned_eff =
                    eff_dur.is_some_and(|vals| vals.iter().any(|(i, _)| *i as usize == idx));
                let pin_pending = !pinned_eff && pin_seg.is_some();
                let is_inapplicable = pin_pending
                    && duration_pin
                        .as_ref()
                        .is_some_and(|p| p.status == PinStatus::Inapplicable);
                let drag_left_edge = token.role == SegmentRole::Onset;
                blocks.push(LaneBlock {
                    note_id: note.id.clone(),
                    index: idx,
                    role: token.role,
                    ipa_text: token.ipa_label(),
                    py_text: token.pinyin_label(),
                    s_tick: s,
                    e_tick: e,
                    note_start_tick: note.start_tick as i64,
                    min_dur_tick: *mind,
                    max_dur_tick: (*maxd).max(*mind),
                    in_pre_row: drag_left_edge,
                    pinned_eff,
                    pin_pending,
                    is_inapplicable,
                    pin_dur_tick: pin_seg.map(|d| d.duration_tick),
                });
            }
        }

        blocks.sort_by(|a, b| a.s_tick.total_cmp(&b.s_tick).then(a.index.cmp(&b.index)));

        // 字首拍点虚线先画（置于横条与标签背板之下，绝不穿过文字）：位置与标尺音符起点精确一致。
        for x0 in &note_beat_xs {
            dashed_line(
                &dp,
                Pos2::new(x0.round(), pre_row.top()),
                Pos2::new(x0.round(), main_row.bottom() + 1.0),
                Stroke::new(1.2, Color32::from_rgba_unmultiplied(230, 236, 248, 115)),
                4.0,
                3.5,
            );
            dp.add(Shape::convex_polygon(
                vec![
                    Pos2::new(x0.round() - 3.2, pre_row.top() + 0.5),
                    Pos2::new(x0.round() + 3.2, pre_row.top() + 0.5),
                    Pos2::new(x0.round(), pre_row.top() + 4.2),
                ],
                Color32::from_rgba_unmultiplied(230, 236, 248, 185),
                Stroke::NONE,
            ));
        }

        // 前发声行三段顺序：① 拍点线 → ② 全部横条/左缘短竖手柄/目标底纹 → ③ 独立标签带内保序标签 + 引线。
        // 标签带与横条 y 区间完全分离，标签永不压条、不被后画的条盖住，也不会串到邻字黄条旁。
        let cy_bar = body.top() + 33.0;
        let label_y = body.top() + 50.5;
        let mut pre_vis: Vec<(usize, f32, f32)> = Vec::new();
        for (blk_idx, blk) in blocks.iter().enumerate() {
            if !blk.in_pre_row {
                continue;
            }
            let bx0_raw = geom.tick_to_x(blk.s_tick);
            let bx1_raw = geom.tick_to_x(blk.e_tick);
            if bx1_raw < geom.left || bx0_raw > geom.right {
                continue;
            }
            let bx0 = bx0_raw.max(geom.left + 1.0);
            let bx1 = (bx1_raw.round() - 0.5).max(bx0 + 5.0).min(geom.right - 0.5);
            let rect =
                Rect::from_min_max(Pos2::new(bx0, cy_bar - 5.5), Pos2::new(bx1, cy_bar + 5.5));
            pre_vis.push((blk_idx, bx0_raw, bx1_raw));
            let (fill_c, border_c) = if blk.pinned_eff {
                (Color32::from_rgb(74, 59, 28), HUMAN_GOLD)
            } else if blk.pin_pending && blk.is_inapplicable {
                (Color32::from_rgb(56, 32, 34), CORAL)
            } else if blk.pin_pending {
                (Color32::from_rgb(58, 48, 30), SAND)
            } else {
                (Color32::from_rgb(30, 62, 86), SKY.gamma_multiply(0.85))
            };
            dp.rect_filled(rect, cr(4.0), fill_c);
            if blk.pin_pending {
                dashed_polyline(
                    &dp,
                    &[
                        rect.left_top(),
                        rect.right_top(),
                        rect.right_bottom(),
                        rect.left_bottom(),
                    ],
                    true,
                    Stroke::new(1.2, border_c),
                    4.0,
                    3.0,
                );
            } else {
                dp.rect_stroke(
                    rect,
                    cr(4.0),
                    Stroke::new(1.1, border_c),
                    StrokeKind::Inside,
                );
            }
            // 左缘 2.4px 短竖手柄（不再用圆点，窄条不堆叠）。
            let hx = bx0_raw.clamp(geom.left + 1.2, geom.right - 1.2);
            dp.rect_filled(
                Rect::from_center_size(Pos2::new(hx, cy_bar), Vec2::new(2.4, 11.0)),
                cr(1.0),
                border_c,
            );

            if blk.pin_pending
                && let Some(pdur) = blk.pin_dur_tick
            {
                let target_a_tick = blk.e_tick - pdur as f64;
                let gx = geom.tick_to_x(target_a_tick);
                let zx0 = gx.min(bx0_raw);
                let zx1 = gx.max(bx0_raw);
                if zx1 > zx0 {
                    dp.rect_filled(
                        Rect::from_min_max(
                            Pos2::new(zx0, cy_bar - 5.5),
                            Pos2::new(zx1, cy_bar + 5.5),
                        ),
                        0.0,
                        SAND.gamma_multiply(0.14),
                    );
                }
                dashed_line(
                    &dp,
                    Pos2::new(gx, cy_bar - 6.5),
                    Pos2::new(gx, cy_bar + 6.5),
                    Stroke::new(1.3, SAND),
                    3.0,
                    2.5,
                );
            }

            if self.preview_node.is_none() {
                let min_d = blk.min_dur_tick.clamp(12, 7600);
                let max_d = blk.max_dur_tick.clamp(min_d, 7680);
                let cur_d = (blk.e_tick - blk.s_tick).round() as i64;
                boundary_hits.push(BoundaryHit {
                    x: bx0_raw,
                    y: cy_bar,
                    note_id: blk.note_id.clone(),
                    index: blk.index as u64,
                    fixed_abs_tick: blk.e_tick,
                    drag_left_edge: true,
                    duration_tick: cur_d.clamp(min_d, max_d),
                    min_dur_tick: min_d,
                    max_dur_tick: max_d,
                });
            }
            self.ui_hit_rects.insert(
                format!("pre_handle_{}_{}", blk.note_id, blk.index),
                Rect::from_center_size(Pos2::new(hx, cy_bar), Vec2::new(14.0, 15.0)),
            );
        }

        // 标签带内按 s_tick 顺序排版：默认居中于自己的条，冲突时最小右移并始终画引线连回自己的条。
        // 绝不丢标签、绝不向右盲扫造成串字。
        let mut last_right = geom.left - 10.0;
        for (bi, bx0_raw, bx1_raw) in &pre_vis {
            let blk = &blocks[*bi];
            let cx = (bx0_raw + bx1_raw) * 0.5;
            let cur_ms = (blk.e_tick - blk.s_tick) * tick_ms;
            let label = if ipa_mode {
                blk.ipa_text.clone()
            } else {
                blk.py_text.clone()
            };
            let (txt_full, txt_compact, txt_col) = if blk.pin_pending
                && let Some(pdur) = blk.pin_dur_tick
            {
                let pms = pdur as f64 * tick_ms;
                (
                    format!("{label} {cur_ms:.0}→{pms:.0} ms"),
                    format!("{label} {cur_ms:.0}→{pms:.0}"),
                    SAND,
                )
            } else {
                (
                    format!("{label} {cur_ms:.0} ms"),
                    format!("{label} {cur_ms:.0}"),
                    if blk.pinned_eff {
                        HUMAN_GOLD
                    } else {
                        TEXT_PRIMARY
                    },
                )
            };
            let font = sans_font(10.0);
            let full_tw = dp
                .layout_no_wrap(txt_full.clone(), font.clone(), txt_col)
                .size()
                .x;
            let mut txt = txt_full;
            let mut tw = full_tw;
            let min_left = geom.left + 2.0;
            let place = |w: f32, last_r: f32| {
                let ideal = cx - w * 0.5;
                let hi = (geom.right - w - 2.0).max(min_left);
                ideal.max(last_r + 5.0).clamp(min_left, hi)
            };
            let mut left = place(tw, last_right);
            if left - (cx - tw * 0.5) > 36.0 {
                let compact_tw = dp
                    .layout_no_wrap(txt_compact.clone(), font.clone(), txt_col)
                    .size()
                    .x;
                let compact_left = place(compact_tw, last_right);
                if compact_left - (cx - compact_tw * 0.5) < left - (cx - tw * 0.5) {
                    txt = txt_compact;
                    tw = compact_tw;
                    left = compact_left;
                }
            }
            if left + tw > geom.right - 2.0 {
                left = (geom.right - tw - 2.0).max(min_left);
            }
            let anchor_x = cx.clamp(left + 4.0, (left + tw - 4.0).max(left + 4.0));
            let chip = Rect::from_center_size(
                Pos2::new(left + tw * 0.5, label_y),
                Vec2::new(tw + 6.0, 14.0),
            );
            dp.line_segment(
                [
                    Pos2::new(cx, cy_bar + 5.5),
                    Pos2::new(anchor_x, chip.top() + 0.5),
                ],
                Stroke::new(0.95, txt_col.gamma_multiply(0.72)),
            );
            dp.rect_filled(
                chip,
                cr(3.0),
                Color32::from_rgba_unmultiplied(18, 26, 38, 232),
            );
            dp.text(
                Pos2::new(left + 3.0, label_y),
                Align2::LEFT_CENTER,
                &txt,
                font,
                txt_col,
            );
            last_right = (left + tw + 6.0).max(last_right);
        }

        // 第二遍画音素主块行（韵母与韵尾，不与前发声声母挤一行）。
        for blk in &blocks {
            if blk.in_pre_row {
                continue;
            }
            let bx0_raw = geom.tick_to_x(blk.s_tick);
            let bx1_raw = geom.tick_to_x(blk.e_tick);
            if bx1_raw < geom.left || bx0_raw > geom.right {
                continue;
            }
            let bx0 = bx0_raw.round() + 0.75;
            let bx1 = (bx1_raw.round() - 0.75).max(bx0 + 2.0);
            let rect = Rect::from_min_max(
                Pos2::new(bx0, main_row.top()),
                Pos2::new(bx1.max(bx0 + 2.0).min(geom.right), main_row.bottom()),
            );
            let (base_fill, border_col, border_w, label_col, role_strip) = if blk.pinned_eff {
                (
                    Color32::from_rgb(74, 59, 28),
                    HUMAN_GOLD,
                    1.5,
                    HUMAN_GOLD,
                    HUMAN_GOLD,
                )
            } else if blk.pin_pending && blk.is_inapplicable {
                (Color32::from_rgb(56, 32, 34), CORAL, 1.4, CORAL, CORAL)
            } else if blk.pin_pending {
                (Color32::from_rgb(54, 47, 34), SAND, 1.4, SAND, SAND)
            } else {
                match blk.role {
                    SegmentRole::Nucleus => (
                        Color32::from_rgb(48, 68, 100),
                        BORDER_CONTROL.gamma_multiply(0.85),
                        1.0,
                        TEXT_PRIMARY,
                        Color32::from_rgb(112, 158, 214),
                    ),
                    _ => (
                        Color32::from_rgb(36, 44, 60),
                        BORDER_CONTROL.gamma_multiply(0.65),
                        1.0,
                        TEXT_SECONDARY,
                        Color32::from_rgb(126, 138, 162),
                    ),
                }
            };
            dp.rect_filled(rect, cr(3.0), base_fill);
            // Nucleus 块左端早于字首拍点的部分（onglide/voice_lag 拍前过渡）铺浅青色层，与图例一致。
            if blk.role == SegmentRole::Nucleus && blk.s_tick < blk.note_start_tick as f64 {
                let nx = geom
                    .tick_to_x(blk.note_start_tick as f64)
                    .min(rect.right() - 1.0);
                if nx > rect.left() + 0.5 {
                    dp.rect_filled(
                        Rect::from_min_max(
                            Pos2::new(rect.left() + 0.5, rect.top() + 1.0),
                            Pos2::new(nx, rect.bottom() - 1.0),
                        ),
                        0.0,
                        Color32::from_rgba_unmultiplied(140, 205, 245, 28),
                    );
                }
            }
            dp.rect_filled(
                Rect::from_min_max(
                    Pos2::new(rect.left() + 3.0, rect.top()),
                    Pos2::new(
                        (rect.right() - 3.0).max(rect.left() + 3.0),
                        rect.top() + 3.0,
                    ),
                ),
                0.0,
                role_strip,
            );
            if blk.pin_pending {
                dashed_polyline(
                    &dp,
                    &[
                        rect.left_top(),
                        rect.right_top(),
                        rect.right_bottom(),
                        rect.left_bottom(),
                    ],
                    true,
                    Stroke::new(1.3, border_col),
                    4.0,
                    3.0,
                );
            } else {
                dp.rect_stroke(
                    rect,
                    cr(3.0),
                    Stroke::new(border_w, border_col),
                    StrokeKind::Inside,
                );
            }

            let cur_ms = (blk.e_tick - blk.s_tick) * tick_ms;
            let label = if ipa_mode {
                blk.ipa_text.clone()
            } else {
                blk.py_text.clone()
            };
            let ms_text = if blk.pin_pending
                && let Some(pdur) = blk.pin_dur_tick
            {
                let pms = pdur as f64 * tick_ms;
                if rect.width() >= 62.0 {
                    format!("{cur_ms:.0}→{pms:.0}ms")
                } else {
                    format!("{pms:.0}ms")
                }
            } else {
                format!("{cur_ms:.0} ms")
            };
            let label_font = sans_font(13.0);
            let label_w = dp
                .layout_no_wrap(label.clone(), label_font.clone(), label_col)
                .size()
                .x;
            // 标签与 ms 按块在视口内的可见段居中与判断宽度：靠边被裁一半的块不会把字切残成别的字母。
            let vis_l = rect.left().max(geom.left);
            let vis_r = rect.right().min(geom.right);
            let vis_w = vis_r - vis_l;
            let label_cx = (vis_l + vis_r) * 0.5;
            let co_cx = label_cx.clamp(geom.left + 4.0, (geom.right - 4.0).max(geom.left + 4.0));
            if vis_w >= label_w + 6.0 {
                let cp = dp.with_clip_rect(Rect::from_min_max(
                    Pos2::new(vis_l + 1.0, rect.top() + 2.0),
                    Pos2::new((vis_r - 1.0).max(vis_l + 2.0), rect.bottom() - 2.0),
                ));
                cp.text(
                    Pos2::new(label_cx, rect.center().y - 10.0),
                    Align2::CENTER_CENTER,
                    &label,
                    label_font,
                    label_col,
                );
                let ms_col = if blk.pinned_eff {
                    HUMAN_GOLD
                } else if blk.pin_pending {
                    SAND
                } else {
                    TEXT_MUTED
                };
                let ms_w = cp
                    .layout_no_wrap(ms_text.clone(), mono_font(10.0), ms_col)
                    .size()
                    .x;
                if vis_w >= ms_w + 5.0 {
                    cp.text(
                        Pos2::new(label_cx, rect.center().y + 12.0),
                        Align2::CENTER_CENTER,
                        &ms_text,
                        mono_font(10.0),
                        ms_col,
                    );
                } else {
                    // 可见段放得下名字但放不下 ms 时，ms 带名字走块外引线，不能凭空消失或切半。
                    all_callouts.push((co_cx, format!("{label} {ms_text}"), ms_col));
                }
            } else {
                let cx = co_cx;
                let co_ms = if blk.pin_pending
                    && let Some(pdur) = blk.pin_dur_tick
                {
                    format!("{label}→{:.0}ms", pdur as f64 * tick_ms)
                } else {
                    format!("{label} {cur_ms:.0} ms")
                };
                all_callouts.push((cx, co_ms, if blk.pin_pending { SAND } else { label_col }));
            }

            if blk.pin_pending
                && let Some(pdur) = blk.pin_dur_tick
            {
                let target_b_tick = blk.s_tick + pdur as f64;
                let gx = geom.tick_to_x(target_b_tick);
                let ghost_col = if blk.is_inapplicable { CORAL } else { SAND };
                dashed_line(
                    &dp,
                    Pos2::new(gx, main_row.top() - 2.0),
                    Pos2::new(gx, main_row.bottom() + 2.0),
                    Stroke::new(1.4, ghost_col),
                    3.5,
                    3.0,
                );
            }

            if self.preview_node.is_none() {
                let hx = geom.tick_to_x(blk.e_tick);
                if !boundary_hits
                    .iter()
                    .any(|h| (h.x - hx).abs() < 1.0 && (h.y - main_row.center().y).abs() < 2.0)
                {
                    let min_d = blk.min_dur_tick.clamp(12, 7600);
                    let max_d = blk.max_dur_tick.clamp(min_d, 7680);
                    let cur_d = (blk.e_tick - blk.s_tick).round() as i64;
                    boundary_hits.push(BoundaryHit {
                        x: hx,
                        y: main_row.center().y,
                        note_id: blk.note_id.clone(),
                        index: blk.index as u64,
                        fixed_abs_tick: blk.s_tick,
                        drag_left_edge: false,
                        duration_tick: cur_d.clamp(min_d, max_d),
                        min_dur_tick: min_d,
                        max_dur_tick: max_d,
                    });
                    let grip_c = if blk.pinned_eff {
                        HUMAN_GOLD
                    } else if blk.pin_pending {
                        SAND
                    } else {
                        BORDER_CONTROL
                    };
                    dp.rect_filled(
                        Rect::from_center_size(
                            Pos2::new(hx, main_row.center().y),
                            Vec2::new(2.2, 16.0),
                        ),
                        cr(1.0),
                        grip_c.gamma_multiply(0.85),
                    );
                }
            }
        }

        // 窄韵尾引线标签：绝大多数只占一行、直落到块正下方。
        all_callouts.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut row_last_right = [-1e9f32; 2];
        for (cx, text, col) in &all_callouts {
            let font = sans_font(10.5);
            let tw = dp.layout_no_wrap(text.clone(), font.clone(), *col).size().x;
            let mut best_row = 0usize;
            let mut best_left = 0.0f32;
            let mut best_cost = f32::INFINITY;
            for (row, last_r) in row_last_right.iter().enumerate() {
                let left = (cx - tw * 0.5)
                    .max(*last_r + 6.0)
                    .max(geom.left + 2.0)
                    .min((geom.right - tw - 2.0).max(geom.left + 2.0));
                let cost = (left - (cx - tw * 0.5)).abs() + (row as f32) * 30.0;
                if left + tw <= geom.right - 1.0 && cost < best_cost {
                    best_cost = cost;
                    best_row = row;
                    best_left = left;
                }
            }
            if !best_cost.is_finite() {
                best_left = row_last_right[0].max(geom.left + 2.0);
            }
            let left_x = best_left;
            let ty = main_row.bottom() + 10.5 + (best_row as f32) * 14.5;
            let anchor_x = (left_x + tw * 0.5).clamp(left_x + 2.0, left_x + tw - 2.0);
            dp.line_segment(
                [
                    Pos2::new(*cx, main_row.bottom() + 0.5),
                    Pos2::new(anchor_x, ty - 5.0),
                ],
                Stroke::new(0.9, col.gamma_multiply(0.65)),
            );
            dp.text(Pos2::new(left_x, ty), Align2::LEFT_CENTER, text, font, *col);
            row_last_right[best_row] = left_x + tw;
        }

        self.handle_duration_drag(ui, body, geom, notes, &boundary_hits, ctx);
    }

    fn handle_duration_drag(
        &mut self,
        ui: &mut egui::Ui,
        body: Rect,
        geom: &TimelineGeom,
        _notes: &[NoteView],
        boundaries: &[BoundaryHit],
        ctx: &egui::Context,
    ) {
        let timeline_body = Rect::from_min_max(
            Pos2::new(geom.left, body.top() + 22.0),
            Pos2::new(geom.right, body.bottom() - 4.0),
        );
        let response = ui.interact(
            timeline_body,
            ui.id().with("duration_lane"),
            Sense::click_and_drag(),
        );
        let (pre_r, main_r) = {
            let (_, p, m) = Self::duration_row_layout(body);
            (p, m)
        };

        if response.hovered()
            && let Some(pos) = ui.input(|i| i.pointer.hover_pos())
            && let Some(hit) = boundaries
                .iter()
                .find(|h| (h.x - pos.x).abs() < 7.0 && (h.y - pos.y).abs() < 14.0)
        {
            ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            if self.duration_boundary_drag.is_none()
                && self.capture.as_ref().is_none_or(|c| !c.is_sequence())
            {
                let tip = if hit.drag_left_edge {
                    "拖左缘改提前量 · 主韵起点不动"
                } else {
                    "拖右缘改音素时长 · 拍点不动"
                };
                let tl = ui.ctx().layer_painter(egui::LayerId::new(
                    egui::Order::Foreground,
                    egui::Id::new("duration_handle_tip"),
                ));
                let tw = tl
                    .layout_no_wrap(tip.to_owned(), sans_font(10.5), TEXT_PRIMARY)
                    .size()
                    .x;
                let tx = (pos.x - tw * 0.5 - 10.0).clamp(
                    geom.left + 4.0,
                    (geom.right - tw - 24.0).max(geom.left + 4.0),
                );
                let ty = (pos.y - 34.0).clamp(
                    body.top() + 2.0,
                    (body.bottom() - 26.0).max(body.top() + 2.0),
                );
                let tr = Rect::from_min_size(Pos2::new(tx, ty), Vec2::new(tw + 20.0, 24.0));
                tl.rect_filled(
                    tr,
                    cr(4.0),
                    Color32::from_rgba_unmultiplied(18, 24, 36, 246),
                );
                tl.rect_stroke(
                    tr,
                    cr(4.0),
                    Stroke::new(1.0, HUMAN_GOLD_DIM),
                    StrokeKind::Inside,
                );
                tl.text(
                    Pos2::new(tr.left() + 10.0, tr.center().y),
                    Align2::LEFT_CENTER,
                    tip,
                    sans_font(10.5),
                    TEXT_PRIMARY,
                );
            }
        }

        if response.drag_started()
            && self.preview_node.is_none()
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
            && let Some(hit) = boundaries
                .iter()
                .find(|h| (h.x - origin.x).abs() < 9.0 && (h.y - origin.y).abs() < 15.0)
        {
            self.duration_boundary_drag = Some(DurationBoundaryDrag {
                track_id: self.track.clone(),
                note_id: hit.note_id.clone(),
                index: hit.index,
                fixed_abs_tick: hit.fixed_abs_tick,
                drag_left_edge: hit.drag_left_edge,
                duration_tick: hit.duration_tick,
                min_dur_tick: hit.min_dur_tick,
                max_dur_tick: hit.max_dur_tick,
                expected: self.displayed_pin,
            });
        }

        if let Some(mut drag) = self.duration_boundary_drag.take() {
            if ui.input(|i| i.pointer.primary_down()) {
                if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                    let cur_tick = geom.x_to_tick(pos.x);
                    let raw_d = if drag.drag_left_edge {
                        drag.fixed_abs_tick - cur_tick
                    } else {
                        cur_tick - drag.fixed_abs_tick
                    };
                    let snapped = ((raw_d / 4.0).round() as i64) * 4;
                    let lo = drag.min_dur_tick.max(12);
                    let hi = drag.max_dur_tick.max(lo);
                    drag.duration_tick = snapped.clamp(lo, hi);
                }
                let other_edge_tick = if drag.drag_left_edge {
                    drag.fixed_abs_tick - drag.duration_tick as f64
                } else {
                    drag.fixed_abs_tick + drag.duration_tick as f64
                };
                let xa = geom.tick_to_x(drag.fixed_abs_tick.min(other_edge_tick));
                let xb = geom.tick_to_x(drag.fixed_abs_tick.max(other_edge_tick));
                let (bt, bb) = if drag.drag_left_edge {
                    (pre_r.top(), pre_r.bottom())
                } else {
                    (main_r.top(), main_r.bottom())
                };
                let painter = ui.painter().with_clip_rect(body);
                painter.rect_filled(
                    Rect::from_min_max(Pos2::new(xa, bt), Pos2::new(xb.max(xa + 2.0), bb)),
                    0.0,
                    HUMAN_GOLD.gamma_multiply(0.2),
                );
                let edge_x = geom.tick_to_x(other_edge_tick);
                painter.line_segment(
                    [Pos2::new(edge_x, bt - 2.0), Pos2::new(edge_x, bb + 2.0)],
                    Stroke::new(2.2, HUMAN_GOLD),
                );
                let ms = drag.duration_tick as f64 * 60_000.0 / (self.project_bpm() * 480.0);
                let label = if drag.drag_left_edge {
                    format!("前发声 {ms:.0} ms")
                } else {
                    format!("{ms:.0} ms")
                };
                let tw = painter
                    .layout_no_wrap(label.clone(), sans_font(11.0), HUMAN_GOLD)
                    .size()
                    .x
                    + 20.0;
                let tag = Rect::from_center_size(
                    Pos2::new(
                        edge_x.clamp(
                            geom.left + tw * 0.5,
                            (geom.right - tw * 0.5).max(geom.left + tw * 0.5),
                        ),
                        body.top() + 12.0,
                    ),
                    Vec2::new(tw.max(86.0), 21.0),
                );
                painter.rect_filled(tag, cr(4.0), WELL_BG);
                painter.rect_stroke(
                    tag,
                    cr(4.0),
                    Stroke::new(1.0, HUMAN_GOLD),
                    StrokeKind::Inside,
                );
                text_center(&painter, tag, &label, sans_font(11.0), HUMAN_GOLD);
                self.duration_boundary_drag = Some(drag);
            } else {
                let is_left = drag.drag_left_edge;
                let res = self.session.upsert_pin(
                    drag.expected,
                    &drag.track_id,
                    &drag.note_id,
                    PinDraft::Duration {
                        index: drag.index,
                        duration_tick: drag.duration_tick,
                    },
                    &self.pin_host(),
                );
                let ms = drag.duration_tick as f64 * 60_000.0 / (self.project_bpm() * 480.0);
                let msg = if is_left {
                    let tok_lbl = self
                        .phoneme_cache
                        .get(&drag.note_id)
                        .and_then(|ts| ts.get(drag.index as usize))
                        .map(|t| t.ipa_label())
                        .unwrap_or_else(|| "声母".to_owned());
                    format!("前发声 {tok_lbl} 已设为 {ms:.0} ms（主韵起点不动）")
                } else {
                    format!("音素时长已设为 {ms:.0} ms（已写入试听取值）")
                };
                self.report_edit(res, msg, ctx);
                self.draft = self.make_draft(&self.track.clone(), &drag.note_id);
                if let Some(d) = self.draft.as_mut() {
                    d.duration_index = drag.index;
                    d.duration_value = drag.duration_tick;
                    d.initial_duration_value = drag.duration_tick;
                }
            }
        }
    }

    fn draw_history_strip(&mut self, ui: &mut egui::Ui, rect: Rect, ctx: &egui::Context) {
        let painter = ui.painter().clone();
        painter.rect_filled(rect, cr(6.0), Color32::from_rgb(24, 30, 43));
        painter.rect_stroke(
            rect,
            cr(6.0),
            Stroke::new(1.2, ELEVATED_BORDER),
            StrokeKind::Inside,
        );

        let header = Rect::from_min_max(
            rect.left_top(),
            Pos2::new(rect.right(), (rect.top() + 28.0).min(rect.bottom())),
        );
        painter.rect_filled(header, 0.0, Color32::from_rgb(32, 39, 56));
        painter.line_segment(
            [header.left_bottom(), header.right_bottom()],
            Stroke::new(1.0, BORDER_SUBTLE),
        );
        let nodes = self.session.history_nodes();
        painter.text(
            Pos2::new(header.left() + 12.0, header.center().y),
            Align2::LEFT_CENTER,
            format!("时光机 · 历史版本（共 {} 个版本）", nodes.len()),
            semi_font(11.5),
            TEXT_PRIMARY,
        );
        painter.text(
            Pos2::new(header.right() - 12.0, header.center().y),
            Align2::RIGHT_CENTER,
            "点击卡片只读预览 · Esc 或上方按钮回到现在",
            sans_font(10.5),
            TEXT_MUTED,
        );

        let cursor_pin = self.session.history_pin();
        let avail_w = (rect.width() - 24.0).max(120.0);
        let max_cards = ((avail_w + 10.0) / 86.0).floor().max(1.0) as usize;
        let shown_count = nodes.len().min(max_cards);
        let start_idx = if nodes.len() > shown_count {
            let cursor_idx = nodes
                .iter()
                .position(|n| n.pin == cursor_pin)
                .unwrap_or(nodes.len() - 1);
            cursor_idx
                .saturating_sub(shown_count / 2)
                .min(nodes.len() - shown_count)
        } else {
            0
        };
        let shown: Vec<_> = nodes.iter().skip(start_idx).take(shown_count).collect();
        let gap = 8.0f32;
        let card_w = if shown.is_empty() {
            80.0
        } else {
            ((avail_w - gap * shown.len().saturating_sub(1) as f32) / shown.len() as f32)
                .clamp(64.0, 108.0)
        };
        let cards_h = (rect.bottom() - header.bottom() - 12.0).max(40.0);
        let top = header.bottom() + 6.0;

        for (i, node) in shown.iter().enumerate() {
            let x0 = rect.left() + 12.0 + i as f32 * (card_w + gap);
            let card =
                Rect::from_min_max(Pos2::new(x0, top), Pos2::new(x0 + card_w, top + cards_h));
            let is_cursor = node.pin == cursor_pin;
            let is_preview = self
                .preview_node
                .as_ref()
                .is_some_and(|(p, _)| *p == node.pin);
            let border = if is_preview {
                Stroke::new(1.8, SELECTION)
            } else if is_cursor {
                Stroke::new(1.5, HUMAN_GOLD)
            } else {
                Stroke::new(1.0, BORDER_SUBTLE)
            };
            painter.rect_filled(card, cr(5.0), ELEVATED_BG);
            painter.rect_stroke(card, cr(5.0), border, StrokeKind::Inside);

            // 顶部编号与状态角标
            painter.text(
                Pos2::new(card.left() + 6.0, card.top() + 9.0),
                Align2::LEFT_CENTER,
                format!("#{}", start_idx + i),
                mono_font(9.5),
                TEXT_MUTED,
            );
            if is_preview || is_cursor {
                let tag = if is_preview { "预览" } else { "当前" };
                let col = if is_preview { SELECTION } else { HUMAN_GOLD };
                let tr = Rect::from_min_size(
                    Pos2::new(card.right() - 31.0, card.top() + 3.5),
                    Vec2::new(26.0, 13.0),
                );
                painter.rect_filled(tr, cr(3.0), col.gamma_multiply(0.18));
                text_center(&painter, tr, tag, sans_font(9.0), col);
            }

            // 迷你卷帘缩略图：用该版本快照的真实音符画小色条（拆开/合回一眼可辨）。
            if cards_h >= 64.0 {
                let thumb = Rect::from_min_max(
                    Pos2::new(card.left() + 6.0, card.top() + 17.0),
                    Pos2::new(
                        card.right() - 6.0,
                        card.top() + (cards_h * 0.52).min(cards_h - 28.0),
                    ),
                );
                painter.rect_filled(thumb, cr(3.0), WELL_BG);
                if let Ok(snap) = self.session.snapshot_at(node.pin) {
                    let all_notes: Vec<&NoteView> =
                        snap.tracks.iter().flat_map(|t| t.notes.iter()).collect();
                    if !all_notes.is_empty() {
                        let min_t =
                            all_notes.iter().map(|n| n.start_tick).min().unwrap_or(0) as f64;
                        let max_t = all_notes
                            .iter()
                            .map(|n| n.end_tick)
                            .max()
                            .unwrap_or(1)
                            .max(1) as f64;
                        let min_p = all_notes
                            .iter()
                            .map(|n| n.content.pitch)
                            .min()
                            .unwrap_or(55)
                            - 1;
                        let max_p = all_notes
                            .iter()
                            .map(|n| n.content.pitch)
                            .max()
                            .unwrap_or(72)
                            + 1;
                        let lead_count = snap.track("lead").map_or(0, |t| t.notes.len());
                        let tp = painter.with_clip_rect(thumb.shrink(2.0));
                        for n in &all_notes {
                            let fx0 = (n.start_tick as f64 - min_t) / (max_t - min_t).max(1.0);
                            let fx1 = (n.end_tick as f64 - min_t) / (max_t - min_t).max(1.0);
                            let py = if max_p > min_p {
                                (max_p - n.content.pitch) as f32 / (max_p - min_p) as f32
                            } else {
                                0.5
                            };
                            let bx0 = thumb.left() + 2.0 + fx0 as f32 * (thumb.width() - 4.0);
                            let bx1 = thumb.left() + 2.0 + fx1 as f32 * (thumb.width() - 4.0);
                            let by = thumb.top() + 2.0 + py * (thumb.height() - 6.0);
                            let is_lead =
                                snap.track("lead").is_some_and(|t| t.note(&n.id).is_some());
                            let col = if !is_lead {
                                SKY.gamma_multiply(0.4)
                            } else if n.content.melisma_flag {
                                Color32::from_rgb(122, 198, 212)
                            } else {
                                NOTE_BORDER
                            };
                            let bx1_gap = (bx1 - 1.2).max(bx0 + 1.6);
                            tp.rect_filled(
                                Rect::from_min_max(
                                    Pos2::new(bx0, by - 2.3),
                                    Pos2::new(bx1_gap.min(bx1.max(bx0 + 1.6)), by + 2.3),
                                ),
                                cr(1.0),
                                col,
                            );
                        }
                        let cnt_txt = format!("{lead_count}音");
                        let cf = sans_font(9.0);
                        let cw = painter
                            .layout_no_wrap(cnt_txt.clone(), cf.clone(), TEXT_SECONDARY)
                            .size()
                            .x
                            + 6.0;
                        let pr = Rect::from_min_max(
                            Pos2::new(thumb.right() - cw - 1.5, thumb.bottom() - 12.5),
                            Pos2::new(thumb.right() - 1.5, thumb.bottom() - 1.5),
                        );
                        painter.rect_filled(
                            pr,
                            cr(2.5),
                            Color32::from_rgba_unmultiplied(14, 20, 30, 228),
                        );
                        text_center(&painter, pr, &cnt_txt, cf, TEXT_SECONDARY);
                    }
                }
            }

            // 操作名（裁剪在卡片内，绝不溢出压邻卡）
            let lbl = history_label_zh(node.label.as_deref());
            let label_rect = Rect::from_min_max(
                Pos2::new(card.left() + 5.0, card.bottom() - 22.0),
                Pos2::new(card.right() - 5.0, card.bottom() - 5.0),
            );
            painter.with_clip_rect(label_rect).text(
                label_rect.center(),
                Align2::CENTER_CENTER,
                lbl,
                sans_font(10.0),
                if is_cursor { HUMAN_GOLD } else { TEXT_PRIMARY },
            );

            self.ui_hit_rects
                .insert(format!("hist_card_{}", node.pin.value()), card);
            let hit = ui.interact(
                card,
                ui.id().with(("history_node", node.pin.value())),
                Sense::click(),
            );
            let tip = format!(
                "版本 #{}
操作：{}
状态：{}
点击只读预览此版本，不改工程",
                start_idx + i,
                lbl,
                if node.has_checkpoint {
                    "含检查点"
                } else {
                    "普通历史版本"
                }
            );
            let hit = hit.on_hover_text(tip);
            if hit.clicked() {
                match self.session.snapshot_at(node.pin) {
                    Ok(snap) => {
                        self.preview_node = Some((node.pin, snap));
                        self.set_status(
                            format!("只读预览「{lbl}」 · 工程未改动，可随时退出预览回到现在"),
                            StatusKind::Info,
                        );
                    }
                    Err(e) => self.flash(app_error_zh(&e), StatusKind::Error, ctx),
                }
            }
        }
    }
}

fn hit_note_at(hit_list: &[(Rect, String)], notes: &[NoteView], pos: Pos2) -> Option<NoteView> {
    for (r, id) in hit_list.iter().rev() {
        if r.contains(pos) {
            return notes.iter().find(|n| &n.id == id).cloned();
        }
    }
    None
}

fn local_lane_double(slot: &mut Option<(Pos2, f64)>, pos: Pos2, now: f64) -> bool {
    let is_double = slot
        .as_ref()
        .is_some_and(|(lp, lt)| now - *lt < 0.32 && lp.distance(pos) < 7.0);
    if is_double {
        *slot = None;
    } else {
        *slot = Some((pos, now));
    }
    is_double
}

fn snap_label(snap: u64) -> String {
    format!("1/{}", (1920 / snap.max(1)).max(1))
}

fn tool_button(
    ui: &mut egui::Ui,
    icon: Icon,
    label: &str,
    shortcut: &str,
    active: bool,
    tip: &str,
    show_shortcut: bool,
) -> egui::Response {
    let font_l = semi_font(11.5);
    let label_w = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font_l.clone(), TEXT_PRIMARY)
        .size()
        .x;
    let sc_w = if show_shortcut {
        ui.painter()
            .layout_no_wrap(shortcut.to_owned(), mono_font(9.0), TEXT_MUTED)
            .size()
            .x
            + 8.0
    } else {
        0.0
    };
    let w = (22.0 + label_w + sc_w + 8.0).ceil();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 26.0), Sense::click());
    let bg = if active {
        Color32::from_rgb(48, 58, 79)
    } else if resp.hovered() {
        Color32::from_rgb(40, 49, 66)
    } else {
        Color32::TRANSPARENT
    };
    if bg != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, cr(4.0), bg);
    }
    ui.painter().rect_stroke(
        rect,
        cr(4.0),
        if active {
            Stroke::new(1.0, HUMAN_GOLD_DIM)
        } else {
            Stroke::new(1.0, BORDER_SUBTLE)
        },
        StrokeKind::Inside,
    );
    icons::draw_icon(
        ui.painter(),
        Rect::from_center_size(
            Pos2::new(rect.left() + 12.0, rect.center().y),
            Vec2::splat(14.0),
        ),
        icon,
        if active { HUMAN_GOLD } else { TEXT_SECONDARY },
    );
    ui.painter().text(
        Pos2::new(rect.left() + 22.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        font_l,
        if active { TEXT_PRIMARY } else { TEXT_SECONDARY },
    );
    if show_shortcut {
        ui.painter().text(
            Pos2::new(rect.right() - 6.0, rect.center().y),
            Align2::RIGHT_CENTER,
            shortcut,
            mono_font(9.0),
            TEXT_MUTED.gamma_multiply(0.85),
        );
    }
    resp.on_hover_text(tip)
}

fn lane_tab(ui: &mut egui::Ui, label: &str, active: bool) -> egui::Response {
    let w = label.chars().count() as f32 * 12.0 + 22.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 26.0), Sense::click());
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        if active {
            semi_font(12.0)
        } else {
            sans_font(12.0)
        },
        if active { TEXT_PRIMARY } else { TEXT_SECONDARY },
    );
    if active {
        ui.painter().line_segment(
            [
                Pos2::new(rect.left() + 4.0, rect.bottom() - 1.0),
                Pos2::new(rect.right() - 4.0, rect.bottom() - 1.0),
            ],
            Stroke::new(2.0, HUMAN_GOLD),
        );
    } else if resp.hovered() {
        ui.painter().line_segment(
            [
                Pos2::new(rect.left() + 4.0, rect.bottom() - 1.0),
                Pos2::new(rect.right() - 4.0, rect.bottom() - 1.0),
            ],
            Stroke::new(1.0, BORDER_CONTROL),
        );
    }
    resp
}

fn wrap_caption_lines(text: &str, max_chars: usize) -> Vec<String> {
    let t = text.trim();
    let chars: Vec<char> = t.chars().collect();
    if chars.len() <= max_chars {
        return vec![t.to_owned()];
    }
    let half = chars.len().div_ceil(2);
    let mut best: Option<(usize, usize)> = None;
    for i in 1..chars.len() {
        let left_n = i;
        let right_n = chars.len() - i;
        if left_n > max_chars || right_n > max_chars {
            continue;
        }
        let is_punct = matches!(
            chars[i - 1],
            '，' | '。' | '；' | '、' | '：' | '！' | '？' | ' ' | '—'
        );
        let score = left_n.abs_diff(half) + if is_punct { 0 } else { 3 };
        if best.map(|(bs, _)| score < bs).unwrap_or(true) {
            best = Some((score, i));
        }
    }
    let cut = best.map(|(_, i)| i).unwrap_or_else(|| half.min(max_chars));
    let l1: String = chars[..cut].iter().collect();
    let l2: String = chars[cut..]
        .iter()
        .collect::<String>()
        .trim_start()
        .to_owned();
    if l2.is_empty() {
        vec![l1]
    } else {
        vec![l1, l2]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stroke_simplify_and_merge_keep_strict_offsets_and_endpoints() {
        let stroke = vec![
            LocalPoint {
                offset_tick: 0,
                value_milli: 0,
            },
            LocalPoint {
                offset_tick: 20,
                value_milli: 60,
            },
            LocalPoint {
                offset_tick: 40,
                value_milli: 100,
            },
            LocalPoint {
                offset_tick: 60,
                value_milli: 900,
            },
            LocalPoint {
                offset_tick: 120,
                value_milli: 1200,
            },
        ];
        let simplified = simplify_points(&stroke, 80.0, 8);
        assert_eq!(simplified.first().unwrap().offset_tick, 0);
        assert_eq!(simplified.last().unwrap().offset_tick, 120);
        assert!(
            simplified
                .windows(2)
                .all(|w| w[0].offset_tick < w[1].offset_tick)
        );

        let existing = vec![
            LocalPoint {
                offset_tick: 10,
                value_milli: -500,
            },
            LocalPoint {
                offset_tick: 60,
                value_milli: 100,
            },
            LocalPoint {
                offset_tick: 200,
                value_milli: 300,
            },
        ];
        let merged = merge_stroke_into_points(&existing, &stroke, 240);
        assert!(
            merged
                .windows(2)
                .all(|w| w[0].offset_tick < w[1].offset_tick)
        );
        assert!(
            merged
                .iter()
                .all(|p| p.offset_tick >= 0 && p.offset_tick < 240)
        );
        assert!(
            merged
                .iter()
                .any(|p| p.offset_tick == 200 && p.value_milli == 300)
        );
    }
}
