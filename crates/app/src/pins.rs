//! 手调干预（pin）的应用层用例与纯数据投影。
//!
//! 这里不暴露 `SvsCommand` 或版本旁表。宿主摘要、声库/音系摘要、音素规划与 patch ID
//! 铸造全部经 [`PinHost`] 显式注入。逐 pin 准入遵循 `pin_binding` 与 `project_patch`：
//! 底料变化为 `NeedsReview`，底料未变但 `expressible` 失败为 `Inapplicable`；只有通过逐 pin
//! 检查的手调子集才交给内核 `checked_probe` 做 lowering 并进入 `lowered_*` 生效投影。
//! `track_passed` 另报告整轨批量 `checked_probe_track` 是否全部通过，供横幅与诊断展示。

use std::collections::HashSet;

use num_bigint::BigInt;
use num_traits::{Signed, ToPrimitive};
use parhelion::{
    phonology::phonology_ref::segment_of,
    pin_lifecycle::{
        BaseDigest, CheckOutcome, LifecycleError, LoweredPayload, PinBase, PinChannel, PinPayload,
        PitchValue, ProbeInput, RepatchItemStatus, RepatchPlan, SvsCommand, SvsPatch, SvsPatchExt,
        SvsTrack, SvsWorkspace, adjudicate_one, checked_probe, checked_probe_track, derive_base,
        describe_payload, expressible, find_alive_patch, find_membership, find_note,
        memberships_of, mk_svs_patch, pin_channel, prepare_repatch, run_repatch, track_notes,
    },
    pitch::Pitch,
    temporal::coord::Coord,
};

use crate::{AppError, EditOutcome, HistoryPin, NoteContent, SvsSession, note_view};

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
}

impl PinDraft {
    pub fn kind(&self) -> PinKind {
        match self {
            Self::PitchOffset(_) => PinKind::PitchOffset,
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
pub struct PinHost<'a> {
    pub digest: &'a dyn Fn(&PinBase) -> String,
    pub voicebank_digest: Option<&'a str>,
    pub phonology_digest: Option<&'a str>,
    /// 根据音符声明内容给出检查用的有序音素序列（不含语言标签的码）。
    pub phonemes: &'a dyn Fn(&NoteContent) -> Option<Vec<String>>,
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
    pub kind: Option<PinKind>,
    pub reason: PinIssueReason,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PinView {
    pub id: String,
    pub note_id: String,
    pub kind: PinKind,
    pub status: PinStatus,
    pub points: Vec<LocalPoint>,
    pub durations: Vec<DurationSegmentView>,
    pub reasons: Vec<PinIssueReason>,
    /// 完整底料摘要，供工程持久化原样保存（主界面只显示短码）。
    pub base_digest: String,
    /// 底料摘要短码，仅供开启开发者诊断后显示。
    pub digest_short: String,
}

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

fn pin_kind_and_payload(patch: &SvsPatch) -> (PinKind, Vec<LocalPoint>, Vec<DurationSegmentView>) {
    match &patch.payload {
        PinPayload::PitchOffsetV2(values) => {
            (PinKind::PitchOffset, points_view(values), Vec::new())
        }
        PinPayload::ScorePitchV2(values) => {
            (PinKind::ScorePitch, pitch_points_view(values), Vec::new())
        }
        PinPayload::PitchCurveV2(points) => (
            PinKind::PitchCurve,
            points
                .iter()
                .map(|point| LocalPoint {
                    offset_tick: big_to_i64(&point.offset_tick),
                    value: PitchValue::Absolute(point.value.clone()),
                })
                .collect(),
            Vec::new(),
        ),
        PinPayload::PhonemeDurationV2(values) => (
            PinKind::Duration,
            Vec::new(),
            values.iter().map(duration_view).collect(),
        ),
        PinPayload::ModelOutputV1 { .. } => (PinKind::ModelOutput, Vec::new(), Vec::new()),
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

fn phonemes_closure<'n, 'h>(
    notes: &'n [parhelion::pin::PinNote],
    host: &'n PinHost<'h>,
) -> impl Fn(&str) -> Option<Vec<String>> + 'n {
    move |note_id| {
        find_note(notes, note_id).and_then(|note| (host.phonemes)(&note_view(note).content()))
    }
}

fn validate_draft_points(points: &[LocalPoint]) -> Result<(), AppError> {
    if points.is_empty() {
        return Err(AppError::Rejected("音高手调至少需要一个点".to_owned()));
    }
    for pair in points.windows(2) {
        if pair[0].offset_tick >= pair[1].offset_tick {
            return Err(AppError::Rejected(
                "手调点的字内位置必须严格递增且不重复".to_owned(),
            ));
        }
    }
    Ok(())
}

fn draft_payload(
    draft: &PinDraft,
    track_id: &str,
    notes: &[parhelion::pin::PinNote],
    note_id: &str,
) -> Result<(PinChannel, PinPayload), AppError> {
    match draft {
        PinDraft::PitchOffset(points) => {
            validate_draft_points(points)?;
            let values = points
                .iter()
                .map(|point| {
                    if point.offset_tick < 0 {
                        return Err(AppError::Rejected("手调点偏移不能为负".to_owned()));
                    }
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
            validate_draft_points(points)?;
            let values = points
                .iter()
                .map(|point| {
                    if point.offset_tick < 0 {
                        return Err(AppError::Rejected("手调点偏移不能为负".to_owned()));
                    }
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
        let descriptor = describe_payload(&channel, &payload).map_err(map_lifecycle_error)?;
        let base_digest = if let Some(persisted) = &item.base_digest {
            if persisted.trim().is_empty() {
                return Err(AppError::Rejected("恢复的底料摘要不能为空".to_owned()));
            }
            // 工程恢复只还原保存时的签名与 payload；是否冲突由只读预检如实呈现，不在这里重签或拒绝。
            persisted.clone()
        } else {
            let ph = phonemes_closure(&notes, host);
            expressible(&notes, &ph, &item.note_id, &payload).map_err(map_lifecycle_error)?;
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
) -> Result<SvsWorkspace, AppError> {
    if upserts.is_empty() {
        return Ok(workspace.clone());
    }
    let patches = build_initial_patches(workspace, upserts, host)?;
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

pub(crate) fn inspect_workspace_pins(
    workspace: &SvsWorkspace,
    track_id: &str,
    host: &PinHost<'_>,
) -> Result<PinCheckReport, AppError> {
    let track = workspace
        .fetch_track(track_id)
        .map_err(|_| AppError::TrackNotFound {
            track_id: track_id.to_owned(),
        })?;
    if track.kind != parhelion::editing::track::TrackKind::Vocal {
        return Err(AppError::Rejected("只能检查声乐轨的手调".to_owned()));
    }
    let notes = track_notes(track);
    let ph = phonemes_closure(&notes, host);
    let digest: &BaseDigest<'_> = host.digest;

    let strict = checked_probe_track(
        digest,
        track,
        host.voicebank_digest,
        host.phonology_digest,
        &ProbeInput::default(),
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
        let (kind, points, durations) = pin_kind_and_payload(patch);
        let mut reasons = Vec::new();
        if !patch.aligned_in(&track.space) {
            reasons.push(PinIssueReason::StaticAnchor);
        } else if !patch.semantics_implemented(&track.extras) {
            reasons.push(PinIssueReason::Unsupported);
        } else if let Some(issue) = adjudicate_one(
            digest,
            track_id,
            &notes,
            host.voicebank_digest,
            host.phonology_digest,
            patch,
            &track.extras,
        ) {
            reasons.push(reason_from_lifecycle(&issue.reason));
        } else if let Err(error) = expressible(&notes, &ph, &patch.note_id(), &patch.payload) {
            reasons.push(reason_from_lifecycle(&error));
        }

        let local_ok = reasons.is_empty();
        if local_ok {
            admitted_patches.push(patch.clone());
        }
        let digest_hex = patch
            .base_digest
            .strip_prefix("sha256:")
            .unwrap_or(&patch.base_digest);
        let short_end = digest_hex.len().min(10);
        staged.push((
            patch.pid(),
            patch.note_id(),
            kind,
            points,
            durations,
            reasons,
            digest_hex[..short_end].to_owned(),
            patch.base_digest.clone(),
            local_ok,
        ));
    }

    let admitted_lowered = if admitted_patches.is_empty() {
        Some(parhelion::pin_lifecycle::LoweredPins::default())
    } else {
        match checked_probe(
            digest,
            track_id,
            &notes,
            host.voicebank_digest,
            host.phonology_digest,
            &admitted_patches,
            &ProbeInput::default(),
            &track.space,
            &track.extras,
        ) {
            CheckOutcome::Passed(lowered) => Some(lowered),
            CheckOutcome::Failed(_) => None,
        }
    };

    let track_passed = strict_passed && staged.iter().all(|item| item.8);
    let mut pins = Vec::with_capacity(staged.len());
    let mut issues = Vec::new();
    for (id, note_id, kind, points, durations, reasons, digest_short, base_digest, local_ok) in
        staged
    {
        let status = if local_ok {
            if admitted_lowered.is_some() {
                PinStatus::Effective
            } else {
                PinStatus::Paused
            }
        } else if reasons.iter().any(PinIssueReason::is_out_of_range) {
            PinStatus::Inapplicable
        } else {
            PinStatus::NeedsReview
        };

        for reason in &reasons {
            issues.push(PinIssueView {
                patch_id: Some(id.clone()),
                note_id: Some(note_id.clone()),
                kind: Some(kind),
                reason: reason.clone(),
            });
        }
        pins.push(PinView {
            id,
            note_id,
            kind,
            status,
            points,
            durations,
            reasons,
            base_digest,
            digest_short,
        });
    }

    let mut report = PinCheckReport {
        track_id: track_id.to_owned(),
        track_passed,
        kernel_probe_issues,
        pins,
        issues,
        lowered_pitch_offsets: Vec::new(),
        lowered_score_pitch: Vec::new(),
        lowered_durations: Vec::new(),
    };

    if let Some(lowered) = admitted_lowered {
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
    }

    Ok(report)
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
        let (kind, original_points, original_durations) = pin_kind_and_payload(old_patch);
        let new_id = new_id_by_old
            .iter()
            .find(|(old, _)| old == &result.patch_id)
            .map(|(_, new_id)| new_id.clone());
        match &result.status {
            RepatchItemStatus::Repatched(redirected) => {
                applicable_count += 1;
                let attached = new_id
                    .as_deref()
                    .and_then(|id| find_alive_patch(&plan.attaches, id));
                let (_, after_points, after_durations) = attached
                    .map(pin_kind_and_payload)
                    .unwrap_or((kind, original_points.clone(), original_durations.clone()));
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
        inspect_workspace_pins(&self.history.present, track_id, host)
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
        inspect_workspace_pins(&workspace, track_id, host)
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
            let ph = phonemes_closure(&notes, host);
            expressible(&notes, &ph, &item.note_id, &payload).map_err(map_lifecycle_error)?;
            let descriptor = describe_payload(&channel, &payload).map_err(map_lifecycle_error)?;
            let base = derive_base(
                &item.track_id,
                &notes,
                host.voicebank_digest,
                host.phonology_digest,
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
                let digest_current = adjudicate_one(
                    host.digest,
                    &item.track_id,
                    &notes,
                    host.voicebank_digest,
                    host.phonology_digest,
                    old,
                    &track.extras,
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
        let notes = track_notes(track);
        let ph = phonemes_closure(&notes, host);
        let plan = prepare_repatch(
            host.digest,
            &self.history,
            track_id,
            host.voicebank_digest,
            host.phonology_digest,
            &ph,
            &targets,
            expected.value(),
        )
        .map_err(map_lifecycle_error)?;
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
        let preview = self.preview_repatch(expected, track_id, selected_old_ids, host)?;
        let notes = track_notes(track);
        let ph = phonemes_closure(&notes, host);
        let (next, _plan) = run_repatch(
            host.digest,
            &self.history,
            track_id,
            host.voicebank_digest,
            host.phonology_digest,
            &ph,
            &targets,
            expected.value(),
        )
        .map_err(map_lifecycle_error)?;
        let cursor_before = self.history.cursor;
        let changed = next.cursor != cursor_before;
        self.history = next;
        Ok(RepatchOutcome {
            edit: EditOutcome {
                history_pin: self.history_pin(),
                changed,
            },
            preview,
        })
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

    /// 多笔音高类手调一次按比例收进各自字长：全部草稿先算完，再一次 `upsert_pins` 提交，
    /// 无论多少笔都只落一条 History 边；任一笔非法则整批不改。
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
        let old_points = match &old.payload {
            PinPayload::PitchOffsetV2(values) => points_view(values),
            PinPayload::ScorePitchV2(values) => pitch_points_view(values),
            _ => {
                return Err(AppError::Rejected(
                    "只有音高类手调支持按字长比例重排".to_owned(),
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
        let draft = match old.payload {
            PinPayload::ScorePitchV2(_) => PinDraft::ScorePitch(rescaled),
            _ => PinDraft::PitchOffset(rescaled),
        };
        Ok(PinUpsert::new(track_id, old.note_id(), draft))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
