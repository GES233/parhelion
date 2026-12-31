//! 钢琴卷帘、共享时间轴泳道（标尺 / 音高偏移 / 发音音素）与历史分支抽屉。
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
    BottomLane, BoundaryHit, CurveStroke, DragNoteOrigin, DurationBoundaryDrag, Editor, HIGH_PITCH,
    InlineLyric, InspectorTab, KEY_GUTTER, LOW_PITCH, MAX_EDIT_PITCH, MIN_EDIT_PITCH, NoteDragKind,
    NoteDragState, PX_PER_BEAT_DEFAULT, PX_PER_BEAT_MAX, PX_PER_BEAT_MIN, ParamPointDrag, RULER_H,
    StatusKind, TimelineGeom, ToolMode, app_error_zh, curve, history_label_zh,
    icons::{self, Icon},
    phonetics::{self, SegmentRole},
    pipeline::LEAD_IN_SEC,
    synth::PlaybackState,
    theme::*,
    track_accent_for, track_display_name,
};

const TPQN_F: f64 = 480.0;

fn cr(r: f32) -> CornerRadius {
    CornerRadius::same(r.clamp(0.0, 255.0) as u8)
}

/// 钢琴卷帘只叠加内置 `pitch_offset` 通道的未生效手调幽灵线；自定义曲线即使在
/// 音符内有点也绝不按 MIDI 半高画进卷帘。
pub(crate) fn is_roll_overlay_ghost_pin(pin: &parhelion_app::PinView) -> bool {
    pin.channel == parhelion::pin_lifecycle::pin_channel::PITCH_OFFSET
        && pin.status != PinStatus::Effective
        && !pin.points.is_empty()
}

fn is_black_key(pitch: i64) -> bool {
    matches!(pitch.rem_euclid(12), 1 | 3 | 6 | 8 | 10)
}

/// 卷帘内唯一的歌词文本规则：连音延续画短横，缺词画占位横线，绝不为参考音符加前缀符号。
pub(crate) fn note_lyric_text(note: &NoteView) -> String {
    if note.content.melisma_flag {
        "–".to_owned()
    } else {
        note.content
            .lyric
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("—")
            .to_owned()
    }
}

pub(crate) fn roll_row_height(roll_height: f32) -> f32 {
    (roll_height / 18.0).clamp(15.0, 32.0)
}

pub(crate) fn clamp_view_top_pitch(top: i64) -> i64 {
    top.clamp(LOW_PITCH + 8, HIGH_PITCH + 6)
}

pub(crate) fn draw_beat_grid_lines(painter: &egui::Painter, body: Rect, geom: &TimelineGeom) {
    let tick_start = geom.x_to_tick(geom.left).floor() as i64;
    let tick_end = geom.x_to_tick(geom.right).ceil() as i64;
    let b0 = (tick_start.max(0) / 480) * 480;
    for t in (b0..=tick_end.max(0)).step_by(480usize) {
        let x = geom.tick_to_x(t as f64).round();
        painter.line_segment(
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
}

pub(crate) fn local_note_offset(tick: f64, note: &NoteView) -> i64 {
    (tick as i64 - note.start_tick as i64).clamp(0, (note.end_tick - note.start_tick) as i64 - 1)
}

pub(crate) fn push_stroke_sample(points: &mut Vec<LocalPoint>, off: i64, val_milli: i64) {
    if points
        .last()
        .is_none_or(|last| (last.offset_tick - off).abs() >= 6)
    {
        points.push(LocalPoint::from_offset_milli(off, val_milli));
    } else if let Some(last) = points.last_mut() {
        *last = LocalPoint::from_offset_milli(last.offset_tick, val_milli);
    }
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
    let row_top = pitch_to_y_f(
        crate::pitch_support::semitone_f32(&note.content.pitch),
        roll_top,
        top_pitch,
        row_h,
    ) - row_h * 0.5;
    let y0 = row_top.round() + 2.0;
    Rect::from_min_max(
        Pos2::new(x0, y0),
        Pos2::new(x1, y0 + (row_h - 4.0).max(10.0)),
    )
}

fn note_span_overlap(a_s: u64, a_e: u64, b_s: u64, b_e: u64) -> bool {
    a_s < b_e && b_s < a_e
}

pub(crate) const MIN_NOTE_DRAG_SPAN: u64 = 24;

/// 纯函数：由鼠标位移计算音符移动/拉伸预览。拖动与拉伸都把结果钳制在相邻未拖动音符之间，
/// 因此松手提交的就是画面上看到的合法位置，不再拖到重叠后松手报错。
#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_note_drag_preview(
    kind: NoteDragKind,
    origins: &[DragNoteOrigin],
    track_notes: &[NoteView],
    dx_px: f32,
    dy_up_px: f32,
    px_per_tick: f32,
    row_h: f32,
    snap: u64,
) -> Vec<DragNoteOrigin> {
    let snap_f = snap.max(1) as f64;
    let dt = ((dx_px as f64 / px_per_tick.max(0.01) as f64) / snap_f).round() as i64
        * snap.max(1) as i64;
    match kind {
        NoteDragKind::Move => {
            if origins.is_empty() {
                return Vec::new();
            }
            let moving: std::collections::BTreeSet<&str> =
                origins.iter().map(|o| o.id.as_str()).collect();
            let min_start = origins.iter().map(|o| o.start).min().unwrap_or(0);
            let mut lo = -(min_start as i64);
            let mut hi: i64 = 10_000_000;
            for o in origins {
                for other in track_notes {
                    if moving.contains(other.id.as_str()) {
                        continue;
                    }
                    if other.end_tick <= o.start {
                        lo = lo.max(other.end_tick as i64 - o.start as i64);
                    } else if other.start_tick >= o.end {
                        hi = hi.min(other.start_tick as i64 - o.end as i64);
                    }
                }
            }
            let dt = dt.clamp(lo, hi.max(lo));
            let dpitch = if row_h > 0.0 {
                (dy_up_px / row_h).round() as i64
            } else {
                0
            };
            origins
                .iter()
                .map(|o| {
                    let s = (o.start as i64 + dt).max(0) as u64;
                    let e = s + (o.end - o.start);
                    DragNoteOrigin {
                        id: o.id.clone(),
                        start: s,
                        end: e,
                        pitch: crate::pitch_support::clamp_semitones(
                            &crate::pitch_support::transpose_semitones(&o.pitch, dpitch),
                            MIN_EDIT_PITCH,
                            MAX_EDIT_PITCH,
                        ),
                    }
                })
                .collect()
        }
        NoteDragKind::ResizeLeft => {
            let Some(a) = origins.first() else {
                return Vec::new();
            };
            let max_s = a.end.saturating_sub(MIN_NOTE_DRAG_SPAN);
            let min_s = track_notes
                .iter()
                .filter(|o| o.id != a.id && o.end_tick <= a.start)
                .map(|o| o.end_tick)
                .max()
                .unwrap_or(0)
                .min(max_s);
            let s = (a.start as i64 + dt)
                .clamp(min_s as i64, max_s as i64)
                .max(0) as u64;
            vec![DragNoteOrigin {
                id: a.id.clone(),
                start: s,
                end: a.end,
                pitch: a.pitch.clone(),
            }]
        }
        NoteDragKind::ResizeRight => {
            let Some(a) = origins.first() else {
                return Vec::new();
            };
            let min_e = a.start + MIN_NOTE_DRAG_SPAN;
            let max_e = track_notes
                .iter()
                .filter(|o| o.id != a.id && o.start_tick >= a.end)
                .map(|o| o.start_tick)
                .min()
                .unwrap_or(10_000_000)
                .max(min_e);
            let e = (a.end as i64 + dt).clamp(min_e as i64, max_e as i64).max(0) as u64;
            vec![DragNoteOrigin {
                id: a.id.clone(),
                start: a.start,
                end: e,
                pitch: a.pitch.clone(),
            }]
        }
    }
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

pub(crate) fn draw_poly_or_dashed(
    painter: &egui::Painter,
    pts: &[Pos2],
    stroke: Stroke,
    dashed: bool,
) {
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
        let first = pts[0].clone();
        let last = pts[pts.len() - 1].clone();
        let dx = (last.offset_tick - first.offset_tick) as f32;
        let dy = (crate::pitch_support::local_milli(&last)
            - crate::pitch_support::local_milli(&first)) as f32;
        let denom = (dx * dx + dy * dy).sqrt().max(1e-4);
        let mut best_d = -1.0f32;
        let mut best_idx = 0usize;
        for (i, p) in pts.iter().enumerate().take(pts.len() - 1).skip(1) {
            let d = ((p.offset_tick - first.offset_tick) as f32 * dy
                - (crate::pitch_support::local_milli(p) - crate::pitch_support::local_milli(&first))
                    as f32
                    * dx)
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
            sampled.push(simplified[idx].clone());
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
        .filter(|p| p.offset_tick < min_o || p.offset_tick > max_o)
        .cloned()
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
    show_bottom: bool,
    lane_height: f32,
) -> WorkspaceLayout {
    let toolbar = Rect::from_min_max(
        Pos2::new(area.left(), area.top()),
        Pos2::new(area.right(), area.top() + 34.0),
    );
    let top = toolbar.bottom();
    let bottom_h = 30.0 + if show_bottom { lane_height } else { 0.0 };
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
    let row_h = roll_row_height(roll_rect.height());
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

        let layout =
            compute_workspace_layout(area, self.panels.show_bottom(), self.view.lane_height);
        let toolbar = layout.toolbar;
        self.draw_roll_toolbar(ui, toolbar, ctx);
        let ruler_rect = layout.ruler_rect;
        let roll_rect = layout.roll_rect;
        let lane_header = layout.lane_header;
        let lane_body = layout.lane_body;

        let display_snap = self.display_snapshot();
        let track_id = self.editing.track.clone();
        if self.view.auto_fit_view {
            self.view.auto_fit_view = false;
            let notes = display_snap
                .track(&track_id)
                .map(|t| t.notes.as_slice())
                .unwrap_or(&[]);
            if !notes.is_empty() {
                let min_tick = notes.iter().map(|n| n.start_tick).min().unwrap_or(0);
                let max_tick = notes.iter().map(|n| n.end_tick).max().unwrap_or(1920);
                let min_p = notes
                    .iter()
                    .map(|n| crate::pitch_support::midi_key(&n.content.pitch))
                    .min()
                    .unwrap_or(60);
                let max_p = notes
                    .iter()
                    .map(|n| crate::pitch_support::midi_key(&n.content.pitch))
                    .max()
                    .unwrap_or(67);
                self.view.view_start_tick = (min_tick as f64 - 96.0).max(0.0);
                let span_ticks =
                    ((max_tick as f64 + 720.0) - self.view.view_start_tick).max(1920.0);
                let usable_w = (area.width() - KEY_GUTTER - 16.0).max(240.0);
                let raw_ppb = (usable_w * 480.0 / span_ticks as f32 * 2.0).round() / 2.0;
                self.view.px_per_beat = raw_ppb.clamp(PX_PER_BEAT_MIN, PX_PER_BEAT_MAX);
                self.view.top_pitch = (max_p + 5)
                    .max(min_p + 12)
                    .clamp(LOW_PITCH + 12, HIGH_PITCH + 2);
                self.view.top_pitch_frac = 0.0;
            }
        }

        let geom = TimelineGeom::new(
            area.left() + KEY_GUTTER,
            area.right(),
            self.view.view_start_tick,
            self.view.px_per_beat,
        );
        let view_check = self.view_check_report();
        let check_ref = &view_check;
        let display_curves = if let Some((_, snap)) = &self.preview_node {
            let notes = snap
                .track(&track_id)
                .map(|t| t.notes.as_slice())
                .unwrap_or(&[]);
            curve::sample_display_curves(
                notes,
                snap.timeline.tpqn,
                self.bpm_for_snapshot(snap),
                self.playback.pitch_engine,
                check_ref,
            )
        } else {
            self.cache.curves.clone()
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
        if self.panels.history_open {
            self.draw_history_tree(ui, lane_header.union(lane_body), ctx);
        } else {
            self.draw_bottom_lane(
                ui,
                lane_header,
                lane_body,
                &geom,
                ctx,
                track_notes_slice,
                check_ref,
            );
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
        if self.editing.pending_gesture.is_some() {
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
}

mod canvas;
mod duration;
mod history;
pub(crate) use history::HistoryTree;
mod interaction;
mod overlays;
mod parameters;
mod toolbar;

fn hit_note_at(hit_list: &[(Rect, String)], notes: &[NoteView], pos: Pos2) -> Option<NoteView> {
    for (r, id) in hit_list.iter().rev() {
        if r.contains(pos) {
            return notes.iter().find(|n| &n.id == id).cloned();
        }
    }
    None
}

pub(crate) fn local_lane_double(slot: &mut Option<(Pos2, f64)>, pos: Pos2, now: f64) -> bool {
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
            LocalPoint::from_offset_milli(0, 0),
            LocalPoint::from_offset_milli(20, 60),
            LocalPoint::from_offset_milli(40, 100),
            LocalPoint::from_offset_milli(60, 900),
            LocalPoint::from_offset_milli(120, 1200),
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
            LocalPoint::from_offset_milli(10, -500),
            LocalPoint::from_offset_milli(60, 100),
            LocalPoint::from_offset_milli(200, 300),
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
                .any(|p| p.offset_tick == 200 && p.value_milli() == Some(300))
        );
    }

    fn test_note(id: &str, s: u64, e: u64, pitch: i64) -> NoteView {
        NoteView {
            id: id.to_owned(),
            start_tick: s,
            end_tick: e,
            content: NoteContent {
                pitch: pitch.into(),
                lyric: None,
                explicit_phonemes: None,
                melisma_flag: false,
            },
        }
    }

    fn origin_of(n: &NoteView) -> DragNoteOrigin {
        DragNoteOrigin {
            id: n.id.clone(),
            start: n.start_tick,
            end: n.end_tick,
            pitch: n.content.pitch.clone(),
        }
    }

    #[test]
    fn group_move_clamps_whole_group_without_internal_drift_or_neighbor_overlap() {
        let notes = vec![
            test_note("n0", 0, 240, 60),
            test_note("n1", 480, 720, 62),
            test_note("n2", 960, 1200, 64),
            test_note("n3", 1440, 1680, 67),
        ];
        let origins = vec![origin_of(&notes[1]), origin_of(&notes[2])];
        // 试图向右推 960 tick：组内右缘受 n3.start=1440 限制，最大 dt = 1440-1200 = 240。
        let preview = compute_note_drag_preview(
            NoteDragKind::Move,
            &origins,
            &notes,
            960.0,
            0.0,
            1.0,
            20.0,
            120,
        );
        assert_eq!(preview[0].start, 720);
        assert_eq!(preview[0].end, 960);
        assert_eq!(preview[1].start, 1200);
        assert_eq!(preview[1].end, 1440);
        for p in &preview {
            assert!(
                notes
                    .iter()
                    .filter(|n| n.id == "n0" || n.id == "n3")
                    .all(|other| {
                        !note_span_overlap(other.start_tick, other.end_tick, p.start, p.end)
                    })
            );
        }
        // 向左猛拉也不能越过 0 与左侧非选中音符尾。
        let left = compute_note_drag_preview(
            NoteDragKind::Move,
            &origins,
            &notes,
            -2000.0,
            40.0,
            1.0,
            20.0,
            120,
        );
        assert_eq!(left[0].start, 240);
        assert_eq!(left[1].start, 720);
        assert_eq!(
            crate::pitch_support::midi_key(&left[0].pitch),
            crate::pitch_support::midi_key(&notes[1].content.pitch) + 2
        );
    }

    #[test]
    fn resize_drag_clamps_to_neighbor_edges_and_minimum_span() {
        let notes = vec![
            test_note("n0", 0, 240, 60),
            test_note("n1", 480, 720, 62),
            test_note("n2", 960, 1200, 67),
        ];
        let origins = vec![origin_of(&notes[1])];
        let right = compute_note_drag_preview(
            NoteDragKind::ResizeRight,
            &origins,
            &notes,
            5000.0,
            0.0,
            1.0,
            20.0,
            120,
        );
        assert_eq!((right[0].start, right[0].end), (480, 960));
        let left = compute_note_drag_preview(
            NoteDragKind::ResizeLeft,
            &origins,
            &notes,
            -5000.0,
            0.0,
            1.0,
            20.0,
            120,
        );
        assert_eq!((left[0].start, left[0].end), (240, 720));
    }

    #[test]
    fn non_risky_gesture_executes_immediately_and_conflict_never_steals_props_tab() {
        let ctx = egui::Context::default();
        crate::theme::configure(&ctx);
        let mut editor = Editor::with_audio_mode(true);
        // Studio 场景本身有两笔手调，但拆没有手调的「边」不影响任何手调 -> 直接执行。
        editor.load_scene(crate::DemoScene::Studio, &ctx);
        editor.panels.inspector_tab = InspectorTab::Props;
        editor.select_single("n_bian");
        editor.split_selected_midpoint(&ctx);
        assert!(editor.editing.pending_gesture.is_none());
        assert_eq!(
            editor.display_snapshot().track("lead").unwrap().notes.len(),
            8
        );
        assert_eq!(editor.panels.inspector_tab, InspectorTab::Props);

        // OutOfRange 中点拆分超出手调绑定范围 -> 仍需预检；确认后不抢右栏 Tab。
        editor.load_scene(crate::DemoScene::OutOfRange, &ctx);
        editor.panels.inspector_tab = InspectorTab::Props;
        editor.out_of_range_split(&ctx);
        assert!(editor.editing.pending_gesture.is_some());
        editor.confirm_pending_gesture(&ctx);
        editor.refresh_caches();
        assert!(editor.editing.pending_gesture.is_none());
        assert_eq!(editor.panels.inspector_tab, InspectorTab::Props);
        assert!(
            editor
                .cache
                .check_cache
                .as_ref()
                .is_some_and(|c| !c.track_passed)
        );
    }

    #[test]
    fn multi_note_retime_writes_single_history_edge_and_one_undo_restores_group() {
        let mut editor = Editor::with_audio_mode(true);
        editor.load_scene(crate::DemoScene::Studio, &egui::Context::default());
        let notes = editor
            .controller
            .session
            .snapshot()
            .track("lead")
            .unwrap()
            .notes
            .clone();
        let a = notes.iter().find(|n| n.id == "n_bian").unwrap().clone();
        let b = notes.iter().find(|n| n.id == "n_de").unwrap().clone();
        let pin0 = editor.controller.session.history_pin();
        let nodes0 = editor.controller.session.history_nodes().len();
        let edits = vec![
            NoteRetime::new(
                "lead",
                &a.id,
                a.start_tick - 240,
                a.end_tick - 240,
                a.content.pitch.clone(),
            ),
            NoteRetime::new(
                "lead",
                &b.id,
                b.start_tick - 240,
                b.end_tick - 240,
                b.content.pitch.clone(),
            ),
        ];
        editor
            .controller
            .session
            .retime_notes(pin0, edits)
            .expect("non-overlapping group retime");
        assert_eq!(editor.controller.session.history_nodes().len(), nodes0 + 1);
        let tip = editor.controller.session.history_pin();
        editor
            .controller
            .session
            .undo(tip)
            .expect("one undo on linear chain");
        let after = editor.controller.session.snapshot();
        assert_eq!(editor.controller.session.history_pin(), pin0);
        let tr = after.track("lead").unwrap();
        assert_eq!(tr.note("n_bian").unwrap().start_tick, a.start_tick);
        assert_eq!(tr.note("n_de").unwrap().start_tick, b.start_tick);
    }

    #[test]
    fn solo_tracks_filter_audition_jobs_only_when_non_empty() {
        let mut editor = Editor::with_audio_mode(true);
        editor.load_scene(crate::DemoScene::Studio, &egui::Context::default());
        let snap = editor.controller.session.snapshot();
        editor.playback.solo_tracks.insert("harmony".to_owned());
        let jobs = editor
            .build_track_jobs(&snap, None, false, 0)
            .expect("jobs build");
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].0, "harmony");
        editor.playback.solo_tracks.clear();
        let all_jobs = editor
            .build_track_jobs(&snap, None, false, 0)
            .expect("jobs build");
        assert_eq!(all_jobs.len(), 2);
    }

    #[test]
    fn lyric_label_never_invents_prefix_and_keeps_melisma_and_empty_fallback() {
        let note = |lyric: Option<&str>, melisma_flag: bool| NoteView {
            id: "n".to_owned(),
            start_tick: 0,
            end_tick: 480,
            content: NoteContent {
                pitch: 60.into(),
                lyric: lyric.map(str::to_owned),
                explicit_phonemes: None,
                melisma_flag,
            },
        };
        assert_eq!(note_lyric_text(&note(Some("啊"), false)), "啊");
        // 其他轨参考音符使用同一规则：不得为歌词添加前缀符号冒充文字内容。
        assert_eq!(note_lyric_text(&note(Some("窗"), false)), "窗");
        assert_eq!(note_lyric_text(&note(None, false)), "—");
        assert_eq!(note_lyric_text(&note(Some(""), false)), "—");
        assert_eq!(note_lyric_text(&note(Some("云"), true)), "–");
    }

    #[test]
    fn view_and_stroke_helpers_are_single_source() {
        assert_eq!(super::clamp_view_top_pitch(10), LOW_PITCH + 8);
        assert_eq!(super::clamp_view_top_pitch(200), HIGH_PITCH + 6);
        assert_eq!(super::clamp_view_top_pitch(60), 60);
        let mut pts = Vec::new();
        super::push_stroke_sample(&mut pts, 0, 100);
        super::push_stroke_sample(&mut pts, 2, 200);
        assert_eq!(pts.len(), 1);
        assert_eq!(crate::pitch_support::local_milli(&pts[0]), 200);
        super::push_stroke_sample(&mut pts, 20, 300);
        assert_eq!(pts.len(), 2);
    }
}
