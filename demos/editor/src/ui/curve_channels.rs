//! 宿主自定义标量曲线通道：UI 元数据注册表、通用泳道绘制/交互与 spec 工厂。
//!
//! 坐标约定：
//! - `PinDraft::Curve` / `PinView::scalar_points` / `ScalarCurveDrag::points` 的 tick 均为
//!   **字内偏移**（相对 `note.start_tick`）；
//! - `PinCheckReport::lowered_curve` 与 `SvsCurveSpec::lower` 输出的 `ValuePoints` tick 均为
//!   **乐谱绝对 tick**（内核 lowering 已加 `note.start_tick`，绘制时不得重复相加）。

use std::sync::Arc;

use eframe::egui::{self, Align2, Color32, CornerRadius, Pos2, Rect, Sense, Stroke};
use num_bigint::BigInt;
use parhelion::pin::{Descriptor, base_schema, carrier};
use parhelion::pin_lifecycle::{
    LifecycleError, LoweredPayload, PinPayload, ProjectionFailure, SCORE_REGION_ANCHOR_KEY,
    SvsCurveSpec, assoc_put, check_pitch_offsets, default_base_providers, derive_base_with,
    find_note, pin_channel,
};
use parhelion::temporal::coord::Coord;
use parhelion_app::{
    AppError, EditOutcome, HistoryPin, NoteView, PinDraft, PinKind, PinStatus, PinView, SvsSession,
};

use crate::ui::roll::{
    draw_beat_grid_lines, draw_poly_or_dashed, local_lane_double, local_note_offset,
};
use crate::{
    Editor, ScalarCurveDrag, StatusKind, TimelineGeom, app_error_zh,
    theme::{
        BORDER_SUBTLE, CORAL, CORAL_BG, ELEVATED_BG, GRID_SUB, HUMAN_GOLD, PLAYHEAD, SAND,
        TEXT_MUTED, WELL_BG, dashed_line, draw_glow_polyline, mono_font, sans_font,
    },
};

const COORD_DENOMINATOR: i64 = 1000;

#[derive(Clone, Debug, PartialEq)]
pub struct ScalarCurveMeta {
    pub channel: String,
    pub label: String,
    pub unit_label: String,
    pub min_value: f64,
    pub max_value: f64,
    pub zero_value: f64,
    pub value_step: f64,
}

pub fn is_builtin_curve_channel(channel: &str) -> bool {
    [
        pin_channel::PITCH,
        pin_channel::PITCH_OFFSET,
        pin_channel::DURATION,
    ]
    .contains(&channel)
}

/// 中性提示：通道已进入内核 lowering 生效投影，但当前声学引擎未声明消费它。
pub const CURVE_NOT_CONSUMED_HINT: &str = "当前引擎不消费 · 手调保留";

/// 纯判断：当前引擎的 `supported_curve_channels` 是否包含指定通道（精确字符串匹配）。
pub fn curve_channel_consumed(channel: &str, supported: &[String]) -> bool {
    supported.iter().any(|c| c == channel)
}

/// 判断是否为自定义标量曲线 pin（复用 `PitchOffsetV2` 载体但 `channel` 非内置三通道），
/// 不能凭 `kind == PinKind::PitchOffset` 判定它是音高偏移手调。
pub fn is_custom_scalar_pin(pin: &PinView) -> bool {
    !is_builtin_curve_channel(&pin.channel) && pin.kind == PinKind::PitchOffset
}

/// 线性映射：`max_value` 对应 `body_top`（上方），`min_value` 对应 `body_bottom`（下方）。
/// 范围外的 value 被夹在泳道上下边界内。
pub fn value_to_lane_y(value: f64, body_top: f32, body_bottom: f32, meta: &ScalarCurveMeta) -> f32 {
    let span = meta.max_value - meta.min_value;
    if !span.is_finite() || span <= 0.0 || body_bottom <= body_top {
        return (body_top + body_bottom) * 0.5;
    }
    let ratio = ((value - meta.min_value) / span).clamp(0.0, 1.0);
    body_bottom - (body_bottom - body_top) * ratio as f32
}

/// [`value_to_lane_y`] 的线性逆映射（y 夹在 `body_top..=body_bottom` 内），不做步长量化。
pub fn lane_y_to_value(y: f32, body_top: f32, body_bottom: f32, meta: &ScalarCurveMeta) -> f64 {
    let h = body_bottom - body_top;
    if h <= 0.0 {
        return meta.min_value;
    }
    let ratio = f64::from(((body_bottom - y) / h).clamp(0.0, 1.0));
    meta.min_value + (meta.max_value - meta.min_value) * ratio
}

/// 鼠标输入边界使用的步长量化：以 `zero_value` 为锚点按 `value_step` 取整并夹在量程内。
pub fn quantize_lane_value(value: f64, meta: &ScalarCurveMeta) -> f64 {
    let mut v = value.clamp(meta.min_value, meta.max_value);
    if meta.value_step.is_finite() && meta.value_step > 0.0 {
        v = meta.zero_value + ((v - meta.zero_value) / meta.value_step).round() * meta.value_step;
    }
    v.clamp(meta.min_value, meta.max_value)
}

/// 浮点 UI 值转精确 `Coord`：固定分母 1000，写入 pin 的精确值不携带浮点误差。
pub fn value_to_coord(value: f64) -> Coord {
    let milli = if value.is_finite() {
        (value * COORD_DENOMINATOR as f64).round()
    } else {
        0.0
    };
    Coord::new(BigInt::from(milli as i64), BigInt::from(COORD_DENOMINATOR))
}

/// 精确 `Coord` 转 `f64`：只在 UI 绘制边界调用。
pub fn coord_to_f64(value: &Coord) -> f64 {
    let numerator = value.numer().to_string().parse::<f64>().unwrap_or(f64::NAN);
    let denominator = value.denom().to_string().parse::<f64>().unwrap_or(f64::NAN);
    numerator / denominator
}

/// 按字内偏移排序并对相同偏移去重（`PinDraft::Curve` 要求严格递增的非负偏移）。
pub fn normalize_scalar_points(points: &[(i64, Coord)]) -> Vec<(i64, Coord)> {
    let mut out = points.to_vec();
    out.sort_by_key(|(off, _)| *off);
    out.dedup_by_key(|(off, _)| *off);
    out
}

/// 构造自定义标量曲线 `SvsCurveSpec`（`PitchOffsetV2` 载荷载体 + `SCORE_REGION_V1` 底料）。
/// 调用方保证 `channel` 是带作用域的非内置 id（如 `"demo/detune"`），并避免使用
/// `find_for_payload` 路径（应用层按 channel 解析，安全）。供宿主/测试显式构造 spec。
#[allow(dead_code)]
pub fn scalar_curve_spec(channel: &str) -> SvsCurveSpec {
    let id = channel.to_owned();
    let describe_id = id.clone();
    let expressible_id = id.clone();
    let lower_id = id.clone();
    SvsCurveSpec {
        id: id.clone(),
        matches: Arc::new(|p| matches!(p, PinPayload::PitchOffsetV2(_))),
        describe: Arc::new(move |p| match p {
            PinPayload::PitchOffsetV2(_) => Ok(Descriptor {
                payload_schema: p.schema(),
                base_schema: base_schema::SCORE_REGION_V1.to_owned(),
                carrier: carrier::SCORE.to_owned(),
            }),
            _ => Err(LifecycleError::ChannelPayloadMismatch(
                describe_id.clone(),
                p.schema(),
            )),
        }),
        derive_base: Arc::new(|ctx, note_id, desc| {
            derive_base_with(&default_base_providers(), ctx, note_id, desc)
        }),
        support_anchor_key: SCORE_REGION_ANCHOR_KEY.to_owned(),
        expressible: Arc::new(move |ctx, note_id, payload| match payload {
            PinPayload::PitchOffsetV2(values) => {
                let note = find_note(&ctx.notes, note_id)
                    .ok_or_else(|| LifecycleError::UnknownNote(note_id.to_owned()))?;
                let span = BigInt::from(note.end_tick) - BigInt::from(note.start_tick);
                check_pitch_offsets(note_id, &span, values.iter().map(|(o, _)| o.clone()))
            }
            _ => Err(LifecycleError::ChannelPayloadMismatch(
                expressible_id.clone(),
                payload.schema(),
            )),
        }),
        redirect: Arc::new(|_, _, _| None),
        lower: Arc::new(
            move |ctx: &parhelion::pin_lifecycle::CurveChannelContext<'_>, note_id, payload| {
                match payload {
                    PinPayload::PitchOffsetV2(values) => {
                        let note = find_note(&ctx.notes, note_id)
                            .ok_or_else(|| LifecycleError::UnknownNote(note_id.to_owned()))?;
                        Ok(LoweredPayload::ValuePoints(
                            lower_id.clone(),
                            parhelion::pin::lower_pitch_v2(note.start_tick, values),
                        ))
                    }
                    _ => Err(LifecycleError::ChannelPayloadMismatch(
                        lower_id.clone(),
                        payload.schema(),
                    )),
                }
            },
        ),
        merge_bucket: Arc::new(|bucket, target, value| {
            Ok(assoc_put(bucket, target.to_owned(), value.clone()))
        }),
        project_frames: Arc::new(|_, _, p| Err(ProjectionFailure::Unsupported(p.schema()))),
        requires_probe: false,
        is_model_output: Arc::new(PinPayload::is_model_output),
    }
}

struct ScalarDotHit {
    pos: Pos2,
    note_id: String,
    index: usize,
    points: Vec<(i64, Coord)>,
}

fn format_grid_value(value: f64) -> String {
    let mut s = format!("{value:.2}");
    while s.contains('.') && s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    if s == "-0" {
        s = "0".to_owned();
    }
    s
}

impl Editor {
    /// 注册宿主自定义标量曲线通道及泳道元数据。重复 `channel`、内置三通道名、
    /// `meta.channel != spec.id` 或非法量程均返回 `Err` 且不修改会话与注册表。
    pub fn register_custom_curve_channel(
        &mut self,
        spec: SvsCurveSpec,
        meta: ScalarCurveMeta,
    ) -> Result<(), String> {
        if spec.id.trim().is_empty() || meta.channel.trim().is_empty() {
            return Err("自定义曲线通道 id 不能为空".to_owned());
        }
        if meta.channel != spec.id {
            return Err(format!(
                "元数据 channel（{}）与 spec.id（{}）不一致",
                meta.channel, spec.id
            ));
        }
        if is_builtin_curve_channel(&spec.id) {
            return Err(format!("自定义曲线通道不能占用内置通道名: {}", spec.id));
        }
        if !meta.min_value.is_finite()
            || !meta.max_value.is_finite()
            || meta.min_value >= meta.max_value
        {
            return Err(format!(
                "自定义曲线量程非法: {}..{}",
                meta.min_value, meta.max_value
            ));
        }
        if self.custom_curve_specs.iter().any(|s| s.id == spec.id)
            || self
                .panels
                .scalar_curve_metas
                .iter()
                .any(|m| m.channel == meta.channel)
        {
            return Err(format!("自定义曲线通道重复注册: {}", spec.id));
        }

        let mut next_specs = self.custom_curve_specs.clone();
        next_specs.push(spec);
        let channels = SvsSession::with_custom_curve_channels(next_specs.clone());
        self.controller
            .session
            .set_curve_channels(channels)
            .map_err(|error| format!("注册自定义曲线通道失败：{}", app_error_zh(&error)))?;

        self.custom_curve_specs = next_specs;
        self.panels.scalar_curve_metas.push(meta.clone());
        self.invalidate_curve_check_cache();
        self.refresh_caches();
        self.set_status(
            format!("已注册自定义曲线通道「{}」（{}）", meta.label, meta.channel),
            StatusKind::Good,
        );
        Ok(())
    }

    fn invalidate_curve_check_cache(&mut self) {
        self.cache.score_cache_key = None;
        self.cache.check_cache = None;
    }

    /// 手调卡片/状态胶囊标题：优先用自定义通道注册的 `meta.label`，查不到回退 `PinKind` 原标签。
    pub(crate) fn pin_display_label(&self, channel: &str, kind: PinKind) -> String {
        self.panels
            .scalar_curve_metas
            .iter()
            .find(|m| m.channel == channel)
            .map(|m| m.label.clone())
            .unwrap_or_else(|| kind.label().to_owned())
    }

    /// 当前激活声学引擎（桌面端固定 Chimera）声明消费的自定义曲线通道列表。
    pub(crate) fn current_engine_supported_curve_channels(&self) -> Vec<String> {
        use crate::adapter::AcousticAdapter;
        crate::adapter::chimera::ChimeraAdapter::new().supported_curve_channels()
    }

    /// 在替换 `session`（`install_project` / `load_scene`）后把宿主自定义 specs 装回会话。
    pub(crate) fn restore_custom_curve_channels(&mut self) -> Result<(), String> {
        let channels = SvsSession::with_custom_curve_channels(self.custom_curve_specs.clone());
        self.controller
            .session
            .set_curve_channels(channels)
            .map_err(|error| format!("恢复自定义曲线通道注册失败：{}", app_error_zh(&error)))?;
        self.invalidate_curve_check_cache();
        Ok(())
    }

    /// 排序去重后一次性提交自定义曲线点列；`preview_node` 预览态拒绝编辑。
    /// 一次调用至多产生一条 History 边（无变化不落边）。
    pub fn commit_scalar_curve_points(
        &mut self,
        expected: HistoryPin,
        track_id: &str,
        note_id: &str,
        channel: &str,
        points: Vec<(i64, Coord)>,
    ) -> Result<EditOutcome, AppError> {
        if self.preview_node.is_some() {
            return Err(AppError::Rejected(
                "历史只读预览态下不能编辑自定义曲线".to_owned(),
            ));
        }
        let points = normalize_scalar_points(&points);
        let draft = PinDraft::Curve {
            channel: channel.to_owned(),
            points,
        };
        let result = self.controller.session.upsert_pin(
            expected,
            track_id,
            note_id,
            draft,
            &self.pin_host(),
        );
        if let Ok(outcome) = &result
            && outcome.changed
        {
            self.sync_after_history_change();
            self.invalidate_curve_check_cache();
        }
        result
    }

    /// 删除指定索引的控制点。与内置音高泳道一致：删掉最后 1 个点时删除整笔 pin
    /// （`PinDraft::Curve` 不接受空点列）；`discard_pins` 严格按 `channel` 过滤，不误删内置 pin。
    pub fn remove_scalar_curve_point(
        &mut self,
        expected: HistoryPin,
        track_id: &str,
        note_id: &str,
        channel: &str,
        index: usize,
        check: &parhelion_app::PinCheckReport,
    ) -> Result<EditOutcome, AppError> {
        if self.preview_node.is_some() {
            return Err(AppError::Rejected(
                "历史只读预览态下不能编辑自定义曲线".to_owned(),
            ));
        }
        let mut rest = check
            .pins
            .iter()
            .find(|p| p.note_id == note_id && p.channel == channel)
            .map(|p| p.scalar_points.clone())
            .unwrap_or_default();
        if index >= rest.len() {
            return Ok(EditOutcome {
                history_pin: expected,
                changed: false,
            });
        }
        rest.remove(index);
        let result = if rest.is_empty() {
            let pin_ids: Vec<String> = check
                .pins_for_note(note_id)
                .iter()
                .filter(|p| p.channel == channel)
                .map(|p| p.id.clone())
                .collect();
            self.controller
                .session
                .discard_pins(expected, track_id, &pin_ids, "discard_pin")
        } else {
            self.controller.session.upsert_pin(
                expected,
                track_id,
                note_id,
                PinDraft::Curve {
                    channel: channel.to_owned(),
                    points: normalize_scalar_points(&rest),
                },
                &self.pin_host(),
            )
        };
        if let Ok(outcome) = &result
            && outcome.changed
        {
            self.sync_after_history_change();
            self.invalidate_curve_check_cache();
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_scalar_curve_lane(
        &mut self,
        ui: &mut egui::Ui,
        body: Rect,
        geom: &TimelineGeom,
        ctx: &egui::Context,
        notes: &[NoteView],
        check: &parhelion_app::PinCheckReport,
        meta: &ScalarCurveMeta,
    ) {
        let body_top = body.top();
        let body_bottom = body.bottom();
        let val_to_y = |v: f64| value_to_lane_y(v, body_top, body_bottom, meta);
        let y_to_val = |y: f32| lane_y_to_value(y, body_top, body_bottom, meta);

        let painter = ui.painter().clone();
        let bp = painter.with_clip_rect(Rect::from_min_max(
            Pos2::new(geom.left, body_top),
            Pos2::new(geom.right, body_bottom),
        ));

        let gutter = Rect::from_min_max(
            Pos2::new(body.left(), body_top),
            Pos2::new(geom.left, body_bottom),
        );
        painter.rect_filled(gutter, 0.0, WELL_BG);

        for i in 0..=5 {
            let ratio = f64::from(i) / 5.0;
            let value = meta.min_value + (meta.max_value - meta.min_value) * ratio;
            let y = val_to_y(value).round();
            bp.line_segment(
                [Pos2::new(geom.left, y), Pos2::new(geom.right, y)],
                Stroke::new(1.0, GRID_SUB.gamma_multiply(0.8)),
            );
            painter.text(
                Pos2::new(geom.left - 7.0, y.clamp(body_top + 6.0, body_bottom - 6.0)),
                Align2::RIGHT_CENTER,
                format_grid_value(value),
                mono_font(10.0),
                TEXT_MUTED,
            );
        }

        let zero_y = val_to_y(meta.zero_value).round();
        if zero_y >= body_top - 1.0 && zero_y <= body_bottom + 1.0 {
            dashed_line(
                &bp,
                Pos2::new(geom.left, zero_y),
                Pos2::new(geom.right, zero_y),
                Stroke::new(1.0, SAND.gamma_multiply(0.55)),
                4.0,
                4.0,
            );
        }

        draw_beat_grid_lines(&bp, body, geom);

        for note in notes {
            let x0 = geom.tick_to_x(note.start_tick as f64);
            let x1 = geom.tick_to_x(note.end_tick as f64);
            if x1 < geom.left || x0 > geom.right {
                continue;
            }
            bp.rect_filled(
                Rect::from_min_max(Pos2::new(x0, body_top), Pos2::new(x1, body_bottom)),
                0.0,
                Color32::from_rgba_unmultiplied(
                    126,
                    150,
                    184,
                    if self.editing.selected.contains(&note.id) {
                        18
                    } else {
                        9
                    },
                ),
            );
        }

        let unapplied = check
            .pins
            .iter()
            .filter(|p| p.channel == meta.channel && p.status != PinStatus::Effective)
            .count();
        if unapplied > 0 {
            let text = format!(
                "{unapplied} 笔「{}」未生效（虚线不进入生效曲线）",
                meta.label
            );
            let font = sans_font(10.5);
            let tw = bp
                .layout_no_wrap(text.clone(), font.clone(), CORAL)
                .size()
                .x;
            let bw = (tw + 20.0)
                .min((geom.right - geom.left - 16.0).max(120.0))
                .max(120.0);
            let banner = Rect::from_min_size(
                Pos2::new(geom.left + 8.0, body_top + 6.0),
                egui::Vec2::new(bw, 20.0),
            );
            bp.rect_filled(banner, CornerRadius::same(3), CORAL_BG);
            bp.rect_stroke(
                banner,
                CornerRadius::same(3),
                Stroke::new(1.0, CORAL.gamma_multiply(0.7)),
                egui::StrokeKind::Inside,
            );
            bp.text(banner.center(), Align2::CENTER_CENTER, text, font, CORAL);
        }

        for (_note_id, points) in check.lowered_curve(&meta.channel) {
            let seg: Vec<Pos2> = points
                .iter()
                .map(|(tick, value)| {
                    Pos2::new(geom.tick_to_x(*tick as f64), val_to_y(coord_to_f64(value)))
                })
                .collect();
            if seg.len() >= 2 {
                draw_glow_polyline(&bp, &seg, HUMAN_GOLD, 2.2, 56);
            } else if let Some(single) = seg.first() {
                bp.circle_filled(*single, 3.2, HUMAN_GOLD);
            }
        }

        let mut dot_hits: Vec<ScalarDotHit> = Vec::new();
        for pin in &check.pins {
            if pin.channel != meta.channel || pin.scalar_points.is_empty() {
                continue;
            }
            let Some(note) = notes.iter().find(|n| n.id == pin.note_id) else {
                continue;
            };
            if pin.status == PinStatus::Effective {
                for (idx, (off, value)) in pin.scalar_points.iter().enumerate() {
                    let pos = Pos2::new(
                        geom.tick_to_x((note.start_tick as i64 + *off) as f64),
                        val_to_y(coord_to_f64(value)),
                    );
                    let hovered = ui
                        .input(|i| i.pointer.hover_pos())
                        .is_some_and(|h| h.distance(pos) < 9.0);
                    bp.circle_filled(pos, if hovered { 6.0 } else { 4.8 }, WELL_BG);
                    bp.circle_filled(pos, if hovered { 4.4 } else { 3.4 }, HUMAN_GOLD);
                    if self.editing.selected.contains(&note.id) || hovered {
                        bp.circle_stroke(
                            pos,
                            4.8,
                            Stroke::new(1.0, HUMAN_GOLD.gamma_multiply(0.7)),
                        );
                    }
                    dot_hits.push(ScalarDotHit {
                        pos,
                        note_id: note.id.clone(),
                        index: idx,
                        points: pin.scalar_points.clone(),
                    });
                }
            } else {
                let ghost: Vec<Pos2> = pin
                    .scalar_points
                    .iter()
                    .map(|(off, value)| {
                        Pos2::new(
                            geom.tick_to_x((note.start_tick as i64 + *off) as f64),
                            val_to_y(coord_to_f64(value)),
                        )
                    })
                    .collect();
                let color = if pin.status == PinStatus::Inapplicable {
                    CORAL
                } else {
                    SAND
                };
                draw_poly_or_dashed(&bp, &ghost, Stroke::new(1.8, color), true);
                for (idx, (off, value)) in pin.scalar_points.iter().enumerate() {
                    let pos = Pos2::new(
                        geom.tick_to_x((note.start_tick as i64 + *off) as f64),
                        val_to_y(coord_to_f64(value)),
                    );
                    bp.circle_filled(pos, 4.2, WELL_BG);
                    bp.circle_stroke(pos, 3.5, Stroke::new(1.4, color));
                    dot_hits.push(ScalarDotHit {
                        pos,
                        note_id: note.id.clone(),
                        index: idx,
                        points: pin.scalar_points.clone(),
                    });
                }
            }
        }

        if let Some(drag) = &self.drags.scalar_curve_drag
            && drag.channel == meta.channel
            && let Some(note) = notes.iter().find(|n| n.id == drag.note_id)
        {
            let pts: Vec<Pos2> = drag
                .points
                .iter()
                .map(|(off, value)| {
                    Pos2::new(
                        geom.tick_to_x((note.start_tick as i64 + *off) as f64),
                        val_to_y(coord_to_f64(value)),
                    )
                })
                .collect();
            draw_poly_or_dashed(&bp, &pts, Stroke::new(2.6, HUMAN_GOLD), false);
            for p in &pts {
                bp.circle_filled(*p, 4.4, HUMAN_GOLD);
            }
        }

        let ph = self
            .playhead_tick()
            .unwrap_or(self.playback.cursor_tick as f64);
        let px = geom.tick_to_x(ph).round();
        if px >= geom.left && px <= geom.right {
            bp.line_segment(
                [Pos2::new(px, body_top), Pos2::new(px, body_bottom)],
                Stroke::new(3.2, WELL_BG),
            );
            bp.line_segment(
                [Pos2::new(px, body_top), Pos2::new(px, body_bottom)],
                Stroke::new(1.5, PLAYHEAD),
            );
        }

        if !curve_channel_consumed(
            &meta.channel,
            &self.current_engine_supported_curve_channels(),
        ) {
            let font = sans_font(10.5);
            let tw = bp
                .layout_no_wrap(CURVE_NOT_CONSUMED_HINT.to_owned(), font.clone(), TEXT_MUTED)
                .size()
                .x;
            let pill = Rect::from_min_size(
                Pos2::new(
                    (geom.right - tw - 22.0).max(geom.left + 8.0),
                    body_top + 6.0,
                ),
                egui::Vec2::new(tw + 14.0, 20.0),
            );
            bp.rect_filled(pill, CornerRadius::same(3), ELEVATED_BG);
            bp.rect_stroke(
                pill,
                CornerRadius::same(3),
                Stroke::new(1.0, BORDER_SUBTLE),
                egui::StrokeKind::Inside,
            );
            bp.text(
                pill.center(),
                Align2::CENTER_CENTER,
                CURVE_NOT_CONSUMED_HINT,
                font,
                TEXT_MUTED,
            );
        }

        let timeline_body = Rect::from_min_max(
            Pos2::new(geom.left, body_top),
            Pos2::new(geom.right, body_bottom),
        );
        let response = ui.interact(
            timeline_body,
            ui.id().with("scalar_curve_lane").with(&meta.channel),
            Sense::click_and_drag(),
        );

        if response.secondary_clicked()
            && self.preview_node.is_none()
            && let Some(pos) = response.interact_pointer_pos()
            && let Some(hit) = dot_hits.iter().find(|h| h.pos.distance(pos) < 9.0)
        {
            let track_id = self.editing.track.clone();
            let res = self.remove_scalar_curve_point(
                self.displayed_pin,
                &track_id,
                &hit.note_id,
                &meta.channel,
                hit.index,
                check,
            );
            self.report_edit(res, "已移除自定义曲线控制点（可撤销）", ctx);
        }

        if response.clicked()
            && self.preview_node.is_none()
            && let Some(pos) = response.interact_pointer_pos()
            && local_lane_double(&mut self.drags.last_lane_click, pos, ui.input(|i| i.time))
        {
            let tick = geom.x_to_tick(pos.x);
            if let Some(note) = notes
                .iter()
                .find(|n| tick >= n.start_tick as f64 && tick < n.end_tick as f64)
            {
                let off = local_note_offset(tick, note);
                let value = quantize_lane_value(y_to_val(pos.y), meta);
                let mut points: Vec<(i64, Coord)> = check
                    .pins
                    .iter()
                    .find(|p| p.note_id == note.id && p.channel == meta.channel)
                    .map(|p| p.scalar_points.clone())
                    .unwrap_or_default();
                points.retain(|(existing_off, _)| *existing_off != off);
                points.push((off, value_to_coord(value)));
                let track_id = self.editing.track.clone();
                let res = self.commit_scalar_curve_points(
                    self.displayed_pin,
                    &track_id,
                    &note.id,
                    &meta.channel,
                    points,
                );
                self.report_edit(
                    res,
                    format!(
                        "已添加自定义曲线点（字内偏移 {off} tick，值 {}）",
                        format_grid_value(value)
                    ),
                    ctx,
                );
            }
        }

        if response.drag_started()
            && self.preview_node.is_none()
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
            && let Some(hit) = dot_hits.iter().find(|h| h.pos.distance(origin) < 10.0)
        {
            self.drags.scalar_curve_drag = Some(ScalarCurveDrag {
                track_id: self.editing.track.clone(),
                channel: meta.channel.clone(),
                note_id: hit.note_id.clone(),
                points: hit.points.clone(),
                dragging_index: Some(hit.index),
                expected: self.displayed_pin,
            });
        }

        if let Some(mut drag) = self.drags.scalar_curve_drag.take() {
            if drag.channel == meta.channel && ui.input(|i| i.pointer.primary_down()) {
                if let Some(pos) = ui.input(|i| i.pointer.interact_pos())
                    && let Some(idx) = drag.dragging_index
                    && let Some(point) = drag.points.get_mut(idx)
                {
                    let value = quantize_lane_value(y_to_val(pos.y), meta);
                    point.1 = value_to_coord(value);
                }
                self.drags.scalar_curve_drag = Some(drag);
            } else {
                let res = self.commit_scalar_curve_points(
                    drag.expected,
                    &drag.track_id,
                    &drag.note_id,
                    &drag.channel,
                    drag.points,
                );
                self.report_edit(res, "已移动自定义曲线控制点（1 次拖动 = 1 步撤销）", ctx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DemoScene, LocalPoint};
    use num_bigint::BigInt;
    use parhelion::pin_lifecycle::pin_channel;

    fn detune_meta() -> ScalarCurveMeta {
        ScalarCurveMeta {
            channel: "demo/detune".to_owned(),
            label: "微调".to_owned(),
            unit_label: "半音".to_owned(),
            min_value: -2.0,
            max_value: 2.0,
            zero_value: 0.0,
            value_step: 0.01,
        }
    }

    fn vibrato_meta() -> ScalarCurveMeta {
        ScalarCurveMeta {
            channel: "demo/vibrato".to_owned(),
            label: "颤音".to_owned(),
            unit_label: "Hz".to_owned(),
            min_value: 0.0,
            max_value: 8.0,
            zero_value: 1.0,
            value_step: 0.05,
        }
    }

    fn assert_coord_eq(actual: &Coord, expected: &Coord) {
        assert_eq!(actual.numer(), expected.numer());
        assert_eq!(actual.denom(), expected.denom());
    }

    #[test]
    fn scalar_lane_mapping_roundtrip_boundaries_and_exact_coord() {
        let meta = detune_meta();
        let top = 10.0;
        let bottom = 110.0;
        // 方向约定：max_value 在 body_top，min_value 在 body_bottom。
        assert!((value_to_lane_y(2.0, top, bottom, &meta) - top).abs() < 1e-5);
        assert!((value_to_lane_y(-2.0, top, bottom, &meta) - bottom).abs() < 1e-5);
        assert!((value_to_lane_y(0.0, top, bottom, &meta) - 60.0).abs() < 1e-5);

        for v in [-2.0, -1.37, -0.5, 0.0, 0.333, 1.25, 2.0] {
            let y = value_to_lane_y(v, top, bottom, &meta);
            let back = lane_y_to_value(y, top, bottom, &meta);
            assert!(
                (back - v).abs() < meta.value_step * 0.5,
                "roundtrip {v} -> {y} -> {back} exceeds half step"
            );
        }

        let c1 = value_to_coord(0.125);
        assert_eq!(c1.numer(), &BigInt::from(1));
        assert_eq!(c1.denom(), &BigInt::from(8));

        let c2 = value_to_coord(-0.1234);
        assert_eq!(c2.numer(), &BigInt::from(-123));
        assert_eq!(c2.denom(), &BigInt::from(1000));
        assert!((coord_to_f64(&c2) + 0.123).abs() < 1e-12);

        let c3 = value_to_coord(1.5);
        assert_eq!(c3.numer(), &BigInt::from(3));
        assert_eq!(c3.denom(), &BigInt::from(2));

        assert!((quantize_lane_value(0.124, &meta) - 0.12).abs() < 1e-9);
        assert!((quantize_lane_value(9.0, &meta) - meta.max_value).abs() < 1e-9);
        assert!((quantize_lane_value(-9.0, &meta) - meta.min_value).abs() < 1e-9);

        let norm = normalize_scalar_points(&[
            (50, value_to_coord(1.0)),
            (10, value_to_coord(0.5)),
            (50, value_to_coord(2.0)),
        ]);
        assert_eq!(norm.len(), 2);
        assert_eq!(norm[0].0, 10);
        assert_eq!(norm[1].0, 50);
        assert_coord_eq(&norm[1].1, &value_to_coord(1.0));
    }

    #[test]
    fn register_custom_curve_channel_validates_and_keeps_builtin_tail() {
        let mut editor = Editor::with_audio_mode(true);
        assert!(editor.panels.scalar_curve_metas.is_empty());
        assert_eq!(editor.panels.bottom_lane, crate::BottomLane::PitchOffset);
        assert_eq!(editor.controller.session.curve_channels().len(), 3);

        editor
            .register_custom_curve_channel(scalar_curve_spec("demo/detune"), detune_meta())
            .unwrap();
        {
            let channels = editor.controller.session.curve_channels();
            assert_eq!(channels.len(), 4);
            assert_eq!(channels[0].id, "demo/detune");
            assert_eq!(channels[1].id, pin_channel::PITCH);
            assert_eq!(channels[2].id, pin_channel::PITCH_OFFSET);
            assert_eq!(channels[3].id, pin_channel::DURATION);
        }
        assert_eq!(editor.panels.scalar_curve_metas.len(), 1);

        // 重复注册拒绝且不改变会话/元数据。
        assert!(
            editor
                .register_custom_curve_channel(scalar_curve_spec("demo/detune"), detune_meta())
                .is_err()
        );
        // 内置三通道名拒绝。
        let mut builtin_meta = detune_meta();
        builtin_meta.channel = pin_channel::PITCH_OFFSET.to_owned();
        assert!(
            editor
                .register_custom_curve_channel(
                    scalar_curve_spec(pin_channel::PITCH_OFFSET),
                    builtin_meta
                )
                .is_err()
        );
        // meta.channel 与 spec.id 不一致拒绝。
        assert!(
            editor
                .register_custom_curve_channel(scalar_curve_spec("demo/other"), detune_meta())
                .is_err()
        );
        // 空白 id 拒绝。
        assert!(
            editor
                .register_custom_curve_channel(
                    scalar_curve_spec("  "),
                    ScalarCurveMeta {
                        channel: "  ".to_owned(),
                        ..detune_meta()
                    }
                )
                .is_err()
        );

        assert_eq!(editor.controller.session.curve_channels().len(), 4);
        assert_eq!(editor.panels.scalar_curve_metas.len(), 1);
        assert_eq!(editor.panels.scalar_curve_metas[0].channel, "demo/detune");
    }

    fn commit_on_editor(
        editor: &mut Editor,
        note_id: &str,
        channel: &str,
        points: Vec<(i64, Coord)>,
    ) -> EditOutcome {
        let expected = editor.displayed_pin;
        editor
            .commit_scalar_curve_points(expected, "lead", note_id, channel, points)
            .expect("commit custom curve points should succeed")
    }

    #[test]
    fn custom_curve_commit_undo_redo_remove_and_archive_roundtrip() {
        let mut editor = Editor::with_audio_mode(true);
        let ctx = egui::Context::default();
        // 先注册再 load_scene，验证 load_scene 自动把宿主 specs 装回新建 session 且 meta 不清空。
        editor
            .register_custom_curve_channel(scalar_curve_spec("demo/detune"), detune_meta())
            .unwrap();
        editor
            .register_custom_curve_channel(scalar_curve_spec("demo/vibrato"), vibrato_meta())
            .unwrap();
        editor.load_scene(DemoScene::Studio, &ctx);

        assert_eq!(editor.panels.scalar_curve_metas.len(), 2);
        assert!(
            editor
                .controller
                .session
                .curve_channels()
                .iter()
                .any(|c| c.id == "demo/detune")
        );
        assert!(
            editor
                .controller
                .session
                .curve_channels()
                .iter()
                .any(|c| c.id == "demo/vibrato")
        );

        let note = editor
            .controller
            .session
            .snapshot()
            .track("lead")
            .unwrap()
            .notes
            .iter()
            .find(|n| n.end_tick - n.start_tick >= 100)
            .cloned()
            .unwrap();
        let span = (note.end_tick - note.start_tick) as i64;
        let off_a = 10;
        let off_b = (span / 2).max(off_a + 2).min(span - 1);
        let start = note.start_tick as i64;

        // 同音符先挂内置 pitch_offset（独立于自定义通道）。
        editor
            .controller
            .session
            .upsert_pin(
                editor.displayed_pin,
                "lead",
                &note.id,
                PinDraft::PitchOffset(vec![LocalPoint::from_offset_milli(off_a, 400)]),
                &editor.pin_host(),
            )
            .unwrap();
        editor.sync_after_history_change();

        editor.panels.bottom_lane = crate::BottomLane::Custom("demo/detune".to_owned());
        let detune_expected = vec![(off_a, value_to_coord(-0.5)), (off_b, value_to_coord(0.75))];
        let outcome = commit_on_editor(
            &mut editor,
            &note.id,
            "demo/detune",
            vec![(off_b, value_to_coord(0.75)), (off_a, value_to_coord(-0.5))],
        );
        assert!(outcome.changed);
        assert_eq!(
            editor.panels.bottom_lane,
            crate::BottomLane::Custom("demo/detune".to_owned())
        );

        let vibrato_expected = vec![(off_a, value_to_coord(1.5)), (off_b, value_to_coord(-1.25))];
        assert!(
            commit_on_editor(
                &mut editor,
                &note.id,
                "demo/vibrato",
                vibrato_expected.clone(),
            )
            .changed
        );

        let check = editor
            .controller
            .session
            .inspect_pins("lead", &editor.pin_host())
            .unwrap();
        let detune_lowered = check.lowered_curve("demo/detune");
        assert_eq!(detune_lowered.len(), 1);
        assert_eq!(detune_lowered[0].0, note.id);
        // lowered_curve 是乐谱绝对 tick（note.start_tick + 字内偏移）。
        assert_eq!(
            detune_lowered[0]
                .1
                .iter()
                .map(|(t, _)| *t)
                .collect::<Vec<_>>(),
            vec![start + off_a, start + off_b]
        );
        assert!((coord_to_f64(&detune_lowered[0].1[0].1) + 0.5).abs() < 1e-12);
        assert!((coord_to_f64(&detune_lowered[0].1[1].1) - 0.75).abs() < 1e-12);

        let vibrato_lowered = check.lowered_curve("demo/vibrato");
        assert_eq!(vibrato_lowered.len(), 1);
        assert!((coord_to_f64(&vibrato_lowered[0].1[0].1) - 1.5).abs() < 1e-12);

        // 内置 lowered_pitch_offsets 只含内置 pin 的 1 个点，不混入自定义曲线。
        let builtin_lowered: Vec<_> = check
            .lowered_pitch_offsets
            .iter()
            .filter(|(nid, _)| nid == &note.id)
            .collect();
        assert_eq!(builtin_lowered.len(), 1);
        assert_eq!(builtin_lowered[0].1.len(), 1);

        let detune_view = check
            .pins
            .iter()
            .find(|p| p.channel == "demo/detune")
            .unwrap();
        assert!(detune_view.points.is_empty());
        assert_eq!(detune_view.scalar_points, detune_expected);
        assert_eq!(detune_view.status, PinStatus::Effective);

        // 无变化提交不落历史边。
        let pin_before_noop = editor.controller.session.history_pin();
        assert!(
            !commit_on_editor(
                &mut editor,
                &note.id,
                "demo/detune",
                detune_expected.clone()
            )
            .changed
        );
        assert_eq!(editor.controller.session.history_pin(), pin_before_noop);

        // undo 依次撤掉 vibrato、detune，内置 pitch_offset 始终保留。
        editor.undo(&ctx);
        let after_undo1 = editor
            .controller
            .session
            .inspect_pins("lead", &editor.pin_host())
            .unwrap();
        assert!(after_undo1.lowered_curve("demo/vibrato").is_empty());
        assert_eq!(after_undo1.lowered_curve("demo/detune").len(), 1);

        editor.undo(&ctx);
        let after_undo2 = editor
            .controller
            .session
            .inspect_pins("lead", &editor.pin_host())
            .unwrap();
        assert!(after_undo2.lowered_curve("demo/detune").is_empty());
        assert!(after_undo2.lowered_curve("demo/vibrato").is_empty());
        assert!(
            after_undo2
                .lowered_pitch_offsets
                .iter()
                .any(|(id, _)| id == &note.id)
        );

        editor.redo(&ctx);
        editor.redo(&ctx);
        let after_redo = editor
            .controller
            .session
            .inspect_pins("lead", &editor.pin_host())
            .unwrap();
        assert_eq!(after_redo.lowered_curve("demo/detune").len(), 1);
        assert_eq!(after_redo.lowered_curve("demo/vibrato").len(), 1);

        // 右键删点：先删 1 个剩 1 个，再删最后 1 个时删除整笔 detune pin，不波及 vibrato 与内置 pitch_offset。
        let mut removed_one = editor
            .remove_scalar_curve_point(
                editor.displayed_pin,
                "lead",
                &note.id,
                "demo/detune",
                1,
                &after_redo,
            )
            .unwrap();
        assert!(removed_one.changed);
        let check_one = editor
            .controller
            .session
            .inspect_pins("lead", &editor.pin_host())
            .unwrap();
        assert_eq!(
            check_one
                .pins
                .iter()
                .find(|p| p.channel == "demo/detune")
                .unwrap()
                .scalar_points
                .len(),
            1
        );

        removed_one = editor
            .remove_scalar_curve_point(
                editor.displayed_pin,
                "lead",
                &note.id,
                "demo/detune",
                0,
                &check_one,
            )
            .unwrap();
        assert!(removed_one.changed);
        let check_removed = editor
            .controller
            .session
            .inspect_pins("lead", &editor.pin_host())
            .unwrap();
        assert!(
            !check_removed
                .pins
                .iter()
                .any(|p| p.channel == "demo/detune")
        );
        assert!(
            check_removed
                .pins
                .iter()
                .any(|p| p.channel == "demo/vibrato")
        );
        assert!(
            check_removed
                .pins
                .iter()
                .any(|p| p.channel == pin_channel::PITCH_OFFSET)
        );

        commit_on_editor(
            &mut editor,
            &note.id,
            "demo/detune",
            detune_expected.clone(),
        );

        // 历史只读预览态拒绝编辑提交。
        editor.preview_node = Some((editor.displayed_pin, editor.controller.session.snapshot()));
        let preview_pin = editor.controller.session.history_pin();
        assert!(
            editor
                .commit_scalar_curve_points(
                    editor.displayed_pin,
                    "lead",
                    &note.id,
                    "demo/detune",
                    vec![(off_a, value_to_coord(0.1))],
                )
                .is_err()
        );
        assert_eq!(editor.controller.session.history_pin(), preview_pin);
        editor.preview_node = None;

        // 真实 encode_project / decode_project JSON 往返 + install_project 自动重装 specs。
        let host = editor.pin_host();
        let json = crate::project::encode_project(
            &editor.controller.session,
            &editor.controller.track_graphs,
            editor.playback.voice_body,
            editor.playback.pitch_engine,
            &host,
        )
        .unwrap();
        let loaded = crate::project::decode_project(&json, &host).unwrap();
        // from_archive 默认只装内置三通道，必须依靠 install_project 重装自定义 specs。
        assert!(
            !loaded
                .session
                .curve_channels()
                .iter()
                .any(|c| c.id == "demo/detune")
        );

        editor.drags.scalar_curve_drag = Some(ScalarCurveDrag {
            track_id: "lead".to_owned(),
            channel: "demo/detune".to_owned(),
            note_id: note.id.clone(),
            points: detune_expected.clone(),
            dragging_index: Some(0),
            expected: editor.displayed_pin,
        });
        editor.install_project(
            loaded.session,
            loaded.initial_track.clone(),
            "custom_roundtrip.json".to_owned(),
            true,
        );

        assert!(editor.drags.scalar_curve_drag.is_none());
        assert_eq!(editor.panels.scalar_curve_metas.len(), 2);
        assert_eq!(editor.controller.session.curve_channels().len(), 5);

        let reopened = editor
            .controller
            .session
            .inspect_pins("lead", &editor.pin_host())
            .unwrap();
        let detune_reopened = reopened
            .pins
            .iter()
            .find(|p| p.channel == "demo/detune")
            .expect("detune pin must survive archive reopen without UnknownChannel");
        assert_eq!(detune_reopened.scalar_points, detune_expected);
        assert_eq!(detune_reopened.status, PinStatus::Effective);
        let vibrato_reopened = reopened
            .pins
            .iter()
            .find(|p| p.channel == "demo/vibrato")
            .unwrap();
        assert_eq!(vibrato_reopened.scalar_points, vibrato_expected);

        let detune_lowered_re = reopened.lowered_curve("demo/detune");
        assert_eq!(detune_lowered_re.len(), 1);
        assert_eq!(detune_lowered_re[0].1[0].0, start + off_a);
        assert_eq!(reopened.lowered_curve("demo/vibrato").len(), 1);
        assert!(reopened.pins.iter().any(|p| p.channel == pin_channel::PITCH_OFFSET && p.status == PinStatus::Effective));
    }

    #[test]
    fn draw_bottom_lane_custom_branch_renders_tabs_and_missing_meta_safely() {
        let mut editor = Editor::with_audio_mode(true);
        editor
            .register_custom_curve_channel(scalar_curve_spec("demo/detune"), detune_meta())
            .unwrap();
        editor.panels.bottom_lane = crate::BottomLane::Custom("demo/detune".to_owned());
        editor.load_scene(DemoScene::Studio, &egui::Context::default());

        let ctx = egui::Context::default();
        crate::ui::theme::configure(&ctx);
        let snapshot = editor.controller.session.snapshot();
        let notes = snapshot.track("lead").unwrap().notes.clone();
        let check = editor
            .controller
            .session
            .inspect_pins("lead", &editor.pin_host())
            .unwrap();
        let geom = TimelineGeom::new(80.0, 760.0, 0.0, 108.0);

        let render = |editor: &mut Editor| {
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let header = Rect::from_min_max(Pos2::ZERO, Pos2::new(760.0, 30.0));
                    let body = Rect::from_min_max(Pos2::new(0.0, 30.0), Pos2::new(760.0, 200.0));
                    editor.draw_bottom_lane(ui, header, body, &geom, ctx, &notes, &check);
                });
            });
        };

        render(&mut editor);
        assert!(editor.ui_hit_rects.contains_key("lane_pitch"));
        assert!(editor.ui_hit_rects.contains_key("lane_duration"));
        assert!(editor.ui_hit_rects.contains_key("lane_curve:demo/detune"));

        // meta 缺失时画安全提示而不 panic。
        editor.panels.bottom_lane = crate::BottomLane::Custom("demo/unregistered".to_owned());
        render(&mut editor);
        assert_eq!(
            editor.panels.bottom_lane,
            crate::BottomLane::Custom("demo/unregistered".to_owned())
        );
    }

    use parhelion_app::{NewNote, NoteRetime};

    fn insert_test_note(
        editor: &mut Editor,
        id: &str,
        after: Option<&str>,
        start: u64,
        end: u64,
        lyric: &str,
    ) {
        let mut note = NewNote::new(id, start, end, 62);
        note.content.lyric = Some(lyric.to_owned());
        note.after_id = after.map(str::to_owned);
        editor
            .controller
            .session
            .insert_note(editor.displayed_pin, "lead", note)
            .expect("insert test note");
        editor.sync_after_history_change();
        editor.refresh_caches();
    }

    fn retime_note_end(editor: &mut Editor, id: &str, new_end: u64) {
        let (start, pitch) = {
            let note = editor
                .controller
                .session
                .snapshot()
                .note("lead", id)
                .expect("note exists")
                .clone();
            (note.start_tick, note.content.pitch)
        };
        editor
            .controller
            .session
            .retime_notes(
                editor.controller.session.history_pin(),
                vec![NoteRetime::new("lead", id, start, new_end, pitch)],
            )
            .expect("retime note");
        editor.sync_after_history_change();
        editor.refresh_caches();
    }

    #[test]
    fn default_editor_has_no_custom_metas_and_default_bottom_lane() {
        let editor = Editor::with_audio_mode(true);
        assert!(editor.panels.scalar_curve_metas.is_empty());
        assert!(editor.custom_curve_specs.is_empty());
        assert_eq!(editor.panels.bottom_lane, crate::BottomLane::PitchOffset);
        assert_eq!(editor.controller.session.curve_channels().len(), 3);
    }

    #[test]
    fn custom_pins_never_enter_piano_roll_overlay_or_builtin_pitch_buckets() {
        use crate::ui::roll::is_roll_overlay_ghost_pin;

        let mut editor = Editor::with_audio_mode(true);
        editor
            .register_custom_curve_channel(scalar_curve_spec("demo/detune"), detune_meta())
            .unwrap();
        insert_test_note(&mut editor, "n1", None, 0, 480, "啦");
        insert_test_note(&mut editor, "n2", Some("n1"), 480, 960, "云");

        // 先合法挂载，再缩短音符使两笔 pin 同时变为 Inapplicable（运行时 upsert 拒绝越界点）。
        commit_on_editor(
            &mut editor,
            "n1",
            "demo/detune",
            vec![(10, value_to_coord(0.5)), (400, value_to_coord(1.0))],
        );
        editor
            .controller
            .session
            .upsert_pin(
                editor.controller.session.history_pin(),
                "lead",
                "n1",
                PinDraft::PitchOffset(vec![
                    LocalPoint::from_offset_milli(10, 300),
                    LocalPoint::from_offset_milli(420, 500),
                ]),
                &editor.pin_host(),
            )
            .unwrap();
        editor.sync_after_history_change();
        retime_note_end(&mut editor, "n1", 240);
        let span = 240;

        let check = editor
            .controller
            .session
            .inspect_pins("lead", &editor.pin_host())
            .unwrap();
        let custom_pin = check
            .pins
            .iter()
            .find(|p| p.channel == "demo/detune")
            .expect("custom pin exists");
        assert_eq!(custom_pin.status, PinStatus::Inapplicable);
        assert!(!custom_pin.scalar_points.is_empty());
        assert!(custom_pin.points.is_empty());
        assert!(!is_roll_overlay_ghost_pin(custom_pin));

        // 双保险验证：即使未来有人误给自定义 pin 填了 points，channel 判断仍拦住它。
        let mut forged = custom_pin.clone();
        forged.points = vec![LocalPoint::from_offset_milli(span + 60, 500)];
        assert!(!forged.points.is_empty());
        assert!(!is_roll_overlay_ghost_pin(&forged));

        let builtin_pin = check
            .pins
            .iter()
            .find(|p| p.channel == pin_channel::PITCH_OFFSET)
            .expect("builtin pitch_offset pin exists");
        assert_eq!(builtin_pin.status, PinStatus::Inapplicable);
        assert!(is_roll_overlay_ghost_pin(builtin_pin));

        // 自定义曲线不进入内置 lowered_pitch_offsets / lowered_score_pitch。
        assert!(check.lowered_pitch_offsets.is_empty());
        assert!(check.lowered_score_pitch.is_empty());
        assert!(check.lowered_curve("demo/detune").is_empty());

        // 另一音符的自定义生效曲线只进自定义 lowered 桶，不进内置音高桶。
        commit_on_editor(
            &mut editor,
            "n2",
            "demo/detune",
            vec![(10, value_to_coord(0.25)), (120, value_to_coord(0.75))],
        );
        let check_ok = editor
            .controller
            .session
            .inspect_pins("lead", &editor.pin_host())
            .unwrap();
        assert_eq!(check_ok.lowered_curve("demo/detune").len(), 1);
        assert_eq!(check_ok.lowered_curve("demo/detune")[0].0, "n2");
        assert!(check_ok.lowered_pitch_offsets.is_empty());
    }

    #[test]
    fn inspector_custom_title_summary_and_clear_preserve_builtin_pitch_offset() {
        let mut editor = Editor::with_audio_mode(true);
        let ctx = egui::Context::default();
        editor
            .register_custom_curve_channel(scalar_curve_spec("demo/detune"), detune_meta())
            .unwrap();
        insert_test_note(&mut editor, "n1", None, 0, 480, "啦");

        editor
            .controller
            .session
            .upsert_pin(
                editor.controller.session.history_pin(),
                "lead",
                "n1",
                PinDraft::PitchOffset(vec![LocalPoint::from_offset_milli(20, 350)]),
                &editor.pin_host(),
            )
            .unwrap();
        editor.sync_after_history_change();
        editor.refresh_caches();

        commit_on_editor(
            &mut editor,
            "n1",
            "demo/detune",
            vec![
                (5, value_to_coord(-0.5)),
                (60, value_to_coord(1.25)),
                (120, value_to_coord(0.0)),
            ],
        );
        editor.refresh_caches();

        assert_eq!(
            editor.pin_display_label("demo/detune", PinKind::PitchOffset),
            "微调"
        );
        assert_eq!(
            editor.pin_display_label(pin_channel::PITCH_OFFSET, PinKind::PitchOffset),
            PinKind::PitchOffset.label()
        );
        assert_eq!(
            editor.pin_display_label("demo/no_meta", PinKind::PitchOffset),
            PinKind::PitchOffset.label()
        );

        let check = editor
            .controller
            .session
            .inspect_pins("lead", &editor.pin_host())
            .unwrap();
        let custom = check
            .pins
            .iter()
            .find(|p| p.channel == "demo/detune")
            .unwrap()
            .clone();
        assert!(is_custom_scalar_pin(&custom));
        assert!(!is_custom_scalar_pin(
            check
                .pins
                .iter()
                .find(|p| p.channel == pin_channel::PITCH_OFFSET)
                .unwrap()
        ));
        assert_eq!(custom.scalar_points.len(), 3);
        let summary = editor.pin_summary_text(&custom);
        assert!(summary.contains('3'), "summary has point count: {summary}");
        assert!(
            summary.contains("demo/detune"),
            "summary has channel: {summary}"
        );
        assert!(
            !summary.contains("半音偏移"),
            "custom summary avoids semitone wording: {summary}"
        );

        let builtin_before = check
            .pins
            .iter()
            .find(|p| p.channel == pin_channel::PITCH_OFFSET)
            .unwrap()
            .id
            .clone();
        let pin_before_clear = editor.controller.session.history_pin();

        editor.discard_channel_pin("lead", "n1", "demo/detune", &ctx);
        editor.refresh_caches();
        let after = editor
            .controller
            .session
            .inspect_pins("lead", &editor.pin_host())
            .unwrap();
        assert!(after.pins.iter().all(|p| p.channel != "demo/detune"));
        assert_eq!(after.pins.len(), 1);
        assert_eq!(after.pins[0].id, builtin_before);
        assert_eq!(after.pins[0].status, PinStatus::Effective);
        assert!(editor.controller.session.history_pin().value() > pin_before_clear.value());

        // 清除自定义曲线只落 1 条历史边，一次 undo 恢复两笔。
        editor.undo(&ctx);
        editor.refresh_caches();
        let restored = editor
            .controller
            .session
            .inspect_pins("lead", &editor.pin_host())
            .unwrap();
        assert_eq!(restored.pins.len(), 2);
        assert!(restored.pins.iter().any(|p| p.channel == "demo/detune"));
        assert!(restored.pins.iter().any(|p| p.id == builtin_before));

        // 预览态只读守卫：清除按钮调用的方法不改状态。
        editor.preview_node = Some((editor.displayed_pin, editor.controller.session.snapshot()));
        let preview_history_pin = editor.controller.session.history_pin();
        editor.discard_channel_pin("lead", "n1", "demo/detune", &ctx);
        assert_eq!(editor.controller.session.history_pin(), preview_history_pin);
        assert_eq!(
            editor
                .controller
                .session
                .inspect_pins("lead", &editor.pin_host())
                .unwrap()
                .pins
                .len(),
            2
        );
    }

    #[test]
    fn custom_inapplicable_excluded_from_rescale_and_repatch_no_duplicate_channel() {
        use crate::app::actions::pin_actions::rescalable_pitch_pin_ids;

        let mut editor = Editor::with_audio_mode(true);
        let ctx = egui::Context::default();
        editor
            .register_custom_curve_channel(scalar_curve_spec("demo/detune"), detune_meta())
            .unwrap();
        editor
            .register_custom_curve_channel(scalar_curve_spec("demo/vibrato"), vibrato_meta())
            .unwrap();
        insert_test_note(&mut editor, "n1", None, 0, 480, "啦");
        insert_test_note(&mut editor, "n2", Some("n1"), 480, 960, "云");

        // 先合法挂载，再缩短 n1 到 0..240 使 detune 与内置 pitch_offset 同时越界，vibrato 保持生效。
        commit_on_editor(
            &mut editor,
            "n1",
            "demo/detune",
            vec![(10, value_to_coord(0.2)), (360, value_to_coord(0.9))],
        );
        commit_on_editor(
            &mut editor,
            "n1",
            "demo/vibrato",
            vec![(10, value_to_coord(1.0)), (120, value_to_coord(2.0))],
        );
        editor
            .controller
            .session
            .upsert_pin(
                editor.controller.session.history_pin(),
                "lead",
                "n1",
                PinDraft::PitchOffset(vec![
                    LocalPoint::from_offset_milli(20, 250),
                    LocalPoint::from_offset_milli(380, 600),
                ]),
                &editor.pin_host(),
            )
            .unwrap();
        editor.sync_after_history_change();
        retime_note_end(&mut editor, "n1", 240);

        let check = editor
            .controller
            .session
            .inspect_pins("lead", &editor.pin_host())
            .unwrap();
        let detune_pin = check
            .pins
            .iter()
            .find(|p| p.channel == "demo/detune")
            .unwrap();
        let builtin_pin = check
            .pins
            .iter()
            .find(|p| p.channel == pin_channel::PITCH_OFFSET)
            .unwrap();
        assert_eq!(detune_pin.status, PinStatus::Inapplicable);
        assert_eq!(builtin_pin.status, PinStatus::Inapplicable);

        let ids = rescalable_pitch_pin_ids(&check);
        assert_eq!(ids, vec![builtin_pin.id.clone()]);
        assert!(!ids.contains(&detune_pin.id));

        // UI 批量收进只重排内置 pitch_offset，不被同音符自定义越界 pin 阻断。
        editor.rescale_all_degraded(&ctx);
        editor.refresh_caches();
        let after_rescale = editor
            .controller
            .session
            .inspect_pins("lead", &editor.pin_host())
            .unwrap();
        let builtin_after = after_rescale
            .pins
            .iter()
            .find(|p| p.channel == pin_channel::PITCH_OFFSET)
            .unwrap();
        assert_eq!(builtin_after.status, PinStatus::Effective);
        assert!(builtin_after.points.iter().all(|p| p.offset_tick < 240));
        let detune_after = after_rescale
            .pins
            .iter()
            .find(|p| p.channel == "demo/detune")
            .unwrap();
        assert_eq!(detune_after.status, PinStatus::Inapplicable);
        assert_eq!(detune_after.scalar_points, detune_pin.scalar_points);
        assert_eq!(after_rescale.lowered_curve("demo/vibrato").len(), 1);

        // 自定义曲线参与对账预览/应用（超范围 Degrade 与合并后 NeedsReview），不触发 DuplicateChannel。
        let detune_id = detune_after.id.clone();
        let plan_degrade = editor
            .controller
            .session
            .preview_repatch(
                editor.controller.session.history_pin(),
                "lead",
                std::slice::from_ref(&detune_id),
                &editor.pin_host(),
            )
            .expect("preview_repatch on custom Inapplicable must not fail");
        assert_eq!(plan_degrade.items.len(), 1);
        assert!(!plan_degrade.would_commit);
        let nodes_before_degrade_apply = editor.controller.session.history_nodes().len();
        let out_degrade = editor
            .controller
            .session
            .apply_repatch(
                editor.controller.session.history_pin(),
                "lead",
                std::slice::from_ref(&detune_id),
                &editor.pin_host(),
            )
            .expect("apply_repatch all-degrade must succeed without DuplicateChannel");
        assert!(!out_degrade.edit.changed);
        assert_eq!(
            editor.controller.session.history_nodes().len(),
            nodes_before_degrade_apply
        );

        // 与第二个音符合并，触发跨音符对账链路与自定义双通道共用 PitchOffsetV2 重适配。
        commit_on_editor(
            &mut editor,
            "n2",
            "demo/detune",
            vec![(15, value_to_coord(-0.3)), (150, value_to_coord(0.4))],
        );
        commit_on_editor(
            &mut editor,
            "n2",
            "demo/vibrato",
            vec![(25, value_to_coord(0.8)), (180, value_to_coord(1.6))],
        );
        editor
            .controller
            .session
            .merge_notes(
                editor.controller.session.history_pin(),
                "lead",
                vec!["n1".to_owned(), "n2".to_owned()],
            )
            .expect("merge notes");
        editor.sync_after_history_change();
        editor.refresh_caches();
        let merged_check = editor
            .controller
            .session
            .inspect_pins("lead", &editor.pin_host())
            .unwrap();
        let non_eff_ids: Vec<String> = merged_check
            .pins
            .iter()
            .filter(|p| p.status != PinStatus::Effective)
            .map(|p| p.id.clone())
            .collect();
        let preview = editor
            .controller
            .session
            .preview_repatch(
                editor.controller.session.history_pin(),
                "lead",
                &non_eff_ids,
                &editor.pin_host(),
            )
            .expect("preview_repatch on merged custom curves must not return DuplicateChannel");
        assert_eq!(preview.items.len(), non_eff_ids.len());
        let applicable: Vec<String> = preview
            .items
            .iter()
            .filter(|i| i.action != parhelion_app::RepatchAction::Degrade)
            .map(|i| i.old_patch_id.clone())
            .collect();
        if !applicable.is_empty() {
            let outcome = editor
                .controller
                .session
                .apply_repatch(
                    editor.controller.session.history_pin(),
                    "lead",
                    &applicable,
                    &editor.pin_host(),
                )
                .expect("apply_repatch custom curves must succeed");
            let healed = editor
                .controller
                .session
                .inspect_pins("lead", &editor.pin_host())
                .unwrap();
            assert!(outcome.edit.changed || healed.pins.iter().any(|p| p.channel == "demo/detune"));
        }
    }

    #[test]
    fn engine_consumption_declaration_default_empty_and_pure_lookup() {
        use crate::adapter::AcousticAdapter;

        let chimera_supported =
            crate::adapter::chimera::ChimeraAdapter::new().supported_curve_channels();
        assert!(chimera_supported.is_empty());
        assert!(!curve_channel_consumed("demo/detune", &chimera_supported));
        assert!(CURVE_NOT_CONSUMED_HINT.contains("当前引擎不消费"));

        let mock_supported = vec!["demo/detune".to_owned()];
        assert!(curve_channel_consumed("demo/detune", &mock_supported));
        assert!(!curve_channel_consumed("demo/vibrato", &mock_supported));
        assert!(!curve_channel_consumed("Demo/Detune", &mock_supported));

        let editor = Editor::with_audio_mode(true);
        assert!(!curve_channel_consumed(
            "demo/detune",
            &editor.current_engine_supported_curve_channels()
        ));
    }

    #[test]
    fn two_custom_channels_merge_repatch_keep_restores_effective_value_points() {
        // 直接验证合并场景下自定义 pin 进入对账且 preview/apply 按 RepatchPlan 自然工作。
        let mut editor = Editor::with_audio_mode(true);
        editor
            .register_custom_curve_channel(scalar_curve_spec("demo/detune"), detune_meta())
            .unwrap();
        insert_test_note(&mut editor, "n1", None, 0, 480, "啦");
        insert_test_note(&mut editor, "n2", Some("n1"), 480, 960, "云");

        commit_on_editor(
            &mut editor,
            "n1",
            "demo/detune",
            vec![(30, value_to_coord(0.5)), (120, value_to_coord(1.0))],
        );
        commit_on_editor(
            &mut editor,
            "n2",
            "demo/detune",
            vec![(40, value_to_coord(-0.25)), (200, value_to_coord(0.75))],
        );

        let merged = editor
            .controller
            .session
            .merge_notes(
                editor.controller.session.history_pin(),
                "lead",
                vec!["n1".to_owned(), "n2".to_owned()],
            )
            .expect("merge two notes with custom detune pins");
        assert!(merged.changed);
        editor.sync_after_history_change();

        let check = editor
            .controller
            .session
            .inspect_pins("lead", &editor.pin_host())
            .unwrap();
        let non_eff: Vec<String> = check
            .pins
            .iter()
            .filter(|p| p.status != PinStatus::Effective)
            .map(|p| p.id.clone())
            .collect();
        assert!(
            !non_eff.is_empty(),
            "merging notes with custom pins should produce reviewable pins: {check:?}"
        );

        let preview = editor
            .controller
            .session
            .preview_repatch(
                editor.controller.session.history_pin(),
                "lead",
                &non_eff,
                &editor.pin_host(),
            )
            .expect("preview_repatch custom pins");
        assert_eq!(preview.items.len(), non_eff.len());
        let applicable: Vec<String> = preview
            .items
            .iter()
            .filter(|i| i.action != parhelion_app::RepatchAction::Degrade)
            .map(|i| i.old_patch_id.clone())
            .collect();
        assert!(
            !applicable.is_empty(),
            "expected Keep/repatchable custom items from merge: {preview:?}"
        );
        let outcome = editor
            .controller
            .session
            .apply_repatch(
                editor.controller.session.history_pin(),
                "lead",
                &applicable,
                &editor.pin_host(),
            )
            .expect("apply_repatch custom pins must not hit DuplicateChannel");
        assert!(outcome.edit.changed);

        let after = editor
            .controller
            .session
            .inspect_pins("lead", &editor.pin_host())
            .unwrap();
        let detune_pins: Vec<_> = after
            .pins
            .iter()
            .filter(|p| p.channel == "demo/detune")
            .collect();
        assert!(!detune_pins.is_empty());
        for p in &detune_pins {
            assert_eq!(p.status, PinStatus::Effective);
        }
        let lowered = after.lowered_curve("demo/detune");
        assert!(!lowered.is_empty() && lowered.iter().all(|(_, pts)| !pts.is_empty()));
        for p in &detune_pins {
            assert!(lowered.iter().any(|(nid, _)| nid == &p.note_id));
        }
    }

    #[test]
    fn inspector_custom_props_and_receipt_cards_render_expected_controls() {
        let mut editor = Editor::with_audio_mode(true);
        editor
            .register_custom_curve_channel(scalar_curve_spec("demo/detune"), detune_meta())
            .unwrap();
        insert_test_note(&mut editor, "n1", None, 0, 480, "啦");
        commit_on_editor(
            &mut editor,
            "n1",
            "demo/detune",
            vec![(10, value_to_coord(0.2)), (360, value_to_coord(0.9))],
        );
        retime_note_end(&mut editor, "n1", 240);
        editor.select_single_on("lead", "n1");
        editor.editing.draft = editor.make_draft("lead", "n1");
        editor.refresh_caches();

        let ctx = egui::Context::default();
        crate::ui::theme::configure(&ctx);
        let render = |editor: &mut Editor| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1280.0, 900.0))),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    editor.draw_inspector_panel(ui, ctx);
                });
            });
        };

        editor.panels.inspector_tab = crate::InspectorTab::Props;
        render(&mut editor);
        assert!(
            editor
                .ui_hit_rects
                .contains_key("pin_clear_custom:demo/detune")
        );

        editor.ui_hit_rects.clear();
        editor.panels.inspector_tab = crate::InspectorTab::Receipt;
        render(&mut editor);
        assert!(
            !editor.ui_hit_rects.contains_key("receipt_rescale"),
            "custom-only Degrade must not offer pitch rescale button"
        );
        assert!(editor.ui_hit_rects.contains_key("receipt_remove_custom_0"));
        assert!(editor.ui_hit_rects.contains_key("receipt_verify"));
    }
}
