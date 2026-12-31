//! 宿主自定义标量曲线通道：元数据模型、注册表、spec 工厂与提交/删除用例（零 egui 依赖）。
//!
//! 坐标约定：
//! - `PinDraft::Curve` / `PinView::scalar_points` / `ScalarCurveDrag::points` 的 tick 均为
//!   **字内偏移**（相对 `note.start_tick`）；
//! - `PinCheckReport::lowered_curve` 与 `SvsCurveSpec::lower` 输出的 `ValuePoints` tick 均为
//!   **乐谱绝对 tick**（内核 lowering 已加 `note.start_tick`，绘制时不得重复相加）。

use std::sync::Arc;

use num_bigint::BigInt;
use parhelion::pin::{Descriptor, base_schema, carrier};
use parhelion::pin_lifecycle::{
    LifecycleError, LoweredPayload, PinPayload, ProjectionFailure, SCORE_REGION_ANCHOR_KEY,
    SvsCurveSpec, assoc_put, check_pitch_offsets, default_base_providers, derive_base_with,
    find_note, pin_channel,
};
use parhelion::temporal::coord::Coord;
use parhelion_app::{AppError, EditOutcome, HistoryPin, PinDraft, PinKind, PinView, SvsSession};

use crate::{EditorApp, StatusKind, app_error_zh};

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

impl EditorApp {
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

    /// 当前激活轨道对应声学引擎声明消费的自定义曲线通道列表。
    pub(crate) fn current_engine_supported_curve_channels(&self) -> Vec<String> {
        self.controller
            .adapter_for_track(&self.editing.track)
            .map(|adapter| adapter.supported_curve_channels())
            .unwrap_or_default()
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
}
