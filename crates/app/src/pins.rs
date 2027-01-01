//! 手调干预（pin）的应用层用例与纯数据投影。
//!
//! 这里不暴露 `SvsCommand` 或版本旁表。宿主摘要、声库/音系摘要、音素规划与 patch ID
//! 铸造全部经 [`PinHost`] 显式注入。逐 pin 准入遵循 `pin_binding` 与 `project_patch`：
//! 底料变化为 `NeedsReview`，底料未变但 `expressible` 失败为 `Inapplicable`；只有通过逐 pin
//! 检查的手调子集才交给内核 `checked_probe` 做 lowering 并进入 `lowered_*` 生效投影。
//! `track_passed` 另报告整轨批量 `checked_probe_track` 是否全部通过，供横幅与诊断展示。

use std::collections::{BTreeMap, HashMap, HashSet};

use num_bigint::BigInt;
use num_traits::{Signed, ToPrimitive};
use parhelion::{
    phonology::phonology_ref::segment_of,
    pin_lifecycle::{
        BaseDigest, CheckOutcome, GenerationGraphRef, LifecycleError, LoweredPayload, LoweredPins,
        PinBase, PinChannel, PinPayload, PitchValue, ProbeInput, RepatchItemResult,
        RepatchItemStatus, RepatchPlan, SvsCommand, SvsCurveSpec, SvsPatch, SvsPatchExt, SvsTrack,
        SvsWorkspace, adjudicate_one_with_channels, checked_probe_track_with_channels,
        checked_probe_with_channels, derive_base, describe_payload_with_channels,
        expressible_on_channel, find_alive_patch, find_membership, find_note, memberships_of,
        mk_svs_patch, pin_channel, plan_repatch_one_by_channel, prepare_repatch_by_channel,
        track_notes,
    },
    pitch::Pitch,
    seam::{self, SeamError, SeamIssue, SeamSchema, TrackSeam},
    temporal::coord::Coord,
};

use std::sync::Arc;

#[cfg(test)]
use crate::NoteContent;
use crate::{AppError, EditOutcome, HistoryPin, SvsSession, note_view};

/// 手调载体在应用层的类别。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PinKind {
    PitchOffset,
    ScorePitch,
    PitchCurve,
    Duration,
    ModelOutput,
}

impl PinKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::PitchOffset => "音高偏移",
            Self::ScorePitch => "音高曲线",
            Self::PitchCurve => "贝塞尔音高曲线",
            Self::Duration => "音素时长",
            Self::ModelOutput => "模型输出",
        }
    }
}

/// 一笔手调当前是否进入整轨 lowering / 试听。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PinStatus {
    /// 整轨预检通过，该手调已进入生效投影。
    Effective,
    /// 身份底料或成员对应变化（如合字后锚到了合并音符），可尝试重适配。
    NeedsReview,
    /// 点偏移越出字长、音素下标越界或时长非法；重适配不会截断或删除它。
    Inapplicable,
    /// 本笔自身检查无异常，但整轨因其他手调未通过而暂停进入生效投影。
    Paused,
}

/// 相对所属音符起点的字内点，精确值保留在 [`PitchValue`] 中。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LocalPoint {
    pub offset_tick: i64,
    pub value: PitchValue,
}

impl LocalPoint {
    /// 以千分之一半音构造相对偏移点。
    pub fn from_offset_milli(offset_tick: i64, value_milli: i64) -> Self {
        Self {
            offset_tick,
            value: PitchValue::Offset(Coord::new(BigInt::from(value_milli), BigInt::from(1000))),
        }
    }

    /// 以千分之一 MIDI 构造绝对音高点。
    pub fn from_midi_milli(offset_tick: i64, value_milli: i64) -> Self {
        Self {
            offset_tick,
            value: PitchValue::Absolute(Pitch::Midi(Coord::new(
                BigInt::from(value_milli),
                BigInt::from(1000),
            ))),
        }
    }

    /// 仅对精确可投影到千分之一半音的值返回展示数字；ratio 没有这一投影。
    pub fn value_milli(&self) -> Option<i64> {
        match &self.value {
            PitchValue::Offset(value) | PitchValue::Absolute(Pitch::Midi(value)) => {
                Some(coord_to_milli(value))
            }
            PitchValue::Absolute(Pitch::Ratio(_)) => None,
        }
    }
}

/// 已 lowering 到乐谱绝对 tick 的点；仅供投影显示与宿主合成消费，不反写身份。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CurvePoint {
    pub tick: i64,
    pub value: PitchValue,
}

impl CurvePoint {
    /// 仅对精确可投影到千分之一半音的值返回展示数字；ratio 没有这一投影。
    pub fn value_milli(&self) -> Option<i64> {
        match &self.value {
            PitchValue::Offset(value) | PitchValue::Absolute(Pitch::Midi(value)) => {
                Some(coord_to_milli(value))
            }
            PitchValue::Absolute(Pitch::Ratio(_)) => None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DurationSegmentView {
    pub unit: String,
    pub member: u64,
    pub index: u64,
    pub duration_tick: i64,
}

/// 新建或替换一笔手调的输入。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PinDraft {
    /// 字内偏移（tick）与半音偏移（`PitchValue::Offset`），按 offset 严格递增。
    PitchOffset(Vec<LocalPoint>),
    /// 字内偏移（tick）与绝对音高（`PitchValue::Absolute`），按 offset 严格递增。
    ScorePitch(Vec<LocalPoint>),
    /// 当前字组内第 `index` 个音素的目标时长（乐谱 tick）。
    Duration { index: u64, duration_tick: i64 },
    /// 持久化恢复用的完整 `SegmentRef`（保留原 unit/member/index，不从当前 membership 反推）。
    DurationRef {
        unit: String,
        member: u64,
        index: u64,
        duration_tick: i64,
    },
    /// 自定义标量曲线：`channel` 必须是非内置三通道的已注册通道，点为 `(字内偏移 tick, 精确值)`。
    Curve {
        channel: String,
        points: Vec<(i64, Coord)>,
    },
}

impl PinDraft {
    pub fn kind(&self) -> PinKind {
        match self {
            Self::PitchOffset(_) | Self::Curve { .. } => PinKind::PitchOffset,
            Self::ScorePitch(_) => PinKind::ScorePitch,
            Self::Duration { .. } | Self::DurationRef { .. } => PinKind::Duration,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PinUpsert {
    pub track_id: String,
    pub note_id: String,
    pub draft: PinDraft,
    /// 仅由工程持久化恢复传入：保留保存时的底料摘要与未解决冲突，绝不静默重签。
    /// 普通交互编辑必须为 `None`（`upsert_pins` 会拒绝指定它）。
    pub base_digest: Option<String>,
}

impl PinUpsert {
    pub fn new(track_id: impl Into<String>, note_id: impl Into<String>, draft: PinDraft) -> Self {
        Self {
            track_id: track_id.into(),
            note_id: note_id.into(),
            draft,
            base_digest: None,
        }
    }

    pub fn with_base_digest(mut self, digest: impl Into<String>) -> Self {
        self.base_digest = Some(digest.into());
        self
    }
}

/// 宿主显式提供的能力；应用层与 demo 都不在内核内部偷读全局摘要或自造身份。
/// 单轨一次 G2P/音素 probe 的纯数据结果，供时长 pin 可表达性检查与错误归因使用。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TrackPhonemeProbe {
    pub by_note: std::collections::BTreeMap<String, Vec<String>>,
    pub failed_notes: std::collections::BTreeMap<String, String>,
    pub model_errors: Vec<String>,
}

impl TrackPhonemeProbe {
    pub fn unsupported(message: impl Into<String>) -> Self {
        Self {
            model_errors: vec![message.into()],
            ..Self::default()
        }
    }
}

pub type TrackPhonemeProbeFn<'a> =
    Arc<dyn Fn(&str, &[crate::NoteView]) -> TrackPhonemeProbe + Send + Sync + 'a>;
pub type SeamSchemaForFn<'a> = &'a dyn Fn(&str, Option<GenerationGraphRef>) -> Option<SeamSchema>;
/// `(track_id, 该快照轨道的 generation_graph 引用, 逻辑来源槽名)` → 来源 phonology digest 表项。
pub type SourcePhonologyFn<'a> =
    &'a dyn Fn(&str, Option<GenerationGraphRef>, &str) -> Option<Option<String>>;
/// `(track_id, 该快照轨道的 generation_graph 引用, 逻辑来源槽名, notes)` → 来源专属音素 probe。
pub type SourcePhonemeProbeFn<'a> =
    &'a dyn Fn(&str, Option<GenerationGraphRef>, &str, &[crate::NoteView]) -> TrackPhonemeProbe;

pub struct PinHost<'a> {
    pub digest: &'a dyn Fn(&PinBase) -> String,
    pub voicebank_digest: Option<&'a str>,
    pub phonology_digest: Option<&'a str>,
    /// 轨道级音素 probe 端口：参数为 `(track_id, 该轨音符列表)`，由宿主按当前引擎与图注入。
    pub phonemes: TrackPhonemeProbeFn<'a>,
    /// 按 `(track_id, 该快照轨道记录的 generation_graph 引用)` 解析当时图声明的 `SeamSchema`；
    /// 仅在轨道 `SvsExtras.seam` 非空时调用。
    pub seam_schema_for: Option<SeamSchemaForFn<'a>>,
    /// 逻辑来源槽名 `s` 的 `phonology_digest` 来源表：参数 `(track_id, graph_ref, source_slot)`，
    /// 外层 `None` 表示来源表无此键（unknownSource），`Some(inner)` 表示键存在、值为该来源的 `Option<String>` digest。
    pub source_phonology: Option<SourcePhonologyFn<'a>>,
    /// 来源槽专属音素 probe：参数为 `(track_id, graph_ref, source_slot, notes)`；只在显式 `source = Some(s)`
    /// 的接缝路由上使用，绝不替代 `source = None` 时的默认 `phonemes`。
    pub source_phonemes: Option<SourcePhonemeProbeFn<'a>>,
    /// HC-02 风格的确定性 patch ID 铸造端口，参数为 `(next_patch_seq, index)`。
    pub mint_id: &'a dyn Fn(u64, u64) -> String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PinIssueReason {
    PitchOutOfRange { offset_tick: i64, span_tick: i64 },
    SegmentRefMismatch,
    PhonemeIndexOutOfRange { index: u64, len: u64 },
    InvalidDuration,
    BaseChanged,
    MissingPhonologyDigest,
    TargetMissing,
    StaticAnchor,
    ModelProbe(String),
    Unsupported,
    SeamSchemaUnavailable(String),
    SeamIncompatible(Vec<SeamIssue>),
    SeamChannelUnrouted(String),
    UnknownSeamSource(String),
}

impl PinIssueReason {
    pub const fn is_out_of_range(&self) -> bool {
        matches!(
            self,
            Self::PitchOutOfRange { .. }
                | Self::PhonemeIndexOutOfRange { .. }
                | Self::InvalidDuration
                | Self::TargetMissing
        )
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PinIssueView {
    pub patch_id: Option<String>,
    pub note_id: Option<String>,
    pub channel: String,
    pub kind: Option<PinKind>,
    pub reason: PinIssueReason,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PinView {
    pub id: String,
    pub note_id: String,
    pub channel: String,
    pub kind: PinKind,
    pub status: PinStatus,
    pub points: Vec<LocalPoint>,
    /// 自定义标量曲线的精确 `(字内偏移 tick, 值)` 点列；内置 `pitch_offset` 曲线此列表为空，
    /// 其点仍在 `points` 中（自定义曲线的 `points` 为空，避免旧钢琴卷帘误当 MIDI 音高绘制）。
    pub scalar_points: Vec<(i64, Coord)>,
    pub durations: Vec<DurationSegmentView>,
    pub reasons: Vec<PinIssueReason>,
    /// 完整底料摘要，供工程持久化原样保存（主界面只显示短码）。
    pub base_digest: String,
    /// 底料摘要短码，仅供开启开发者诊断后显示。
    pub digest_short: String,
}

/// 自定义曲线 lowering 桶列表：`(channel, Vec<(note_id, 精确 (tick, value) 点列)>)`。
pub type LoweredValuePointBuckets = Vec<(String, Vec<(String, Vec<(i64, Coord)>)>)>;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PinCheckReport {
    pub track_id: String,
    /// 整轨批量结论：`checked_probe_track` 通过且全部存活 pin 均无本地问题。
    pub track_passed: bool,
    /// 内核 `checked_probe_track` 原始 `CheckIssue` 条数（含 lowering 与底料并查），供诊断视图显示。
    pub kernel_probe_issues: usize,
    pub pins: Vec<PinView>,
    pub issues: Vec<PinIssueView>,
    /// 以下 lowered_* 只包含 `status == Effective` 的手调（经内核 `checked_probe` 对准入子集 lowering 得出）。
    pub lowered_pitch_offsets: Vec<(String, Vec<CurvePoint>)>,
    pub lowered_score_pitch: Vec<(String, Vec<CurvePoint>)>,
    pub lowered_durations: Vec<(String, Vec<(u64, i64)>)>,
    /// 自定义曲线 lowering 桶：`(channel, Vec<(note_id, 精确 (乐谱绝对 tick, value) 点列)>)`。
    pub lowered_value_points: LoweredValuePointBuckets,
}

impl PinCheckReport {
    pub fn effective_count(&self) -> usize {
        self.pins
            .iter()
            .filter(|pin| pin.status == PinStatus::Effective)
            .count()
    }

    pub fn pin(&self, id: &str) -> Option<&PinView> {
        self.pins.iter().find(|pin| pin.id == id)
    }

    pub fn pins_for_note<'a>(&'a self, note_id: &'a str) -> Vec<&'a PinView> {
        self.pins
            .iter()
            .filter(|pin| pin.note_id == note_id)
            .collect()
    }

    /// 读取某个 lowering 桶的 `(note_id, 精确点列)` 列表；桶不存在时返回空 Vec。
    /// 返回指定自定义通道的生效曲线点列（乐谱绝对 tick；字内偏移由 spec.lower 加上 `note.start_tick`）。
    pub fn lowered_curve(&self, channel: &str) -> Vec<(String, Vec<(i64, Coord)>)> {
        self.lowered_value_points
            .iter()
            .find(|(ch, _)| ch == channel)
            .map(|(_, entries)| entries.clone())
            .unwrap_or_default()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RepatchAction {
    /// `Repatched(false)`：payload 原样保留，按当前底料重新签名。
    Keep,
    /// `Repatched(true)`：payload 引用经内核机械重定向后重新签名。
    Redirect,
    /// `Degraded(reason)`：未能重签；旧 pin 原样保留，不进入本次卸载或挂载。
    Degrade,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RepatchItemView {
    pub old_patch_id: String,
    pub new_patch_id: Option<String>,
    pub note_id: String,
    pub kind: PinKind,
    pub action: RepatchAction,
    pub reason: Option<PinIssueReason>,
    pub points: Vec<LocalPoint>,
    pub duration_before: Option<DurationSegmentView>,
    pub duration_after: Option<DurationSegmentView>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RepatchPreview {
    pub items: Vec<RepatchItemView>,
    pub applicable_count: usize,
    pub degraded_count: usize,
    /// true 表示提交会产生一条 Repatch 历史边；false（含全降级）表示零历史边。
    pub would_commit: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RepatchOutcome {
    pub edit: EditOutcome,
    pub preview: RepatchPreview,
}

fn coord_to_milli(value: &Coord) -> i64 {
    let scaled = value.numer() * BigInt::from(1000);
    let den = value.denom();
    let mut q = &scaled / den;
    let r = (&scaled % den).abs();
    if r * BigInt::from(2) >= den.abs() {
        q += if scaled.is_negative() { -1 } else { 1 };
    }
    q.to_i64()
        .unwrap_or(if q.is_negative() { i64::MIN } else { i64::MAX })
}

fn big_to_i64(value: &BigInt) -> i64 {
    value.to_i64().unwrap_or(if value.is_negative() {
        i64::MIN
    } else {
        i64::MAX
    })
}

fn duration_view(value: &parhelion::pin_lifecycle::SegmentDuration) -> DurationSegmentView {
    DurationSegmentView {
        unit: value.segment.unit.clone(),
        member: value.segment.member,
        index: value.segment.index,
        duration_tick: big_to_i64(&value.duration_tick),
    }
}

fn points_view(values: &[(BigInt, Coord)]) -> Vec<LocalPoint> {
    values
        .iter()
        .map(|(offset, value)| LocalPoint {
            offset_tick: big_to_i64(offset),
            value: PitchValue::Offset(value.clone()),
        })
        .collect()
}

fn pitch_points_view(values: &[(BigInt, Pitch)]) -> Vec<LocalPoint> {
    values
        .iter()
        .map(|(offset, value)| LocalPoint {
            offset_tick: big_to_i64(offset),
            value: PitchValue::Absolute(value.clone()),
        })
        .collect()
}

fn curve_points_view(values: &[(BigInt, Pitch)]) -> Vec<CurvePoint> {
    values
        .iter()
        .map(|(tick, value)| CurvePoint {
            tick: big_to_i64(tick),
            value: PitchValue::Absolute(value.clone()),
        })
        .collect()
}

fn offset_curve_points_view(values: &[(BigInt, Coord)]) -> Vec<CurvePoint> {
    values
        .iter()
        .map(|(tick, value)| CurvePoint {
            tick: big_to_i64(tick),
            value: PitchValue::Offset(value.clone()),
        })
        .collect()
}

/// 查询音符在当前字组中的 `member_index`（直接调用内核 `memberships_of`，与 pin SegmentRef 完全一致）。
pub fn note_member_index(notes: &[crate::NoteView], note_id: &str) -> Option<u64> {
    let pin_notes: Vec<parhelion::pin::PinNote> = notes
        .iter()
        .map(|n| parhelion::pin::PinNote {
            id: n.id.clone(),
            start_tick: n.start_tick,
            end_tick: n.end_tick,
            pitch: n.content.pitch.clone(),
            lyric: n.content.lyric.clone(),
            explicit_phonemes: n.content.explicit_phonemes.clone(),
            melisma_flag: n.content.melisma_flag,
        })
        .collect();
    memberships_of(&pin_notes)
        .into_iter()
        .find(|m| m.id == note_id)
        .map(|m| m.member_index)
}

struct PinPayloadView {
    kind: PinKind,
    points: Vec<LocalPoint>,
    scalar_points: Vec<(i64, Coord)>,
    durations: Vec<DurationSegmentView>,
}

fn pin_kind_and_payload(patch: &SvsPatch) -> PinPayloadView {
    match &patch.payload {
        PinPayload::PitchOffsetV2(values) if patch.channel == pin_channel::PITCH_OFFSET => {
            PinPayloadView {
                kind: PinKind::PitchOffset,
                points: points_view(values),
                scalar_points: Vec::new(),
                durations: Vec::new(),
            }
        }
        PinPayload::PitchOffsetV2(values) => PinPayloadView {
            kind: PinKind::PitchOffset,
            points: Vec::new(),
            scalar_points: values
                .iter()
                .map(|(offset, value)| (big_to_i64(offset), value.clone()))
                .collect(),
            durations: Vec::new(),
        },
        PinPayload::ScorePitchV2(values) => PinPayloadView {
            kind: PinKind::ScorePitch,
            points: pitch_points_view(values),
            scalar_points: Vec::new(),
            durations: Vec::new(),
        },
        PinPayload::PitchCurveV2(points) => PinPayloadView {
            kind: PinKind::PitchCurve,
            points: points
                .iter()
                .map(|point| LocalPoint {
                    offset_tick: big_to_i64(&point.offset_tick),
                    value: PitchValue::Absolute(point.value.clone()),
                })
                .collect(),
            scalar_points: Vec::new(),
            durations: Vec::new(),
        },
        PinPayload::PhonemeDurationV2(values) => PinPayloadView {
            kind: PinKind::Duration,
            points: Vec::new(),
            scalar_points: Vec::new(),
            durations: values.iter().map(duration_view).collect(),
        },
        PinPayload::ModelOutputV1 { .. } => PinPayloadView {
            kind: PinKind::ModelOutput,
            points: Vec::new(),
            scalar_points: Vec::new(),
            durations: Vec::new(),
        },
    }
}

fn reason_from_lifecycle(reason: &LifecycleError) -> PinIssueReason {
    match reason {
        LifecycleError::PitchOffsetOutOfRange { offset, span, .. } => {
            PinIssueReason::PitchOutOfRange {
                offset_tick: big_to_i64(offset),
                span_tick: big_to_i64(span),
            }
        }
        LifecycleError::SegmentRefMismatch { .. } => PinIssueReason::SegmentRefMismatch,
        LifecycleError::PhonemeIndexOutOfRange { index, len } => {
            PinIssueReason::PhonemeIndexOutOfRange {
                index: *index,
                len: *len,
            }
        }
        LifecycleError::InvalidDurationValue(_) => PinIssueReason::InvalidDuration,
        LifecycleError::BaseChanged => PinIssueReason::BaseChanged,
        LifecycleError::MissingPhonologyDigest(_) => PinIssueReason::MissingPhonologyDigest,
        LifecycleError::UnknownNote(_) | LifecycleError::UnknownTrack(_) => {
            PinIssueReason::TargetMissing
        }
        LifecycleError::StaticTransportFailed(_) => PinIssueReason::StaticAnchor,
        LifecycleError::ModelProbeFailed(message) => PinIssueReason::ModelProbe(message.clone()),
        LifecycleError::ChannelPayloadMismatch(..) => PinIssueReason::Unsupported,
        _ => PinIssueReason::Unsupported,
    }
}

fn map_lifecycle_error(error: LifecycleError) -> AppError {
    match error {
        LifecycleError::StalePin { expected, current } => AppError::StaleHistory {
            expected: HistoryPin::new(expected),
            current: HistoryPin::new(current),
        },
        LifecycleError::CommitFailed(error) => super::map_history_error(error),
        other => AppError::Pin(other),
    }
}

fn run_track_probe(
    track_id: &str,
    notes: &[parhelion::pin::PinNote],
    host: &PinHost<'_>,
) -> TrackPhonemeProbe {
    let views: Vec<crate::NoteView> = notes.iter().map(note_view).collect();
    (host.phonemes)(track_id, &views)
}

fn validate_draft_points<T>(points: &[T], offset_of: impl Fn(&T) -> i64) -> Result<(), AppError> {
    if points.is_empty() {
        return Err(AppError::Rejected("音高手调至少需要一个点".to_owned()));
    }
    if points.iter().any(|point| offset_of(point) < 0) {
        return Err(AppError::Rejected("手调点偏移不能为负".to_owned()));
    }
    for pair in points.windows(2) {
        if offset_of(&pair[0]) >= offset_of(&pair[1]) {
            return Err(AppError::Rejected(
                "手调点的字内位置必须严格递增且不重复".to_owned(),
            ));
        }
    }
    Ok(())
}

fn is_builtin_pin_channel(channel: &str) -> bool {
    matches!(
        channel,
        pin_channel::PITCH | pin_channel::PITCH_OFFSET | pin_channel::DURATION
    )
}

fn draft_payload(
    draft: &PinDraft,
    track_id: &str,
    notes: &[parhelion::pin::PinNote],
    note_id: &str,
) -> Result<(PinChannel, PinPayload), AppError> {
    match draft {
        PinDraft::PitchOffset(points) => {
            validate_draft_points(points, |point| point.offset_tick)?;
            let values = points
                .iter()
                .map(|point| {
                    let PitchValue::Offset(value) = &point.value else {
                        return Err(AppError::Rejected(
                            "偏移通道只能使用 PitchValue::Offset".to_owned(),
                        ));
                    };
                    Ok((BigInt::from(point.offset_tick), value.clone()))
                })
                .collect::<Result<Vec<_>, AppError>>()?;
            Ok((
                pin_channel::PITCH_OFFSET.to_owned(),
                PinPayload::PitchOffsetV2(values),
            ))
        }
        PinDraft::ScorePitch(points) => {
            validate_draft_points(points, |point| point.offset_tick)?;
            let values = points
                .iter()
                .map(|point| {
                    let PitchValue::Absolute(value) = &point.value else {
                        return Err(AppError::Rejected(
                            "绝对音高通道只能使用 PitchValue::Absolute".to_owned(),
                        ));
                    };
                    Ok((BigInt::from(point.offset_tick), value.clone()))
                })
                .collect::<Result<Vec<_>, AppError>>()?;
            Ok((
                pin_channel::PITCH.to_owned(),
                PinPayload::ScorePitchV2(values),
            ))
        }
        PinDraft::Curve { channel, points } => {
            if channel.trim().is_empty() {
                return Err(AppError::Rejected("自定义曲线通道名不能为空".to_owned()));
            }
            if is_builtin_pin_channel(channel) {
                return Err(AppError::Rejected(
                    "内置三通道请使用 PinDraft::PitchOffset / ScorePitch / Duration 草稿类型"
                        .to_owned(),
                ));
            }
            validate_draft_points(points, |point| point.0)?;
            let values = points
                .iter()
                .map(|(offset_tick, value)| (BigInt::from(*offset_tick), value.clone()))
                .collect();
            Ok((channel.clone(), PinPayload::PitchOffsetV2(values)))
        }
        PinDraft::Duration {
            index,
            duration_tick,
        } => {
            if *duration_tick <= 0 {
                return Err(AppError::Rejected("发音时长必须为正数 tick".to_owned()));
            }
            let memberships = memberships_of(notes);
            let membership =
                find_membership(&memberships, note_id).ok_or_else(|| AppError::NoteNotFound {
                    track_id: track_id.to_owned(),
                    note_id: note_id.to_owned(),
                })?;
            let segment = segment_of(membership, *index);
            Ok((
                pin_channel::DURATION.to_owned(),
                PinPayload::PhonemeDurationV2(vec![parhelion::pin_lifecycle::SegmentDuration {
                    segment,
                    duration_tick: BigInt::from(*duration_tick),
                }]),
            ))
        }
        PinDraft::DurationRef {
            unit,
            member,
            index,
            duration_tick,
        } => {
            if *duration_tick <= 0 {
                return Err(AppError::Rejected("发音时长必须为正数 tick".to_owned()));
            }
            Ok((
                pin_channel::DURATION.to_owned(),
                PinPayload::PhonemeDurationV2(vec![parhelion::pin_lifecycle::SegmentDuration {
                    segment: parhelion::phonology::phonology_ref::SegmentRef {
                        unit: unit.clone(),
                        member: *member,
                        index: *index,
                    },
                    duration_tick: BigInt::from(*duration_tick),
                }]),
            ))
        }
    }
}

pub(crate) fn build_initial_patches(
    workspace: &SvsWorkspace,
    upserts: &[PinUpsert],
    host: &PinHost<'_>,
    channels: &[SvsCurveSpec],
) -> Result<Vec<SvsPatch>, AppError> {
    let mut slots = HashSet::new();
    let mut patches = Vec::with_capacity(upserts.len());
    for (index, item) in upserts.iter().enumerate() {
        let track = workspace
            .fetch_track(&item.track_id)
            .map_err(|_| AppError::TrackNotFound {
                track_id: item.track_id.clone(),
            })?;
        if track.kind != parhelion::editing::track::TrackKind::Vocal {
            return Err(AppError::Rejected("手调只能挂在声乐轨".to_owned()));
        }
        let notes = track_notes(track);
        if find_note(&notes, &item.note_id).is_none() {
            return Err(AppError::NoteNotFound {
                track_id: item.track_id.clone(),
                note_id: item.note_id.clone(),
            });
        }
        let (channel, payload) = draft_payload(&item.draft, &item.track_id, &notes, &item.note_id)?;
        if !slots.insert((item.track_id.clone(), item.note_id.clone(), channel.clone())) {
            return Err(AppError::Rejected(
                "同一音符同一手调通道在一批中只能出现一次".to_owned(),
            ));
        }
        let descriptor = describe_payload_with_channels(&channel, &payload, channels)
            .map_err(map_lifecycle_error)?;
        let base_digest = if let Some(persisted) = &item.base_digest {
            if persisted.trim().is_empty() {
                return Err(AppError::Rejected("恢复的底料摘要不能为空".to_owned()));
            }
            // 工程恢复只还原保存时的签名与 payload；是否冲突由只读预检如实呈现，不在这里重签或拒绝。
            persisted.clone()
        } else {
            let probe = run_track_probe(&item.track_id, &notes, host);
            let ph = |note_id: &str| probe.by_note.get(note_id).cloned();
            if let Err(error) =
                expressible_on_channel(&notes, &ph, &channel, &item.note_id, &payload, channels)
            {
                if let Some(reason) = probe.failed_notes.get(&item.note_id) {
                    return Err(AppError::Rejected(reason.clone()));
                }
                return Err(map_lifecycle_error(error));
            }
            let base = derive_base(
                &item.track_id,
                &notes,
                host.voicebank_digest,
                host.phonology_digest,
                &item.note_id,
                &descriptor,
            )
            .map_err(map_lifecycle_error)?;
            (host.digest)(&base)
        };
        let patch_id = (host.mint_id)(workspace.next_patch_seq, index as u64);
        patches.push(mk_svs_patch(
            &patch_id,
            &item.track_id,
            &item.note_id,
            channel,
            &base_digest,
            payload,
            track.space.version,
        ));
    }
    Ok(patches)
}

pub(crate) fn apply_initial_pins(
    workspace: &SvsWorkspace,
    upserts: &[PinUpsert],
    host: &PinHost<'_>,
    channels: &[SvsCurveSpec],
) -> Result<SvsWorkspace, AppError> {
    if upserts.is_empty() {
        return Ok(workspace.clone());
    }
    let patches = build_initial_patches(workspace, upserts, host, channels)?;
    let command = SvsCommand::AttachPatches {
        patches,
        label: "seed_pins".to_owned(),
    };
    let minter = |seq: u64, idx: u64| (host.mint_id)(seq, idx);
    command
        .execute(workspace, minter, None)
        .map(|(next, _)| next)
        .map_err(super::map_workspace_error)
}

struct StagedPin {
    id: String,
    note_id: String,
    channel: String,
    kind: PinKind,
    points: Vec<LocalPoint>,
    scalar_points: Vec<(i64, Coord)>,
    durations: Vec<DurationSegmentView>,
    reasons: Vec<PinIssueReason>,
    digest_short: String,
    base_digest: String,
    local_ok: bool,
    lowered_ok: bool,
}

fn make_staged(patch: &SvsPatch, reasons: Vec<PinIssueReason>, lowered_ok: bool) -> StagedPin {
    let view = pin_kind_and_payload(patch);
    let local_ok = reasons.is_empty();
    let digest_hex = patch
        .base_digest
        .strip_prefix("sha256:")
        .unwrap_or(&patch.base_digest);
    let short_end = digest_hex.len().min(10);
    StagedPin {
        id: patch.pid(),
        note_id: patch.note_id(),
        channel: patch.channel.clone(),
        kind: view.kind,
        points: view.points,
        scalar_points: view.scalar_points,
        durations: view.durations,
        reasons,
        digest_short: digest_hex[..short_end].to_owned(),
        base_digest: patch.base_digest.clone(),
        local_ok,
        lowered_ok,
    }
}

fn model_error_issues(probe: &TrackPhonemeProbe) -> Vec<PinIssueView> {
    probe
        .model_errors
        .iter()
        .map(|message| PinIssueView {
            patch_id: None,
            note_id: None,
            channel: pin_channel::DURATION.to_owned(),
            kind: Some(PinKind::Duration),
            reason: PinIssueReason::ModelProbe(message.clone()),
        })
        .collect()
}

fn assemble_pin_report(
    track_id: &str,
    staged: Vec<StagedPin>,
    mut issues: Vec<PinIssueView>,
    track_passed: bool,
    kernel_probe_issues: usize,
) -> PinCheckReport {
    let mut pins = Vec::with_capacity(staged.len());
    for item in staged {
        let status = if item.local_ok {
            if item.lowered_ok {
                PinStatus::Effective
            } else {
                PinStatus::Paused
            }
        } else if item.reasons.iter().any(PinIssueReason::is_out_of_range) {
            PinStatus::Inapplicable
        } else {
            PinStatus::NeedsReview
        };

        for reason in &item.reasons {
            issues.push(PinIssueView {
                patch_id: Some(item.id.clone()),
                note_id: Some(item.note_id.clone()),
                channel: item.channel.clone(),
                kind: Some(item.kind),
                reason: reason.clone(),
            });
        }
        pins.push(PinView {
            id: item.id,
            note_id: item.note_id,
            channel: item.channel,
            kind: item.kind,
            status,
            points: item.points,
            scalar_points: item.scalar_points,
            durations: item.durations,
            reasons: item.reasons,
            base_digest: item.base_digest,
            digest_short: item.digest_short,
        });
    }
    PinCheckReport {
        track_id: track_id.to_owned(),
        track_passed,
        kernel_probe_issues,
        pins,
        issues,
        lowered_pitch_offsets: Vec::new(),
        lowered_score_pitch: Vec::new(),
        lowered_durations: Vec::new(),
        lowered_value_points: Vec::new(),
    }
}

fn append_lowered(report: &mut PinCheckReport, lowered: &LoweredPins) {
    for (note_id, payload) in lowered.pitch_offset() {
        if let LoweredPayload::PitchOffsets(values) = payload {
            report
                .lowered_pitch_offsets
                .push((note_id, offset_curve_points_view(&values)));
        }
    }
    for (note_id, payload) in lowered.pitch() {
        match payload {
            LoweredPayload::PitchPoints(values) => report
                .lowered_score_pitch
                .push((note_id, curve_points_view(&values))),
            LoweredPayload::PitchCurve(points) => {
                let values = points
                    .into_iter()
                    .map(|point| (point.tick, point.value))
                    .collect::<Vec<_>>();
                report
                    .lowered_score_pitch
                    .push((note_id, curve_points_view(&values)));
            }
            _ => {}
        }
    }
    for (note_id, payload) in lowered.duration() {
        if let LoweredPayload::PhonemeDuration(values) = payload {
            report.lowered_durations.push((
                note_id,
                values
                    .into_iter()
                    .map(|(index, duration)| {
                        (big_to_i64(&index).max(0) as u64, big_to_i64(&duration))
                    })
                    .collect(),
            ));
        }
    }
    for (channel, entries) in &lowered.buckets {
        let values: Vec<(String, Vec<(i64, Coord)>)> = entries
            .iter()
            .filter_map(|(note_id, payload)| match payload {
                LoweredPayload::ValuePoints(_, points) => Some((
                    note_id.clone(),
                    points
                        .iter()
                        .map(|(tick, value)| (big_to_i64(tick), value.clone()))
                        .collect(),
                )),
                _ => None,
            })
            .collect();
        if !values.is_empty() {
            report.lowered_value_points.push((channel.clone(), values));
        }
    }
}

fn seam_candidate_schema(
    track: &SvsTrack,
    track_seam: &TrackSeam,
    host: &PinHost<'_>,
) -> Result<SeamSchema, String> {
    host.seam_schema_for
        .and_then(|resolve| resolve(&track.id, track.extras.generation_graph))
        .ok_or_else(|| {
            format!(
                "轨道 {} 绑定接缝 {}@{}，但宿主无法按该快照的生成图引用解析到 SeamSchema",
                track.id, track_seam.schema_id, track_seam.schema_version
            )
        })
}

// 全局 schema/id/version 损坏阻断所有受管 channel；空槽名令按名定位歧义同样全局阻断。
// 其他槽/路由问题只阻断目标槽或所属 channel 匹配的 pin；MissingRequiredSlot 不阻断已有路由，只影响 track_passed。
fn seam_issue_related_to_channel(issue: &SeamIssue, channel: &str, target: &str) -> bool {
    match issue {
        SeamIssue::EmptyTrackSchemaId
        | SeamIssue::EmptySchemaId
        | SeamIssue::EmptySlotName
        | SeamIssue::SchemaIdMismatch { .. }
        | SeamIssue::SchemaVersionMismatch { .. } => true,
        SeamIssue::DuplicateSlot(name) | SeamIssue::SlotValueSchemaEmpty(name) => name == target,
        SeamIssue::EmptyChannelId => channel.is_empty(),
        SeamIssue::DuplicateChannel(c)
        | SeamIssue::ChannelValueSchemaEmpty(c)
        | SeamIssue::UnknownRouteChannel(c)
        | SeamIssue::DuplicateRouteChannel(c) => c == channel,
        SeamIssue::DuplicateRouteTarget(t) | SeamIssue::UnknownTargetSlot(t) => t == target,
        SeamIssue::ValueSchemaMismatch { channel: c, .. } => c == channel,
        SeamIssue::MissingRequiredSlot(_) => false,
    }
}

/// 单渠道接缝路由兼容性解析（只读纯函数）：内部运行一次 `seam::check_compatibility`。
/// `Ok(source)` 只表示该 channel 已声明、已接线且槽/路由契约兼容并给出来源命名空间；
/// 不代表该渠道下每笔 pin 都 `Effective`（逐 pin 有效性仍以 `PinCheckReport` 为准）。
pub fn resolve_seam_channel_source(
    track_seam: &TrackSeam,
    schema: &SeamSchema,
    channel: &str,
) -> Result<Option<String>, PinIssueReason> {
    let all_issues = seam::check_compatibility(track_seam, schema);
    seam_channel_source(track_seam, schema, &all_issues, channel)
}

fn seam_channel_source(
    track_seam: &TrackSeam,
    schema: &SeamSchema,
    all_issues: &[SeamIssue],
    channel: &str,
) -> Result<Option<String>, PinIssueReason> {
    if !track_seam.channels.iter().any(|decl| decl.id == channel) {
        return Err(PinIssueReason::SeamChannelUnrouted(channel.to_owned()));
    }
    let Some((_, target)) = track_seam.routes.iter().find(|(ch, _)| ch == channel) else {
        return Err(PinIssueReason::SeamChannelUnrouted(channel.to_owned()));
    };
    let related: Vec<SeamIssue> = all_issues
        .iter()
        .filter(|issue| seam_issue_related_to_channel(issue, channel, target))
        .cloned()
        .collect();
    if !related.is_empty() {
        return Err(PinIssueReason::SeamIncompatible(related));
    }
    seam::resolve_probe_source(track_seam, schema, channel)
        .map_err(|_| PinIssueReason::SeamChannelUnrouted(channel.to_owned()))
}

fn describe_seam_rejection(channel: &str, reason: &PinIssueReason) -> String {
    match reason {
        PinIssueReason::SeamChannelUnrouted(ch) => {
            format!("通道 {ch} 未在轨道接缝声明或接线，拒绝操作")
        }
        PinIssueReason::SeamIncompatible(issues) => {
            format!("通道 {channel} 接缝路由不兼容，拒绝操作: {issues:?}")
        }
        other => format!("通道 {channel} 接缝来源不可用: {other:?}"),
    }
}

struct SeamGroupContext {
    /// `Ok(None)` 表示来源键存在且值为显式无 digest；`Err` 携带未知的来源槽名。
    phonology: Result<Option<String>, String>,
    probe: TrackPhonemeProbe,
}

struct SeamSourceEnv<'a> {
    track_seam: &'a TrackSeam,
    schema: &'a SeamSchema,
    notes: &'a [parhelion::pin::PinNote],
    track_id: &'a str,
    graph_ref: Option<GenerationGraphRef>,
}

fn seam_group_for<'g>(
    groups: &'g mut BTreeMap<Option<String>, SeamGroupContext>,
    env: &SeamSourceEnv<'_>,
    source: &Option<String>,
    channel: &str,
    host: &PinHost<'_>,
) -> &'g SeamGroupContext {
    if !groups.contains_key(source) {
        let context = match source {
            None => SeamGroupContext {
                phonology: Ok(host.phonology_digest.map(str::to_owned)),
                probe: run_track_probe(env.track_id, env.notes, host),
            },
            Some(slot_source) => {
                let entry = host
                    .source_phonology
                    .and_then(|lookup| lookup(env.track_id, env.graph_ref, slot_source));
                let table: Vec<(String, Option<String>)> = match entry {
                    Some(digest) => vec![(slot_source.clone(), digest)],
                    None => Vec::new(),
                };
                let phonology = seam::resolve_phonology_digest(
                    env.track_seam,
                    env.schema,
                    channel,
                    host.phonology_digest,
                    &table,
                )
                .map_err(|error| match error {
                    SeamError::UnknownSource(name) => name,
                    other => format!("{other:?}"),
                });
                let probe = match phonology {
                    Ok(_) => match host.source_phonemes {
                        Some(probe_fn) => {
                            let views: Vec<crate::NoteView> =
                                env.notes.iter().map(note_view).collect();
                            probe_fn(env.track_id, env.graph_ref, slot_source, &views)
                        }
                        None => TrackPhonemeProbe::unsupported(format!(
                            "来源槽 {slot_source} 未配置音素 probe"
                        )),
                    },
                    Err(_) => TrackPhonemeProbe::default(),
                };
                SeamGroupContext { phonology, probe }
            }
        };
        groups.insert(source.clone(), context);
    }
    groups.get(source).expect("group inserted")
}

pub(crate) fn inspect_workspace_pins(
    workspace: &SvsWorkspace,
    track_id: &str,
    host: &PinHost<'_>,
    channels: &[SvsCurveSpec],
) -> Result<PinCheckReport, AppError> {
    let track = workspace
        .fetch_track(track_id)
        .map_err(|_| AppError::TrackNotFound {
            track_id: track_id.to_owned(),
        })?;
    if track.kind != parhelion::editing::track::TrackKind::Vocal {
        return Err(AppError::Rejected("只能检查声乐轨的手调".to_owned()));
    }
    if let Some(track_seam) = &track.extras.seam {
        return Ok(inspect_seam_pins(track, track_seam, host, channels));
    }
    Ok(inspect_default_pins(track, host, channels))
}

fn inspect_seam_pins(
    track: &SvsTrack,
    track_seam: &TrackSeam,
    host: &PinHost<'_>,
    channels: &[SvsCurveSpec],
) -> PinCheckReport {
    let track_id = &track.id;
    let digest: &BaseDigest<'_> = host.digest;
    let schema = match seam_candidate_schema(track, track_seam, host) {
        Ok(schema) => schema,
        Err(message) => {
            let reason = PinIssueReason::SeamSchemaUnavailable(message);
            let staged: Vec<StagedPin> = track
                .patches
                .iter()
                .map(|patch| make_staged(patch, vec![reason.clone()], false))
                .collect();
            return assemble_pin_report(track_id, staged, Vec::new(), false, 0);
        }
    };
    let all_issues = seam::check_compatibility(track_seam, &schema);

    let notes = track_notes(track);
    let env = SeamSourceEnv {
        track_seam,
        schema: &schema,
        notes: &notes,
        track_id,
        graph_ref: track.extras.generation_graph,
    };
    let mut groups: BTreeMap<Option<String>, SeamGroupContext> = BTreeMap::new();
    let mut group_all: BTreeMap<Option<String>, Vec<SvsPatch>> = BTreeMap::new();
    let mut group_admitted: BTreeMap<Option<String>, Vec<SvsPatch>> = BTreeMap::new();
    let mut staged = Vec::with_capacity(track.patches.len());

    for patch in &track.patches {
        let mut reasons = Vec::new();
        let mut source_for_group: Option<Option<String>> = None;
        if !patch.aligned_in(&track.space) {
            reasons.push(PinIssueReason::StaticAnchor);
        } else if !patch.semantics_implemented(&track.extras) {
            reasons.push(PinIssueReason::Unsupported);
        } else {
            match seam_channel_source(track_seam, &schema, &all_issues, &patch.channel) {
                Err(reason) => {
                    reasons.push(reason);
                }
                Ok(source) => {
                    let group = seam_group_for(&mut groups, &env, &source, &patch.channel, host);
                    match &group.phonology {
                        Err(unknown_source) => {
                            reasons.push(PinIssueReason::UnknownSeamSource(unknown_source.clone()));
                        }
                        Ok(ph_digest) => {
                            source_for_group = Some(source.clone());
                            group_all
                                .entry(source.clone())
                                .or_default()
                                .push(patch.clone());
                            if let Some(issue) = adjudicate_one_with_channels(
                                digest,
                                track_id,
                                &notes,
                                host.voicebank_digest,
                                ph_digest.as_deref(),
                                patch,
                                &track.extras,
                                channels,
                            ) {
                                reasons.push(reason_from_lifecycle(&issue.reason));
                            } else {
                                let ph = |note_id: &str| group.probe.by_note.get(note_id).cloned();
                                if let Err(error) = expressible_on_channel(
                                    &notes,
                                    &ph,
                                    &patch.channel,
                                    &patch.note_id(),
                                    &patch.payload,
                                    channels,
                                ) {
                                    if let Some(reason) =
                                        group.probe.failed_notes.get(&patch.note_id())
                                    {
                                        reasons.push(PinIssueReason::ModelProbe(reason.clone()));
                                    } else {
                                        reasons.push(reason_from_lifecycle(&error));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        let local_ok = reasons.is_empty();
        if local_ok && let Some(source) = &source_for_group {
            group_admitted
                .entry(source.clone())
                .or_default()
                .push(patch.clone());
        }
        staged.push(make_staged(patch, reasons, true));
    }

    let mut strict_passed = true;
    let mut kernel_probe_issues = 0;
    let mut prefix_issues = Vec::new();
    for (source, group) in &groups {
        let Ok(ph_digest) = &group.phonology else {
            strict_passed = false;
            continue;
        };
        let group_patches = group_all.get(source).cloned().unwrap_or_default();
        let strict = checked_probe_with_channels(
            digest,
            track_id,
            &notes,
            host.voicebank_digest,
            ph_digest.as_deref(),
            &group_patches,
            &ProbeInput {
                model_errors: group.probe.model_errors.clone(),
            },
            &track.space,
            &track.extras,
            channels,
        );
        match strict {
            CheckOutcome::Passed(_) => {}
            CheckOutcome::Failed(items) => {
                strict_passed = false;
                kernel_probe_issues += items.len();
            }
        }
        prefix_issues.extend(model_error_issues(&group.probe));
    }

    let mut lowered_by_group: BTreeMap<Option<String>, Option<LoweredPins>> = BTreeMap::new();
    for (source, admitted) in &group_admitted {
        let ph_digest = groups
            .get(source)
            .and_then(|group| group.phonology.as_ref().ok().cloned())
            .unwrap_or(None);
        let outcome = checked_probe_with_channels(
            digest,
            track_id,
            &notes,
            host.voicebank_digest,
            ph_digest.as_deref(),
            admitted,
            &ProbeInput::default(),
            &track.space,
            &track.extras,
            channels,
        );
        lowered_by_group.insert(
            source.clone(),
            match outcome {
                CheckOutcome::Passed(lowered) => Some(lowered),
                CheckOutcome::Failed(_) => None,
            },
        );
    }

    let mut admitted_ok_by_id: HashMap<String, bool> = HashMap::new();
    for (source, admitted) in &group_admitted {
        let ok = lowered_by_group
            .get(source)
            .and_then(Option::as_ref)
            .is_some();
        for patch in admitted {
            admitted_ok_by_id.insert(patch.pid(), ok);
        }
    }
    for item in &mut staged {
        if item.local_ok {
            item.lowered_ok = admitted_ok_by_id.get(&item.id).copied().unwrap_or(false);
        }
    }

    let track_passed =
        all_issues.is_empty() && strict_passed && staged.iter().all(|item| item.local_ok);
    let mut report = assemble_pin_report(
        track_id,
        staged,
        prefix_issues,
        track_passed,
        kernel_probe_issues,
    );
    for lowered in lowered_by_group.values().flatten() {
        append_lowered(&mut report, lowered);
    }
    report
}

fn inspect_default_pins(
    track: &SvsTrack,
    host: &PinHost<'_>,
    channels: &[SvsCurveSpec],
) -> PinCheckReport {
    let track_id = &track.id;
    let notes = track_notes(track);
    let probe = run_track_probe(track_id, &notes, host);
    let ph = |note_id: &str| probe.by_note.get(note_id).cloned();
    let digest: &BaseDigest<'_> = host.digest;

    let strict = checked_probe_track_with_channels(
        digest,
        track,
        host.voicebank_digest,
        host.phonology_digest,
        &ProbeInput {
            model_errors: probe.model_errors.clone(),
        },
        channels,
    );
    let strict_passed = matches!(strict, CheckOutcome::Passed(_));
    let kernel_probe_issues = match &strict {
        CheckOutcome::Failed(items) => items.len(),
        CheckOutcome::Passed(_) => 0,
    };

    // 逐 pin 裁决遵循内核 project_patch / pin_binding 与 inspect_aligned 的优先级：
    // 底料不匹配先报 Changed（NeedsRebind）；底料匹配后才查 expressible（NB02 Inapplicable）。
    // 某一笔冲突不会把另一笔前提未变的手调一并判死，但准入子集必须经过内核 checked_probe 才 lowering。
    let mut staged = Vec::with_capacity(track.patches.len());
    let mut admitted_patches = Vec::new();
    for patch in &track.patches {
        let mut reasons = Vec::new();
        if !patch.aligned_in(&track.space) {
            reasons.push(PinIssueReason::StaticAnchor);
        } else if !patch.semantics_implemented(&track.extras) {
            reasons.push(PinIssueReason::Unsupported);
        } else if let Some(issue) = adjudicate_one_with_channels(
            digest,
            track_id,
            &notes,
            host.voicebank_digest,
            host.phonology_digest,
            patch,
            &track.extras,
            channels,
        ) {
            reasons.push(reason_from_lifecycle(&issue.reason));
        } else if let Err(error) = expressible_on_channel(
            &notes,
            &ph,
            &patch.channel,
            &patch.note_id(),
            &patch.payload,
            channels,
        ) {
            if let Some(reason) = probe.failed_notes.get(&patch.note_id()) {
                reasons.push(PinIssueReason::ModelProbe(reason.clone()));
            } else {
                reasons.push(reason_from_lifecycle(&error));
            }
        }

        let local_ok = reasons.is_empty();
        if local_ok {
            admitted_patches.push(patch.clone());
        }
        staged.push(make_staged(patch, reasons, true));
    }

    let admitted_lowered = if admitted_patches.is_empty() {
        Some(parhelion::pin_lifecycle::LoweredPins::default())
    } else {
        match checked_probe_with_channels(
            digest,
            track_id,
            &notes,
            host.voicebank_digest,
            host.phonology_digest,
            &admitted_patches,
            &ProbeInput::default(),
            &track.space,
            &track.extras,
            channels,
        ) {
            CheckOutcome::Passed(lowered) => Some(lowered),
            CheckOutcome::Failed(_) => None,
        }
    };

    let lowered_ok = admitted_lowered.is_some();
    for item in &mut staged {
        item.lowered_ok = lowered_ok;
    }
    let track_passed = strict_passed && staged.iter().all(|item| item.local_ok);
    let prefix_issues = model_error_issues(&probe);
    let mut report = assemble_pin_report(
        track_id,
        staged,
        prefix_issues,
        track_passed,
        kernel_probe_issues,
    );
    if let Some(lowered) = &admitted_lowered {
        append_lowered(&mut report, lowered);
    }
    report
}

fn project_repatch_plan(
    track: &SvsTrack,
    plan: &RepatchPlan,
    new_id_by_old: &[(String, String)],
) -> RepatchPreview {
    let mut items = Vec::with_capacity(plan.results.len());
    let mut applicable_count = 0;
    let mut degraded_count = 0;
    for result in &plan.results {
        let Some(old_patch) = find_alive_patch(&track.patches, &result.patch_id) else {
            continue;
        };
        let original_view = pin_kind_and_payload(old_patch);
        let kind = original_view.kind;
        let original_points = original_view.points;
        let original_durations = original_view.durations;
        let new_id = new_id_by_old
            .iter()
            .find(|(old, _)| old == &result.patch_id)
            .map(|(_, new_id)| new_id.clone());
        match &result.status {
            RepatchItemStatus::Repatched(redirected) => {
                applicable_count += 1;
                let attached = new_id
                    .as_deref()
                    .and_then(|id| find_alive_patch(&plan.attaches, id))
                    .map(pin_kind_and_payload);
                let after_points = attached
                    .as_ref()
                    .map(|view| view.points.clone())
                    .unwrap_or_else(|| original_points.clone());
                let after_durations = attached
                    .as_ref()
                    .map(|view| view.durations.clone())
                    .unwrap_or_else(|| original_durations.clone());
                items.push(RepatchItemView {
                    old_patch_id: result.patch_id.clone(),
                    new_patch_id: new_id,
                    note_id: old_patch.note_id(),
                    kind,
                    action: if *redirected {
                        RepatchAction::Redirect
                    } else {
                        RepatchAction::Keep
                    },
                    reason: None,
                    points: after_points,
                    duration_before: original_durations.into_iter().next(),
                    duration_after: after_durations.into_iter().next(),
                });
            }
            RepatchItemStatus::Degraded(reason) => {
                degraded_count += 1;
                items.push(RepatchItemView {
                    old_patch_id: result.patch_id.clone(),
                    new_patch_id: None,
                    note_id: old_patch.note_id(),
                    kind,
                    action: RepatchAction::Degrade,
                    reason: Some(reason_from_lifecycle(reason)),
                    points: original_points,
                    duration_before: original_durations.into_iter().next(),
                    duration_after: None,
                });
            }
        }
    }
    let would_commit = !(plan.discards.is_empty() && plan.attaches.is_empty());
    RepatchPreview {
        items,
        applicable_count,
        degraded_count,
        would_commit,
    }
}

fn repatch_targets(
    track: &SvsTrack,
    workspace: &SvsWorkspace,
    old_ids: &[String],
    host: &PinHost<'_>,
) -> Result<Vec<(String, String)>, AppError> {
    let mut seen = HashSet::new();
    for old_id in old_ids {
        if !seen.insert(old_id.as_str()) {
            return Err(AppError::Rejected("重适配列表包含重复手调".to_owned()));
        }
        if find_alive_patch(&track.patches, old_id).is_none() {
            return Err(AppError::Pin(LifecycleError::PatchNotAlive(old_id.clone())));
        }
    }
    Ok(old_ids
        .iter()
        .enumerate()
        .map(|(index, old_id)| {
            (
                old_id.clone(),
                (host.mint_id)(workspace.next_patch_seq, index as u64),
            )
        })
        .collect())
}

impl SvsSession {
    /// 只读检查一条声乐轨的手调与严格 lowering 投影；不修改工程或 History。
    pub fn inspect_pins(
        &self,
        track_id: &str,
        host: &PinHost<'_>,
    ) -> Result<PinCheckReport, AppError> {
        inspect_workspace_pins(&self.history.present, track_id, host, &self.curve_channels)
    }

    /// 只读检查某个历史节点上的手调（时光机 A/B 试听旧版本时使用），不移动当前游标。
    pub fn inspect_pins_at(
        &self,
        pin: HistoryPin,
        track_id: &str,
        host: &PinHost<'_>,
    ) -> Result<PinCheckReport, AppError> {
        if !self.history.nodes.iter().any(|(id, _)| *id == pin.value()) {
            return Err(AppError::Rejected("历史节点不存在".to_owned()));
        }
        let workspace = self
            .history
            .state_at(
                pin.value(),
                parhelion::editing::command::execute_replay_default,
            )
            .map_err(crate::map_history_error)?;
        inspect_workspace_pins(&workspace, track_id, host, &self.curve_channels)
    }

    /// 原子新增或替换多笔手调：同一批只落一条 History 边。
    ///
    /// 同音符同通道已有存活手调时用新 payload 与当前底料替换（旧载体进坟场、ID 不复用）；
    /// 内容与底料均未变化时不落边。
    pub fn upsert_pins(
        &mut self,
        expected: HistoryPin,
        upserts: Vec<PinUpsert>,
        host: &PinHost<'_>,
    ) -> Result<EditOutcome, AppError> {
        self.ensure_current(expected)?;
        if upserts.is_empty() {
            return Ok(EditOutcome {
                history_pin: expected,
                changed: false,
            });
        }
        let mut slots = HashSet::new();
        let mut discards = Vec::new();
        let mut attaches = Vec::new();
        let mut seam_schemas: HashMap<String, (SeamSchema, Vec<SeamIssue>)> = HashMap::new();
        let mut seam_caches: HashMap<String, BTreeMap<Option<String>, SeamGroupContext>> =
            HashMap::new();

        for item in &upserts {
            if item.base_digest.is_some() {
                return Err(AppError::Rejected(
                    "运行时编辑不能自带底料摘要；请使用常规挂载或重适配".to_owned(),
                ));
            }
            let track = self.vocal_track(&item.track_id)?;
            let notes = track_notes(track);
            if find_note(&notes, &item.note_id).is_none() {
                return Err(AppError::NoteNotFound {
                    track_id: item.track_id.clone(),
                    note_id: item.note_id.clone(),
                });
            }
            let (channel, payload) =
                draft_payload(&item.draft, &item.track_id, &notes, &item.note_id)?;
            if !slots.insert((item.track_id.clone(), item.note_id.clone(), channel.clone())) {
                return Err(AppError::Rejected(
                    "同一音符同一手调通道在一批中只能出现一次".to_owned(),
                ));
            }
            let mut seam_ph: Option<Option<String>> = None;
            let mut default_probe: Option<TrackPhonemeProbe> = None;
            let group_probe: Option<&TrackPhonemeProbe> = if let Some(track_seam) =
                &track.extras.seam
            {
                let (schema, all_issues) = if let Some(cached) = seam_schemas.get(&item.track_id) {
                    cached
                } else {
                    let schema = seam_candidate_schema(track, track_seam, host)
                        .map_err(AppError::Rejected)?;
                    let issues = seam::check_compatibility(track_seam, &schema);
                    seam_schemas
                        .entry(item.track_id.clone())
                        .or_insert((schema, issues))
                };
                let source = seam_channel_source(track_seam, schema, all_issues, &channel)
                    .map_err(|reason| {
                        AppError::Rejected(describe_seam_rejection(&channel, &reason))
                    })?;
                let cache = seam_caches.entry(item.track_id.clone()).or_default();
                let env = SeamSourceEnv {
                    track_seam,
                    schema,
                    notes: &notes,
                    track_id: &item.track_id,
                    graph_ref: track.extras.generation_graph,
                };
                let group = seam_group_for(cache, &env, &source, &channel, host);
                seam_ph = Some(group.phonology.clone().map_err(|unknown| {
                    AppError::Rejected(format!(
                        "接缝来源槽 {unknown} 不在宿主 phonology 来源表中，拒绝挂载"
                    ))
                })?);
                Some(&group.probe)
            } else {
                default_probe = Some(run_track_probe(&item.track_id, &notes, host));
                None
            };
            let probe = group_probe
                .or(default_probe.as_ref())
                .expect("probe resolved for every path");
            let effective_ph = seam_ph.unwrap_or_else(|| host.phonology_digest.map(str::to_owned));
            let ph = |note_id: &str| probe.by_note.get(note_id).cloned();
            if let Err(error) = expressible_on_channel(
                &notes,
                &ph,
                &channel,
                &item.note_id,
                &payload,
                &self.curve_channels,
            ) {
                if let Some(reason) = probe.failed_notes.get(&item.note_id) {
                    return Err(AppError::Rejected(reason.clone()));
                }
                return Err(map_lifecycle_error(error));
            }
            let descriptor =
                describe_payload_with_channels(&channel, &payload, &self.curve_channels)
                    .map_err(map_lifecycle_error)?;
            let base = derive_base(
                &item.track_id,
                &notes,
                host.voicebank_digest,
                effective_ph.as_deref(),
                &item.note_id,
                &descriptor,
            )
            .map_err(map_lifecycle_error)?;
            let base_digest = (host.digest)(&base);

            let existing = track.patches.iter().find(|patch| {
                patch.note_id() == item.note_id
                    && patch.pin_channel().as_deref() == Some(channel.as_str())
            });
            if let Some(old) = existing {
                let digest_current = adjudicate_one_with_channels(
                    host.digest,
                    &item.track_id,
                    &notes,
                    host.voicebank_digest,
                    effective_ph.as_deref(),
                    old,
                    &track.extras,
                    &self.curve_channels,
                )
                .is_none();
                if old.payload == payload && digest_current {
                    continue;
                }
                discards.push((item.track_id.clone(), old.pid(), "upsert_pin".to_owned()));
            }
            let seq = self.history.present.next_patch_seq + attaches.len() as u64;
            let patch_id = (host.mint_id)(seq, attaches.len() as u64);
            attaches.push(mk_svs_patch(
                &patch_id,
                &item.track_id,
                &item.note_id,
                channel,
                &base_digest,
                payload,
                track.space.version,
            ));
        }

        if discards.is_empty() && attaches.is_empty() {
            return Ok(EditOutcome {
                history_pin: expected,
                changed: false,
            });
        }

        let command = if discards.is_empty() {
            SvsCommand::AttachPatches {
                patches: attaches,
                label: "mount_pins".to_owned(),
            }
        } else {
            SvsCommand::RepatchPatches {
                discards,
                patches: attaches,
                label: "upsert_pins".to_owned(),
            }
        };
        self.submit(expected, command, "upsert_pins")
    }

    pub fn upsert_pin(
        &mut self,
        expected: HistoryPin,
        track_id: &str,
        note_id: &str,
        draft: PinDraft,
        host: &PinHost<'_>,
    ) -> Result<EditOutcome, AppError> {
        self.upsert_pins(
            expected,
            vec![PinUpsert::new(track_id, note_id, draft)],
            host,
        )
    }

    /// 显式卸载多笔手调；旧 pin 进入坟场，可一次撤销恢复。
    pub fn discard_pins(
        &mut self,
        expected: HistoryPin,
        track_id: &str,
        patch_ids: &[String],
        label: &str,
    ) -> Result<EditOutcome, AppError> {
        self.ensure_current(expected)?;
        self.vocal_track(track_id)?;
        if patch_ids.is_empty() {
            return Ok(EditOutcome {
                history_pin: expected,
                changed: false,
            });
        }
        let entries = patch_ids
            .iter()
            .map(|id| (track_id.to_owned(), id.clone(), "discard_pin".to_owned()))
            .collect();
        self.submit(
            expected,
            SvsCommand::DiscardPatches {
                entries,
                label: label.to_owned(),
            },
            label,
        )
    }

    /// 只读预演所选旧手调的重适配方案；返回结果中包含 Degraded 与全降级零边信息。
    pub fn preview_repatch(
        &self,
        expected: HistoryPin,
        track_id: &str,
        selected_old_ids: &[String],
        host: &PinHost<'_>,
    ) -> Result<RepatchPreview, AppError> {
        self.ensure_current(expected)?;
        let track = self.vocal_track(track_id)?;
        let targets = repatch_targets(track, &self.history.present, selected_old_ids, host)?;
        let plan = self.prepare_repatch_plan(track, track_id, &targets, host)?;
        Ok(project_repatch_plan(track, &plan, &targets))
    }

    /// 提交所选子集的重适配。内核保证多条成功项共用一条 `RepatchPatches` 边；
    /// 全降级时不改工程、不推游标、不新增历史节点。
    pub fn apply_repatch(
        &mut self,
        expected: HistoryPin,
        track_id: &str,
        selected_old_ids: &[String],
        host: &PinHost<'_>,
    ) -> Result<RepatchOutcome, AppError> {
        self.ensure_current(expected)?;
        let track = self.vocal_track(track_id)?;
        let targets = repatch_targets(track, &self.history.present, selected_old_ids, host)?;
        if targets.is_empty() {
            return Ok(RepatchOutcome {
                edit: EditOutcome {
                    history_pin: expected,
                    changed: false,
                },
                preview: RepatchPreview {
                    items: Vec::new(),
                    applicable_count: 0,
                    degraded_count: 0,
                    would_commit: false,
                },
            });
        }
        let plan = self.prepare_repatch_plan(track, track_id, &targets, host)?;
        let preview = project_repatch_plan(track, &plan, &targets);
        if plan.discards.is_empty() && plan.attaches.is_empty() {
            return Ok(RepatchOutcome {
                edit: EditOutcome {
                    history_pin: expected,
                    changed: false,
                },
                preview,
            });
        }
        let command = SvsCommand::RepatchPatches {
            discards: plan
                .discards
                .iter()
                .map(|patch_id| (track_id.to_owned(), patch_id.clone(), "repatch".to_owned()))
                .collect(),
            patches: plan.attaches.clone(),
            label: "Repatch".to_owned(),
        };
        let edit = self.submit(expected, command, "repatch")?;
        Ok(RepatchOutcome { edit, preview })
    }

    fn prepare_repatch_plan(
        &self,
        track: &SvsTrack,
        track_id: &str,
        targets: &[(String, String)],
        host: &PinHost<'_>,
    ) -> Result<RepatchPlan, AppError> {
        if let Some(track_seam) = &track.extras.seam {
            let schema =
                seam_candidate_schema(track, track_seam, host).map_err(AppError::Rejected)?;
            let all_issues = seam::check_compatibility(track_seam, &schema);
            let notes = track_notes(track);
            let mut groups: BTreeMap<Option<String>, SeamGroupContext> = BTreeMap::new();
            let mut plan = RepatchPlan::default();
            for (old_id, new_id) in targets {
                let patch = find_alive_patch(&track.patches, old_id)
                    .ok_or_else(|| AppError::Pin(LifecycleError::PatchNotAlive(old_id.clone())))?;
                let source = seam_channel_source(track_seam, &schema, &all_issues, &patch.channel)
                    .map_err(|reason| {
                        AppError::Rejected(describe_seam_rejection(&patch.channel, &reason))
                    })?;
                let env = SeamSourceEnv {
                    track_seam,
                    schema: &schema,
                    notes: &notes,
                    track_id,
                    graph_ref: track.extras.generation_graph,
                };
                let group = seam_group_for(&mut groups, &env, &source, &patch.channel, host);
                let ph_digest = group.phonology.clone().map_err(|unknown| {
                    AppError::Rejected(format!(
                        "重适配来源槽 {unknown} 不在宿主 phonology 来源表中，拒绝重签"
                    ))
                })?;
                let ph = |note_id: &str| group.probe.by_note.get(note_id).cloned();
                match plan_repatch_one_by_channel(
                    host.digest,
                    track_id,
                    &notes,
                    host.voicebank_digest,
                    ph_digest.as_deref(),
                    &ph,
                    patch,
                    new_id,
                    &track.extras,
                    &self.curve_channels,
                ) {
                    Ok((replacement, redirected)) => {
                        plan.discards.push(patch.pid());
                        plan.attaches.push(replacement);
                        plan.results.push(RepatchItemResult {
                            patch_id: patch.pid(),
                            status: RepatchItemStatus::Repatched(redirected),
                        });
                    }
                    Err(reason) => plan.results.push(RepatchItemResult {
                        patch_id: patch.pid(),
                        status: RepatchItemStatus::Degraded(reason),
                    }),
                }
            }
            return Ok(plan);
        }
        let notes = track_notes(track);
        let probe = run_track_probe(track_id, &notes, host);
        let ph = |note_id: &str| probe.by_note.get(note_id).cloned();
        prepare_repatch_by_channel(
            host.digest,
            &self.history,
            track_id,
            host.voicebank_digest,
            host.phonology_digest,
            &ph,
            targets,
            self.history.cursor,
            &self.curve_channels,
        )
        .map_err(map_lifecycle_error)
    }

    /// 以旧 payload 调整越界点为新字长内方案并重签（显式新编辑，可撤销）。
    ///
    /// 只用于用户在界面上确认「按新字长比例重排」之后；内核不会自动执行它。
    pub fn rescale_pitch_pin_into_note(
        &mut self,
        expected: HistoryPin,
        track_id: &str,
        patch_id: &str,
        host: &PinHost<'_>,
    ) -> Result<EditOutcome, AppError> {
        let ids = [patch_id.to_owned()];
        self.rescale_pitch_pins_into_notes(expected, track_id, &ids, host)
    }

    /// 多笔内置 `pitch_offset` 手调一次按比例收进各自字长：全部草稿先算完，再一次 `upsert_pins` 提交，
    /// 无论多少笔都只落一条 History 边；自定义曲线或其他通道手调一律拒绝，任一笔非法则整批不改。
    pub fn rescale_pitch_pins_into_notes(
        &mut self,
        expected: HistoryPin,
        track_id: &str,
        patch_ids: &[String],
        host: &PinHost<'_>,
    ) -> Result<EditOutcome, AppError> {
        self.ensure_current(expected)?;
        if patch_ids.is_empty() {
            return Ok(EditOutcome {
                history_pin: expected,
                changed: false,
            });
        }
        let upserts = patch_ids
            .iter()
            .map(|id| self.rescaled_pitch_upsert(track_id, id, host))
            .collect::<Result<Vec<_>, _>>()?;
        self.upsert_pins(expected, upserts, host)
    }

    fn rescaled_pitch_upsert(
        &self,
        track_id: &str,
        patch_id: &str,
        _host: &PinHost<'_>,
    ) -> Result<PinUpsert, AppError> {
        let track = self.vocal_track(track_id)?;
        let old = find_alive_patch(&track.patches, patch_id)
            .ok_or_else(|| AppError::Pin(LifecycleError::PatchNotAlive(patch_id.to_owned())))?;
        if old.channel != pin_channel::PITCH_OFFSET {
            return Err(AppError::Rejected(
                "只有音高偏移通道支持按比例收进音符时长".to_owned(),
            ));
        }
        let old_points = match &old.payload {
            PinPayload::PitchOffsetV2(values) => points_view(values),
            _ => {
                return Err(AppError::Rejected(
                    "只有音高偏移通道支持按比例收进音符时长".to_owned(),
                ));
            }
        };
        if old_points.is_empty() {
            return Err(AppError::Rejected("手调没有可重排的点".to_owned()));
        }
        let notes = track_notes(track);
        let note = find_note(&notes, &old.note_id()).ok_or_else(|| AppError::NoteNotFound {
            track_id: track_id.to_owned(),
            note_id: old.note_id(),
        })?;
        let span = note.end_tick - note.start_tick;
        // 把原字内最大偏移归一到新字长内：保持相对形状，最后一个点严格小于 span。
        let max_old = old_points
            .iter()
            .map(|point| point.offset_tick.max(0) as u64)
            .max()
            .unwrap_or(0)
            .max(1);
        let mut rescaled = Vec::with_capacity(old_points.len());
        for point in &old_points {
            let offset = (point.offset_tick.max(0) as u64)
                .saturating_mul(span)
                .saturating_div(max_old)
                .min(span.saturating_sub(1));
            rescaled.push(LocalPoint {
                offset_tick: offset as i64,
                value: point.value.clone(),
            });
        }
        rescaled.sort_by_key(|point| point.offset_tick);
        rescaled.dedup_by_key(|point| point.offset_tick);
        Ok(PinUpsert::new(
            track_id,
            old.note_id(),
            PinDraft::PitchOffset(rescaled),
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::{NewNote, NoteRetime};
    use parhelion::{
        pin::{Descriptor, base_schema, carrier},
        pin_lifecycle::{
            ProjectionFailure, SCORE_REGION_ANCHOR_KEY, SvsCurveSpec, assoc_put,
            check_pitch_offsets, default_base_providers, derive_base_with, resolve_spec,
        },
    };

    fn scalar_curve_spec(channel: &str) -> SvsCurveSpec {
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
                            let note = parhelion::pin_lifecycle::find_note(&ctx.notes, note_id)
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

    fn test_host<'a>(
        digest: &'a dyn Fn(&PinBase) -> String,
        phonemes: &'a (dyn Fn(&NoteContent) -> Option<Vec<String>> + Send + Sync),
        mint: &'a dyn Fn(u64, u64) -> String,
    ) -> PinHost<'a> {
        let wrapped: TrackPhonemeProbeFn<'a> = Arc::new(move |_, notes| {
            let mut out = TrackPhonemeProbe::default();
            for note in notes {
                if let Some(seq) = phonemes(&note.content) {
                    out.by_note.insert(note.id.clone(), seq);
                }
            }
            out
        });
        PinHost {
            digest,
            voicebank_digest: None,
            phonology_digest: None,
            phonemes: wrapped,
            seam_schema_for: None,
            source_phonology: None,
            source_phonemes: None,
            mint_id: mint,
        }
    }

    fn curve_session(extra_specs: Vec<SvsCurveSpec>) -> SvsSession {
        let mut session = SvsSession::new("curve-ws", "lead", 480).unwrap();
        session
            .insert_note(
                session.history_pin(),
                "lead",
                NewNote::new("n1", 0, 480, 60),
            )
            .unwrap();
        session
            .set_curve_channels(SvsSession::with_custom_curve_channels(extra_specs))
            .unwrap();
        session
    }

    fn scalar_points(values: &[(i64, i64, i64)]) -> Vec<(i64, Coord)> {
        values
            .iter()
            .map(|(tick, num, den)| (*tick, Coord::new(BigInt::from(*num), BigInt::from(*den))))
            .collect()
    }

    #[test]
    fn lowered_custom_buckets_do_not_mix_into_default_channels() {
        let lowered = parhelion::pin_lifecycle::LoweredPins {
            buckets: vec![
                (
                    "energy".to_owned(),
                    vec![(
                        "n1".to_owned(),
                        LoweredPayload::ValuePoints(
                            "energy".to_owned(),
                            vec![(
                                BigInt::from(0),
                                Coord::new(BigInt::from(1), BigInt::from(2)),
                            )],
                        ),
                    )],
                ),
                (
                    pin_channel::PITCH.to_owned(),
                    vec![(
                        "n2".to_owned(),
                        LoweredPayload::PitchPoints(vec![(
                            BigInt::from(0),
                            Pitch::Midi(Coord::new(BigInt::from(60), BigInt::from(1))),
                        )]),
                    )],
                ),
            ],
        };

        let custom = lowered.for_channel("energy");
        assert_eq!(custom.len(), 1);
        assert!(matches!(custom[0].1, LoweredPayload::ValuePoints(..)));

        let pitch = lowered.pitch();
        assert_eq!(pitch.len(), 1);
        assert_eq!(pitch[0].0, "n2");
        assert!(lowered.pitch_offset().is_empty());
        assert!(lowered.duration().is_empty());
    }

    #[test]
    fn value_points_payload_is_ignored_by_default_score_pitch_projection() {
        let payload = LoweredPayload::ValuePoints("energy".to_owned(), Vec::new());
        let projected = match payload {
            LoweredPayload::PitchPoints(values) => Some(curve_points_view(&values)),
            LoweredPayload::PitchCurve(_) => Some(Vec::new()),
            _ => None,
        };
        assert!(projected.is_none());
    }

    #[test]
    fn custom_curve_coexists_with_builtin_pitch_offset_and_roundtrips() {
        let digest = |base: &PinBase| format!("digest-{:?}", base);
        let phonemes = |_: &NoteContent| Some(vec!["a".to_owned()]);
        let mint = |seq: u64, idx: u64| format!("p-{seq}-{idx}");
        let mut session = curve_session(vec![scalar_curve_spec("demo/detune")]);
        let host = test_host(&digest, &phonemes, &mint);

        let custom_values = scalar_points(&[(0, 1, 4), (120, -3, 8), (479, 1, 2)]);
        let before_pin = session.history_pin();
        let before_nodes = session.history_nodes().len();
        let outcome = session
            .upsert_pins(
                before_pin,
                vec![
                    PinUpsert::new(
                        "lead",
                        "n1",
                        PinDraft::Curve {
                            channel: "demo/detune".to_owned(),
                            points: custom_values.clone(),
                        },
                    ),
                    PinUpsert::new(
                        "lead",
                        "n1",
                        PinDraft::PitchOffset(vec![LocalPoint::from_offset_milli(10, 500)]),
                    ),
                ],
                &host,
            )
            .unwrap();
        assert!(outcome.changed);
        assert_eq!(outcome.history_pin.value(), before_pin.value() + 1);
        assert_eq!(session.history_nodes().len(), before_nodes + 1);

        let report = session.inspect_pins("lead", &host).unwrap();
        assert!(report.track_passed);
        assert_eq!(report.pins.len(), 2);
        let custom = report
            .pins
            .iter()
            .find(|pin| pin.channel == "demo/detune")
            .expect("custom pin present");
        assert_eq!(custom.status, PinStatus::Effective);
        assert_eq!(custom.kind, PinKind::PitchOffset);
        assert!(custom.points.is_empty());
        assert_eq!(custom.scalar_points, custom_values);
        let builtin = report
            .pins
            .iter()
            .find(|pin| pin.channel == pin_channel::PITCH_OFFSET)
            .expect("builtin pitch_offset pin present");
        assert_eq!(builtin.status, PinStatus::Effective);
        assert_eq!(builtin.points.len(), 1);
        assert!(builtin.scalar_points.is_empty());

        let n1_start = session.snapshot().note("lead", "n1").unwrap().start_tick as i64;
        let expected_lowered: Vec<(i64, Coord)> = custom_values
            .iter()
            .map(|(off, v)| (n1_start + *off, v.clone()))
            .collect();
        let lowered_custom = report.lowered_curve("demo/detune");
        assert_eq!(lowered_custom.len(), 1);
        assert_eq!(lowered_custom[0].0, "n1");
        assert_eq!(lowered_custom[0].1, expected_lowered);
        assert_eq!(report.lowered_pitch_offsets.len(), 1);
        assert_eq!(report.lowered_pitch_offsets[0].0, "n1");
        assert!(report.lowered_curve(pin_channel::PITCH_OFFSET).is_empty());

        let custom_id = custom.id.clone();
        let builtin_id = builtin.id.clone();
        session.undo(session.history_pin()).unwrap();
        assert!(session.inspect_pins("lead", &host).unwrap().pins.is_empty());
        session.redo(session.history_pin()).unwrap();
        assert_eq!(session.inspect_pins("lead", &host).unwrap(), report);

        let archive = session.archive();
        let mut restored = SvsSession::from_archive_with_channels(
            archive.clone(),
            SvsSession::with_custom_curve_channels(vec![scalar_curve_spec("demo/detune")]),
        )
        .unwrap();
        assert_eq!(restored, session);
        assert_eq!(restored.curve_channels().len(), 4);
        assert_eq!(
            restored.curve_channels()[0].id,
            "demo/detune".to_owned(),
            "custom channel registry order preserved"
        );
        assert_eq!(restored.inspect_pins("lead", &host).unwrap(), report);

        let mut via_setter = SvsSession::from_archive(archive).unwrap();
        assert_eq!(via_setter.curve_channels().len(), 3);
        via_setter
            .set_curve_channels(SvsSession::with_custom_curve_channels(vec![
                scalar_curve_spec("demo/detune"),
            ]))
            .unwrap();
        assert_eq!(via_setter.inspect_pins("lead", &host).unwrap(), report);
        assert_eq!(restored.curve_channels()[3].id, pin_channel::DURATION);

        let state_before = restored.snapshot();
        let pin_before = restored.history_pin();
        let err = restored
            .rescale_pitch_pins_into_notes(
                restored.history_pin(),
                "lead",
                std::slice::from_ref(&custom_id),
                &host,
            )
            .unwrap_err();
        assert_eq!(
            err,
            AppError::Rejected("只有音高偏移通道支持按比例收进音符时长".to_owned())
        );
        assert_eq!(restored.history_pin(), pin_before);
        assert_eq!(restored.snapshot(), state_before);

        restored
            .rescale_pitch_pins_into_notes(
                restored.history_pin(),
                "lead",
                &[custom_id, builtin_id.clone()],
                &host,
            )
            .unwrap_err();
        assert_eq!(restored.snapshot(), state_before);

        restored
            .rescale_pitch_pin_into_note(restored.history_pin(), "lead", &builtin_id, &host)
            .unwrap();
        let after_builtin_rescale = restored.inspect_pins("lead", &host).unwrap();
        assert_eq!(
            after_builtin_rescale
                .pins
                .iter()
                .find(|pin| pin.channel == "demo/detune")
                .map(|pin| &pin.scalar_points),
            Some(&custom_values)
        );
    }

    #[test]
    fn out_of_range_custom_curve_is_inapplicable_without_blocking_builtin() {
        let digest = |base: &PinBase| format!("digest-{:?}", base);
        let phonemes = |_: &NoteContent| Some(vec!["a".to_owned()]);
        let mint = |seq: u64, idx: u64| format!("p-{seq}-{idx}");
        let mut session = curve_session(vec![scalar_curve_spec("demo/detune")]);
        let host = test_host(&digest, &phonemes, &mint);

        session
            .upsert_pins(
                session.history_pin(),
                vec![
                    PinUpsert::new(
                        "lead",
                        "n1",
                        PinDraft::Curve {
                            channel: "demo/detune".to_owned(),
                            points: scalar_points(&[(10, 1, 2), (300, -1, 3)]),
                        },
                    ),
                    PinUpsert::new(
                        "lead",
                        "n1",
                        PinDraft::PitchOffset(vec![LocalPoint::from_offset_milli(20, 300)]),
                    ),
                ],
                &host,
            )
            .unwrap();
        assert!(session.inspect_pins("lead", &host).unwrap().track_passed);

        session
            .retime_notes(
                session.history_pin(),
                vec![NoteRetime::new("lead", "n1", 0, 240, 60)],
            )
            .unwrap();
        let report = session.inspect_pins("lead", &host).unwrap();
        let custom = report
            .pins
            .iter()
            .find(|pin| pin.channel == "demo/detune")
            .unwrap();
        assert_eq!(custom.status, PinStatus::Inapplicable);
        assert_eq!(
            custom.reasons,
            vec![PinIssueReason::PitchOutOfRange {
                offset_tick: 300,
                span_tick: 240
            }]
        );
        let builtin = report
            .pins
            .iter()
            .find(|pin| pin.channel == pin_channel::PITCH_OFFSET)
            .unwrap();
        assert_eq!(builtin.status, PinStatus::Effective);
        assert!(
            report
                .issues
                .iter()
                .all(|issue| issue.channel == "demo/detune")
        );
        assert!(report.lowered_curve("demo/detune").is_empty());
        assert_eq!(report.lowered_pitch_offsets.len(), 1);

        let before = session.snapshot();
        assert!(matches!(
            session.rescale_pitch_pins_into_notes(
                session.history_pin(),
                "lead",
                std::slice::from_ref(&custom.id),
                &host,
            ),
            Err(AppError::Rejected(_))
        ));
        assert_eq!(session.snapshot(), before);
    }

    #[test]
    fn two_custom_channels_sharing_payload_do_not_cross_talk_or_duplicate_channel() {
        let digest = |base: &PinBase| format!("digest-{:?}", base);
        let phonemes = |_: &NoteContent| Some(vec!["a".to_owned()]);
        let mint = |seq: u64, idx: u64| format!("p-{seq}-{idx}");
        let mut session = curve_session(vec![
            scalar_curve_spec("demo/detune"),
            scalar_curve_spec("demo/vibrato"),
        ]);
        assert_eq!(session.curve_channels().len(), 5);
        let host = test_host(&digest, &phonemes, &mint);

        let detune_values = scalar_points(&[(0, -1, 5), (100, 2, 5)]);
        let vibrato_values = scalar_points(&[(40, 1, 7), (200, 3, 7)]);
        session
            .upsert_pins(
                session.history_pin(),
                vec![
                    PinUpsert::new(
                        "lead",
                        "n1",
                        PinDraft::Curve {
                            channel: "demo/detune".to_owned(),
                            points: detune_values.clone(),
                        },
                    ),
                    PinUpsert::new(
                        "lead",
                        "n1",
                        PinDraft::Curve {
                            channel: "demo/vibrato".to_owned(),
                            points: vibrato_values.clone(),
                        },
                    ),
                ],
                &host,
            )
            .unwrap();

        let report = session.inspect_pins("lead", &host).unwrap();
        let note_start = session.snapshot().note("lead", "n1").unwrap().start_tick as i64;
        let to_abs = |vals: &[(i64, Coord)]| {
            vals.iter()
                .map(|(off, v)| (note_start + *off, v.clone()))
                .collect::<Vec<_>>()
        };
        assert_eq!(report.pins.len(), 2);
        assert!(report.pins.iter().all(|p| p.status == PinStatus::Effective));
        assert_eq!(
            report.lowered_curve("demo/detune")[0].1,
            detune_values,
            "detune lowered values"
        );
        assert_eq!(
            report.lowered_curve("demo/vibrato")[0].1,
            vibrato_values,
            "vibrato lowered values"
        );
        assert!(report.lowered_pitch_offsets.is_empty());
        assert!(report.lowered_curve("demo/missing").is_empty());

        let ids: Vec<String> = report.pins.iter().map(|pin| pin.id.clone()).collect();
        let preview = session
            .preview_repatch(session.history_pin(), "lead", &ids, &host)
            .unwrap();
        assert_eq!(preview.applicable_count, 2);
        assert_eq!(preview.degraded_count, 0);
        session
            .apply_repatch(session.history_pin(), "lead", &ids, &host)
            .unwrap();
        let after_repatch = session.inspect_pins("lead", &host).unwrap();
        assert_eq!(
            after_repatch.lowered_curve("demo/detune")[0].1,
            to_abs(&detune_values)
        );
        assert_eq!(
            after_repatch.lowered_curve("demo/vibrato")[0].1,
            to_abs(&vibrato_values)
        );

        assert!(resolve_spec(session.curve_channels(), "demo/detune").is_ok());
        assert_eq!(
            parhelion::pin_lifecycle::expressible_with_channels(
                &[parhelion::pin::PinNote {
                    id: "n1".to_owned(),
                    start_tick: 0,
                    end_tick: 480,
                    pitch: Pitch::Midi(Coord::new(BigInt::from(60), BigInt::from(1))),
                    lyric: None,
                    explicit_phonemes: None,
                    melisma_flag: false,
                }],
                &|_: &str| None::<Vec<String>>,
                "n1",
                &PinPayload::PitchOffsetV2(vec![(
                    BigInt::from(0),
                    Coord::new(BigInt::from(0), BigInt::from(1)),
                )]),
                session.curve_channels(),
            )
            .unwrap_err(),
            LifecycleError::DuplicateChannel("demo/detune".to_owned())
        );
    }

    #[test]
    fn curve_registry_and_curve_draft_validation_reject_invalid_inputs() {
        let mut session = curve_session(Vec::new());
        let original_ids: Vec<String> = session
            .curve_channels()
            .iter()
            .map(|spec| spec.id.clone())
            .collect();

        for bad in [
            vec![scalar_curve_spec("demo/x"), scalar_curve_spec("demo/x")],
            vec![scalar_curve_spec("  ")],
            vec![scalar_curve_spec(pin_channel::PITCH_OFFSET)],
            vec![scalar_curve_spec(pin_channel::PITCH)],
            vec![scalar_curve_spec(pin_channel::DURATION)],
        ] {
            let channels = SvsSession::with_custom_curve_channels(bad);
            assert!(matches!(
                session.set_curve_channels(channels),
                Err(AppError::Rejected(_))
            ));
        }
        assert!(
            session
                .set_curve_channels(vec![scalar_curve_spec("demo/x")])
                .is_err()
        );
        assert_eq!(
            session
                .curve_channels()
                .iter()
                .map(|spec| spec.id.clone())
                .collect::<Vec<_>>(),
            original_ids
        );

        for builtin in [
            pin_channel::PITCH,
            pin_channel::PITCH_OFFSET,
            pin_channel::DURATION,
        ] {
            let draft = PinDraft::Curve {
                channel: builtin.to_owned(),
                points: scalar_points(&[(0, 1, 2)]),
            };
            assert_eq!(draft.kind(), PinKind::PitchOffset);
            assert!(matches!(
                draft_payload(&draft, "lead", &[], "n1"),
                Err(AppError::Rejected(_))
            ));
        }
        let invalid = [
            PinDraft::Curve {
                channel: "   ".to_owned(),
                points: scalar_points(&[(0, 1, 2)]),
            },
            PinDraft::Curve {
                channel: "demo/x".to_owned(),
                points: Vec::new(),
            },
            PinDraft::Curve {
                channel: "demo/x".to_owned(),
                points: scalar_points(&[(10, 1, 2), (10, 1, 3)]),
            },
            PinDraft::Curve {
                channel: "demo/x".to_owned(),
                points: scalar_points(&[(-1, 1, 2)]),
            },
        ];
        for draft in invalid {
            assert!(matches!(
                draft_payload(&draft, "lead", &[], "n1"),
                Err(AppError::Rejected(_))
            ));
        }
    }

    #[test]
    fn custom_channel_id_rejects_semantic_swap_but_allows_idempotent_reinstall() {
        use crate::channel_spec_signature;
        use parhelion::pin_lifecycle::default_curve_channels;

        let mut session = curve_session(Vec::new());
        let good = scalar_curve_spec("demo/stable");
        let good_sig = channel_spec_signature(&good);
        session
            .set_curve_channels(SvsSession::with_custom_curve_channels(vec![
                scalar_curve_spec("demo/stable"),
            ]))
            .unwrap();
        // 连续两次重装同语义 spec：幂等通过
        for _ in 0..2 {
            session
                .set_curve_channels(SvsSession::with_custom_curve_channels(vec![
                    scalar_curve_spec("demo/stable"),
                ]))
                .unwrap();
        }
        assert_eq!(
            channel_spec_signature(
                session
                    .curve_channels()
                    .iter()
                    .find(|s| s.id == "demo/stable")
                    .unwrap()
            ),
            good_sig
        );

        let mut tamper_expressible = scalar_curve_spec("demo/stable");
        tamper_expressible.expressible =
            Arc::new(|_, _, _| Err(LifecycleError::UnknownNote("tampered".to_owned())));
        let mut tamper_lower = scalar_curve_spec("demo/stable");
        tamper_lower.lower = Arc::new(|_, _, _| {
            Ok(LoweredPayload::ValuePoints(
                "tampered".to_owned(),
                Vec::new(),
            ))
        });
        let mut tamper_describe = scalar_curve_spec("demo/stable");
        tamper_describe.describe = Arc::new(|p| {
            let mut d = (scalar_curve_spec("demo/stable").describe)(p)?;
            d.base_schema = "tampered_base_schema".to_owned();
            Ok(d)
        });

        for bad in [tamper_expressible, tamper_lower, tamper_describe] {
            assert_ne!(channel_spec_signature(&bad), good_sig);
            let before_eq = session.clone();
            let before_channels = session.curve_channels().len();
            let err = session
                .set_curve_channels(SvsSession::with_custom_curve_channels(vec![bad]))
                .unwrap_err();
            assert!(matches!(err, AppError::Rejected(_)));
            assert_eq!(session.curve_channels().len(), before_channels);
            assert_eq!(session, before_eq, "拒绝偷换后曲线注册表与签名表完全不变");
            assert_eq!(
                channel_spec_signature(
                    session
                        .curve_channels()
                        .iter()
                        .find(|s| s.id == "demo/stable")
                        .unwrap()
                ),
                good_sig
            );
        }

        // 归档恢复后第一次装回同一语义 custom spec 通过，之后换同 id 语义仍拒绝
        let archive = session.archive();
        let mut restored = SvsSession::from_archive(archive).unwrap();
        restored
            .set_curve_channels(SvsSession::with_custom_curve_channels(vec![
                scalar_curve_spec("demo/stable"),
            ]))
            .unwrap();
        assert_eq!(restored, session);
        let mut tamper_after_restore = scalar_curve_spec("demo/stable");
        tamper_after_restore.requires_probe = !tamper_after_restore.requires_probe;
        assert!(
            restored
                .set_curve_channels(SvsSession::with_custom_curve_channels(vec![
                    tamper_after_restore,
                ]))
                .is_err()
        );

        // 内置通道也不允许替换运行签名
        let mut bad_builtin = default_curve_channels();
        bad_builtin[0].requires_probe = !bad_builtin[0].requires_probe;
        assert!(session.set_curve_channels(bad_builtin).is_err());
    }
}
