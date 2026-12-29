//! Pin 生命周期编排：底料、可表达性、lowering、检查、重挂与替换。
//!
//! 所有外部能力都通过显式回调传入；本模块不读取进程、全局状态或运行时。

// 公共入口逐项对应 Lean 真值源的显式参数，不把语义上下文藏进全局状态。
#![allow(clippy::too_many_arguments)]

use num_bigint::BigInt;

use crate::{
    editing::{
        command::{Command, execute_replay_default},
        track::{DeadReason, EditPatch, Track, TrackElement},
        workspace::{Workspace, WorkspaceError},
    },
    history::{History, HistoryError, NodeId},
    phonology::{
        phonology_ref::{SegmentRef, members_of_unit, segment_of},
        syllable::{Membership, SyllableItem, derive_groups},
    },
    pin::{
        BaseSchema, Descriptor, PayloadSchema, PhonemeCorrespondenceV1, PinNote, ScoreRegionV1,
        can_replace, derive_phoneme_correspondence_v1, derive_score_region_v1, describe,
        lower_pitch_v2,
    },
    pin_binding::{Evidence, check_or_redirect, inspect_aligned},
    pitch::Pitch,
    temporal::{
        anchor::{Anchor, Ordinal},
        coord::Coord,
        space::Space,
        warp::Warp,
    },
};

pub const SUPPORT_ANCHOR_VERSION: u64 = 1;
pub const SCORE_REGION_ANCHOR_KEY: &str = "svs.scoreRegionV1";
pub const PHONEME_CORRESPONDENCE_ANCHOR_KEY: &str = "svs.phonemeCorrespondenceV1";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PinChannel {
    Pitch,
    PitchOffset,
    Duration,
}

impl PinChannel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pitch => "pitch",
            Self::PitchOffset => "pitch_offset",
            Self::Duration => "duration",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "pitch" => Some(Self::Pitch),
            "pitch_offset" => Some(Self::PitchOffset),
            "duration" => Some(Self::Duration),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OutputChannel {
    Duration,
    Pitch,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OutputPayload {
    Duration(Vec<BigInt>),
    Pitch(Vec<(BigInt, Coord)>),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SegmentShape {
    pub language: String,
    pub phoneme: String,
    pub start_offset: u64,
    pub end_offset: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PacketValues {
    Duration(Vec<u64>),
    Pitch(Vec<Coord>),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutputBase {
    pub channel: OutputChannel,
    pub start_frame: BigInt,
    pub end_frame: BigInt,
    pub frame_rate: Coord,
    pub segments: Vec<SegmentShape>,
    pub values: PacketValues,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutputPin {
    pub patch_id: Option<String>,
    pub channel: OutputChannel,
    pub base_digest: String,
    pub payload: OutputPayload,
    pub feature: Option<Box<(OutputBase, Coord)>>,
    pub anchor_version: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CurvePointV2 {
    pub offset_tick: BigInt,
    pub value: Pitch,
    pub handle_left: Option<(BigInt, Coord)>,
    pub handle_right: Option<(BigInt, Coord)>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SegmentDuration {
    pub segment: SegmentRef,
    pub duration_tick: BigInt,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PinPayload {
    ScorePitchV2(Vec<(BigInt, Pitch)>),
    PitchOffsetV2(Vec<(BigInt, Coord)>),
    PitchCurveV2(Vec<CurvePointV2>),
    PhonemeDurationV2(Vec<SegmentDuration>),
    ModelOutputV1 {
        channel: OutputChannel,
        payload: OutputPayload,
        feature: Option<Box<(OutputBase, Coord)>>,
    },
}

impl PinPayload {
    pub fn schema(&self) -> PayloadSchema {
        match self {
            Self::ScorePitchV2(_) => PayloadSchema::ScorePitchV2,
            Self::PitchOffsetV2(_) => PayloadSchema::PitchOffsetV2,
            Self::PitchCurveV2(_) => PayloadSchema::PitchCurveV2,
            Self::PhonemeDurationV2(_) => PayloadSchema::PhonemeDurationV2,
            Self::ModelOutputV1 { .. } => PayloadSchema::ModelOutputV1,
        }
    }

    pub fn is_model_output(&self) -> bool {
        matches!(self, Self::ModelOutputV1 { .. })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PinBase {
    ScoreRegionV1(ScoreRegionV1),
    PhonemeCorrespondenceV1(PhonemeCorrespondenceV1),
}

impl PinBase {
    pub fn schema(&self) -> BaseSchema {
        match self {
            Self::ScoreRegionV1(_) => BaseSchema::ScoreRegionV1,
            Self::PhonemeCorrespondenceV1(_) => BaseSchema::PhonemeCorrespondenceV1,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct GenerationGraphRef {
    pub graph_id: u64,
    pub revision: u64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SvsExtras {
    pub unimplemented: Vec<String>,
    pub generation_graph: Option<GenerationGraphRef>,
}

pub type SvsWorkspace = Workspace<PinNote, (), SvsExtras, PinPayload>;
pub type SvsTrack = Track<PinNote, (), SvsExtras, PinPayload>;
pub type SvsPatch = EditPatch<PinPayload>;
pub type SvsCommand = Command<PinNote, (), SvsExtras, PinPayload>;
pub type SvsHistory = History<SvsWorkspace, SvsCommand>;

/// SVS patch 的只读视图方法。
///
/// `EditPatch` 定义在编辑层 crate，SVS 不能为它添加固有 `impl`；这些方法因此作为
/// 扩展 trait 留在领域层。
pub trait SvsPatchExt {
    fn pin_channel(&self) -> Option<PinChannel>;
    fn semantics_implemented(&self, extras: &SvsExtras) -> bool;
}

impl SvsPatchExt for EditPatch<PinPayload> {
    fn pin_channel(&self) -> Option<PinChannel> {
        PinChannel::parse(&self.channel)
    }

    fn semantics_implemented(&self, extras: &SvsExtras) -> bool {
        !extras.unimplemented.contains(&self.pid())
    }
}

pub fn mk_svs_patch(
    id: &str,
    track_id: &str,
    note_id: &str,
    channel: PinChannel,
    base_digest: &str,
    payload: PinPayload,
    at_version: u64,
) -> SvsPatch {
    SvsPatch {
        id: Some(id.to_owned()),
        track_id: track_id.to_owned(),
        anchor: Anchor::Ordinal(Ordinal {
            refs: vec![note_id.to_owned()],
            adjacent: false,
            at_version,
        }),
        channel: channel.as_str().to_owned(),
        base_digest: base_digest.to_owned(),
        anchor_version: SUPPORT_ANCHOR_VERSION,
        payload,
    }
}

pub fn track_notes(track: &SvsTrack) -> Vec<PinNote> {
    track
        .elements_by_id
        .iter()
        .filter_map(|(_, element)| match element {
            TrackElement::Content(note) => Some(note.clone()),
            TrackElement::Tempo(_) => None,
        })
        .collect()
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AnchorError {
    MissingInterpreter(String),
    DuplicateInterpreter(String, u64),
    UnsupportedVersion(String, u64),
    InvalidCapture(String, u64, String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LifecycleError {
    DescriptorMismatch(PayloadSchema),
    UnknownNote(String),
    UnknownTrack(String),
    ChannelPayloadMismatch(PinChannel, PayloadSchema),
    OutputExtractionRequired,
    MissingPhonologyDigest(String),
    PitchOffsetOutOfRange {
        note_id: String,
        offset: BigInt,
        span: BigInt,
    },
    SegmentRefMismatch {
        note_id: String,
        reference: SegmentRef,
    },
    PhonemeIndexOutOfRange {
        index: u64,
        len: u64,
    },
    InvalidDurationValue(BigInt),
    BaseChanged,
    IdentityUnavailable,
    OutputBoundaryViolation(PayloadSchema, PayloadSchema),
    PatchNotAlive(String),
    AmbiguousOutputPins(PinChannel, String),
    MissingPinSemantics,
    PinBaseSchemaMismatch(BaseSchema, BaseSchema),
    StalePin {
        expected: NodeId,
        current: NodeId,
    },
    CommitFailed(HistoryError<WorkspaceError>),
    WrongTrack {
        expected: String,
        actual: String,
    },
    StaticTransportFailed(DeadReason),
    ModelProbeFailed(String),
    AnchorFailed(AnchorError),
}

pub type BaseDigest<'a> = dyn Fn(&PinBase) -> String + 'a;
pub type NotePhonemes<'a, Ph> = dyn Fn(&str) -> Option<Vec<Ph>> + 'a;
pub type SupportEvidence = Evidence<String, String, LifecycleError>;

pub fn output_matches_pin_channel(channel: PinChannel, output: OutputChannel) -> bool {
    matches!(
        (channel, output),
        (PinChannel::Pitch, OutputChannel::Pitch) | (PinChannel::Duration, OutputChannel::Duration)
    )
}

pub fn describe_payload(
    channel: PinChannel,
    payload: &PinPayload,
) -> Result<Descriptor, LifecycleError> {
    let accepted = matches!(
        (channel, payload),
        (PinChannel::Pitch, PinPayload::ScorePitchV2(_))
            | (PinChannel::PitchOffset, PinPayload::PitchOffsetV2(_))
            | (PinChannel::Pitch, PinPayload::PitchCurveV2(_))
            | (PinChannel::Duration, PinPayload::PhonemeDurationV2(_))
            | (
                PinChannel::Pitch,
                PinPayload::ModelOutputV1 {
                    channel: OutputChannel::Pitch,
                    payload: OutputPayload::Pitch(_),
                    ..
                }
            )
            | (
                PinChannel::Duration,
                PinPayload::ModelOutputV1 {
                    channel: OutputChannel::Duration,
                    payload: OutputPayload::Duration(_),
                    feature: None,
                }
            )
    );
    if accepted {
        Ok(describe(payload.schema()))
    } else {
        Err(LifecycleError::ChannelPayloadMismatch(
            channel,
            payload.schema(),
        ))
    }
}

pub fn find_note<'a>(notes: &'a [PinNote], note_id: &str) -> Option<&'a PinNote> {
    notes.iter().find(|note| note.id == note_id)
}

pub fn find_membership<'a>(memberships: &'a [Membership], note_id: &str) -> Option<&'a Membership> {
    memberships
        .iter()
        .find(|membership| membership.id == note_id)
}

pub fn memberships_of(notes: &[PinNote]) -> Vec<Membership> {
    let mut sorted = notes.to_vec();
    sorted.sort_by(|left, right| {
        left.start_tick
            .cmp(&right.start_tick)
            .then_with(|| left.id.cmp(&right.id))
    });
    derive_groups(
        &sorted
            .iter()
            .map(|note| SyllableItem {
                id: note.id.clone(),
                start_tick: note.start_tick,
                end_tick: note.end_tick,
                flagged: note.melisma_flag,
            })
            .collect::<Vec<_>>(),
    )
}

pub fn ensure_phonology_digest(
    track_id: &str,
    voicebank_digest: Option<&str>,
    phonology_digest: Option<&str>,
) -> Result<(), LifecycleError> {
    if voicebank_digest.is_some() && phonology_digest.is_none() {
        Err(LifecycleError::MissingPhonologyDigest(track_id.to_owned()))
    } else {
        Ok(())
    }
}

pub fn derive_base(
    track_id: &str,
    notes: &[PinNote],
    voicebank_digest: Option<&str>,
    phonology_digest: Option<&str>,
    note_id: &str,
    descriptor: &Descriptor,
) -> Result<PinBase, LifecycleError> {
    match descriptor.base_schema {
        BaseSchema::ModelOutputBaseV1 => Err(LifecycleError::OutputExtractionRequired),
        BaseSchema::ScoreRegionV1 => find_note(notes, note_id)
            .map(|note| PinBase::ScoreRegionV1(derive_score_region_v1(track_id, note)))
            .ok_or_else(|| LifecycleError::UnknownNote(note_id.to_owned())),
        BaseSchema::PhonemeCorrespondenceV1 => {
            ensure_phonology_digest(track_id, voicebank_digest, phonology_digest)?;
            let memberships = memberships_of(notes);
            match (
                find_note(notes, note_id),
                find_membership(&memberships, note_id),
            ) {
                (Some(note), Some(membership)) => {
                    let member_ids = members_of_unit(&membership.head_id, &memberships)
                        .into_iter()
                        .map(|membership| membership.id)
                        .collect::<Vec<_>>();
                    let members = member_ids
                        .iter()
                        .filter_map(|id| find_note(notes, id))
                        .cloned()
                        .collect::<Vec<_>>();
                    Ok(PinBase::PhonemeCorrespondenceV1(
                        derive_phoneme_correspondence_v1(
                            track_id,
                            note,
                            membership,
                            &members,
                            phonology_digest.map(str::to_owned),
                        ),
                    ))
                }
                _ => Err(LifecycleError::UnknownNote(note_id.to_owned())),
            }
        }
    }
}

pub fn mount_base(
    track_id: &str,
    notes: &[PinNote],
    voicebank_digest: Option<&str>,
    phonology_digest: Option<&str>,
    note_id: &str,
    descriptor: &Descriptor,
    explicit_base: Option<&PinBase>,
) -> Result<PinBase, LifecycleError> {
    match explicit_base {
        Some(base) if base.schema() == descriptor.base_schema => Ok(base.clone()),
        Some(base) => Err(LifecycleError::PinBaseSchemaMismatch(
            descriptor.base_schema,
            base.schema(),
        )),
        None => derive_base(
            track_id,
            notes,
            voicebank_digest,
            phonology_digest,
            note_id,
            descriptor,
        ),
    }
}

pub(crate) fn check_pitch_offsets(
    note_id: &str,
    span: &BigInt,
    offsets: impl IntoIterator<Item = BigInt>,
) -> Result<(), LifecycleError> {
    for offset in offsets {
        if offset < BigInt::from(0) || &offset >= span {
            return Err(LifecycleError::PitchOffsetOutOfRange {
                note_id: note_id.to_owned(),
                offset,
                span: span.clone(),
            });
        }
    }
    Ok(())
}

fn check_duration_values<Ph>(
    note_id: &str,
    membership: &Membership,
    sequence: &[Ph],
    values: &[SegmentDuration],
) -> Result<(), LifecycleError> {
    let len = u64::try_from(sequence.len()).unwrap_or(u64::MAX);
    for value in values {
        if value.duration_tick <= BigInt::from(0) {
            return Err(LifecycleError::InvalidDurationValue(
                value.duration_tick.clone(),
            ));
        }
        if value.segment.unit != membership.head_id
            || value.segment.member != membership.member_index
        {
            return Err(LifecycleError::SegmentRefMismatch {
                note_id: note_id.to_owned(),
                reference: value.segment.clone(),
            });
        }
        if value.segment.index >= len {
            return Err(LifecycleError::PhonemeIndexOutOfRange {
                index: value.segment.index,
                len,
            });
        }
    }
    Ok(())
}

pub fn expressible<Ph>(
    notes: &[PinNote],
    note_phonemes: &NotePhonemes<'_, Ph>,
    note_id: &str,
    payload: &PinPayload,
) -> Result<(), LifecycleError> {
    match payload {
        PinPayload::ScorePitchV2(values) => {
            let note = find_note(notes, note_id)
                .ok_or_else(|| LifecycleError::UnknownNote(note_id.to_owned()))?;
            let span = BigInt::from(note.end_tick) - BigInt::from(note.start_tick);
            check_pitch_offsets(
                note_id,
                &span,
                values.iter().map(|(offset, _)| offset.clone()),
            )
        }
        PinPayload::PitchOffsetV2(values) => {
            let note = find_note(notes, note_id)
                .ok_or_else(|| LifecycleError::UnknownNote(note_id.to_owned()))?;
            let span = BigInt::from(note.end_tick) - BigInt::from(note.start_tick);
            check_pitch_offsets(
                note_id,
                &span,
                values.iter().map(|(offset, _)| offset.clone()),
            )
        }
        PinPayload::PitchCurveV2(points) => {
            let note = find_note(notes, note_id)
                .ok_or_else(|| LifecycleError::UnknownNote(note_id.to_owned()))?;
            let span = BigInt::from(note.end_tick) - BigInt::from(note.start_tick);
            check_pitch_offsets(
                note_id,
                &span,
                points.iter().map(|point| point.offset_tick.clone()),
            )
        }
        PinPayload::PhonemeDurationV2(values) => {
            let memberships = memberships_of(notes);
            let membership = find_membership(&memberships, note_id)
                .ok_or_else(|| LifecycleError::UnknownNote(note_id.to_owned()))?;
            let sequence = note_phonemes(note_id)
                .ok_or_else(|| LifecycleError::UnknownNote(note_id.to_owned()))?;
            check_duration_values(note_id, membership, &sequence, values)
        }
        PinPayload::ModelOutputV1 { .. } => Err(LifecycleError::OutputExtractionRequired),
    }
}

pub fn redirect_payload(
    notes: &[PinNote],
    note_id: &str,
    payload: &PinPayload,
) -> Option<PinPayload> {
    let PinPayload::PhonemeDurationV2(values) = payload else {
        return None;
    };
    if !values
        .iter()
        .all(|value| value.duration_tick > BigInt::from(0))
    {
        return None;
    }
    let memberships = memberships_of(notes);
    let membership = find_membership(&memberships, note_id)?;
    Some(PinPayload::PhonemeDurationV2(
        values
            .iter()
            .map(|value| SegmentDuration {
                segment: segment_of(membership, value.segment.index),
                duration_tick: value.duration_tick.clone(),
            })
            .collect(),
    ))
}

pub fn expressible_or_redirect<Ph>(
    notes: &[PinNote],
    note_phonemes: &NotePhonemes<'_, Ph>,
    note_id: &str,
    payload: &PinPayload,
) -> Result<(PinPayload, bool), LifecycleError> {
    check_or_redirect(
        |payload| expressible(notes, note_phonemes, note_id, payload),
        |payload| redirect_payload(notes, note_id, payload),
        payload.clone(),
    )
}

/// 音高 pin 的标量域：绝对音高保持抽象 `Pitch`，相对修正保持精确 `Coord`。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PitchValue {
    Absolute(Pitch),
    Offset(Coord),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FrameIntent {
    Point {
        channel: PinChannel,
        frame: Coord,
        value: PitchValue,
    },
    Duration {
        segment: SegmentRef,
        start: Coord,
        length: Coord,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProjectionFailure {
    Invalid(LifecycleError),
    Unsupported(PayloadSchema),
    MissingStart(SegmentRef),
    Uncovered(Coord),
    Collapsed(SegmentRef),
}

pub fn project_intent<Ph>(
    warp: &Warp,
    notes: &[PinNote],
    note_phonemes: &NotePhonemes<'_, Ph>,
    start_of: &dyn Fn(&SegmentRef) -> Option<Coord>,
    note_id: &str,
    payload: &PinPayload,
) -> Result<Vec<FrameIntent>, ProjectionFailure> {
    let (effective, _) = expressible_or_redirect(notes, note_phonemes, note_id, payload)
        .map_err(ProjectionFailure::Invalid)?;
    let frame_at = |tick: Coord| {
        warp.eval_at(&tick)
            .ok_or(ProjectionFailure::Uncovered(tick))
    };
    match effective {
        PinPayload::ScorePitchV2(points) => {
            let note = find_note(notes, note_id)
                .ok_or_else(|| LifecycleError::UnknownNote(note_id.to_owned()))
                .map_err(ProjectionFailure::Invalid)?;
            points
                .into_iter()
                .map(|(offset, value)| {
                    let tick = Coord::from_integer(BigInt::from(note.start_tick) + offset);
                    Ok(FrameIntent::Point {
                        channel: PinChannel::Pitch,
                        frame: frame_at(tick)?,
                        value: PitchValue::Absolute(value),
                    })
                })
                .collect()
        }
        PinPayload::PitchOffsetV2(points) => {
            let note = find_note(notes, note_id)
                .ok_or_else(|| LifecycleError::UnknownNote(note_id.to_owned()))
                .map_err(ProjectionFailure::Invalid)?;
            points
                .into_iter()
                .map(|(offset, value)| {
                    let tick = Coord::from_integer(BigInt::from(note.start_tick) + offset);
                    Ok(FrameIntent::Point {
                        channel: PinChannel::PitchOffset,
                        frame: frame_at(tick)?,
                        value: PitchValue::Offset(value),
                    })
                })
                .collect()
        }
        PinPayload::PhonemeDurationV2(values) => values
            .into_iter()
            .map(|value| {
                let start = start_of(&value.segment)
                    .ok_or_else(|| ProjectionFailure::MissingStart(value.segment.clone()))?;
                let first = frame_at(start.clone())?;
                let last_tick = start + Coord::from_integer(value.duration_tick);
                let last = frame_at(last_tick)?;
                if last <= first {
                    return Err(ProjectionFailure::Collapsed(value.segment));
                }
                Ok(FrameIntent::Duration {
                    segment: value.segment,
                    start: first.clone(),
                    length: last - first,
                })
            })
            .collect(),
        other => Err(ProjectionFailure::Unsupported(other.schema())),
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolvedPin {
    pub patch_id: String,
    pub channel: PinChannel,
    pub note_id: String,
    pub descriptor: Descriptor,
    pub base_digest: String,
    pub anchor_version: u64,
    pub payload: PinPayload,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LoweredCurvePoint {
    pub tick: BigInt,
    pub value: Pitch,
    pub handle_left: Option<(BigInt, Coord)>,
    pub handle_right: Option<(BigInt, Coord)>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LoweredPayload {
    PitchPoints(Vec<(BigInt, Pitch)>),
    PitchOffsets(Vec<(BigInt, Coord)>),
    PitchCurve(Vec<LoweredCurvePoint>),
    PhonemeDuration(Vec<(BigInt, BigInt)>),
    ModelOutput(Box<OutputPin>),
}

impl LoweredPayload {
    pub fn is_model_output(&self) -> bool {
        matches!(self, Self::ModelOutput(_))
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LoweredPins {
    pub pitch: Vec<(String, LoweredPayload)>,
    pub pitch_offset: Vec<(String, LoweredPayload)>,
    pub duration: Vec<(String, LoweredPayload)>,
}

fn lower_duration_values(
    note_id: &str,
    membership: &Membership,
    values: &[SegmentDuration],
) -> Result<Vec<(BigInt, BigInt)>, LifecycleError> {
    let mut lowered = Vec::with_capacity(values.len());
    for value in values {
        if value.duration_tick <= BigInt::from(0) {
            return Err(LifecycleError::InvalidDurationValue(
                value.duration_tick.clone(),
            ));
        }
        if value.segment.unit != membership.head_id
            || value.segment.member != membership.member_index
        {
            return Err(LifecycleError::SegmentRefMismatch {
                note_id: note_id.to_owned(),
                reference: value.segment.clone(),
            });
        }
        lowered.push((
            BigInt::from(value.segment.index),
            value.duration_tick.clone(),
        ));
    }
    Ok(lowered)
}

pub fn lower_one(
    notes: &[PinNote],
    memberships: &[Membership],
    pin: &ResolvedPin,
) -> Result<LoweredPayload, LifecycleError> {
    if pin.descriptor.payload_schema != pin.payload.schema() {
        return Err(LifecycleError::DescriptorMismatch(
            pin.descriptor.payload_schema,
        ));
    }
    match &pin.payload {
        PinPayload::ModelOutputV1 {
            channel,
            payload,
            feature,
        } => Ok(LoweredPayload::ModelOutput(Box::new(OutputPin {
            patch_id: Some(pin.patch_id.clone()),
            channel: *channel,
            base_digest: pin.base_digest.clone(),
            payload: payload.clone(),
            feature: feature.clone(),
            anchor_version: pin.anchor_version,
        }))),
        PinPayload::ScorePitchV2(values) => {
            let note = find_note(notes, &pin.note_id)
                .ok_or_else(|| LifecycleError::UnknownNote(pin.note_id.clone()))?;
            Ok(LoweredPayload::PitchPoints(lower_pitch_v2(
                note.start_tick,
                values,
            )))
        }
        PinPayload::PitchOffsetV2(values) => {
            let note = find_note(notes, &pin.note_id)
                .ok_or_else(|| LifecycleError::UnknownNote(pin.note_id.clone()))?;
            Ok(LoweredPayload::PitchOffsets(lower_pitch_v2(
                note.start_tick,
                values,
            )))
        }
        PinPayload::PitchCurveV2(points) => {
            let note = find_note(notes, &pin.note_id)
                .ok_or_else(|| LifecycleError::UnknownNote(pin.note_id.clone()))?;
            Ok(LoweredPayload::PitchCurve(
                points
                    .iter()
                    .map(|point| LoweredCurvePoint {
                        tick: BigInt::from(note.start_tick) + &point.offset_tick,
                        value: point.value.clone(),
                        handle_left: point.handle_left.clone(),
                        handle_right: point.handle_right.clone(),
                    })
                    .collect(),
            ))
        }
        PinPayload::PhonemeDurationV2(values) => {
            let membership = find_membership(memberships, &pin.note_id)
                .ok_or_else(|| LifecycleError::UnknownNote(pin.note_id.clone()))?;
            Ok(LoweredPayload::PhonemeDuration(lower_duration_values(
                &pin.note_id,
                membership,
                values,
            )?))
        }
    }
}

fn put_channel_pin(
    lowered: &mut LoweredPins,
    channel: PinChannel,
    note_id: &str,
    payload: LoweredPayload,
) -> Result<(), LifecycleError> {
    let bucket = match channel {
        PinChannel::Pitch => &mut lowered.pitch,
        PinChannel::PitchOffset => &mut lowered.pitch_offset,
        PinChannel::Duration => &mut lowered.duration,
    };
    let previous = bucket
        .iter()
        .find(|(id, _)| id == note_id)
        .map(|(_, payload)| payload.clone());
    if previous
        .as_ref()
        .is_some_and(|previous| previous.is_model_output() || payload.is_model_output())
    {
        return Err(LifecycleError::AmbiguousOutputPins(
            channel,
            note_id.to_owned(),
        ));
    }
    if let Some((_, current)) = bucket.iter_mut().find(|(id, _)| id == note_id) {
        *current = payload;
    } else {
        bucket.push((note_id.to_owned(), payload));
    }
    Ok(())
}

pub fn lower(resolved: &[ResolvedPin], notes: &[PinNote]) -> Result<LoweredPins, LifecycleError> {
    let memberships = memberships_of(notes);
    let mut lowered = LoweredPins::default();
    for pin in resolved {
        let payload = lower_one(notes, &memberships, pin)?;
        put_channel_pin(&mut lowered, pin.channel, &pin.note_id, payload)?;
    }
    Ok(lowered)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CheckStage {
    Static,
    Pin,
    Model,
    Probe,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CheckIssue {
    pub stage: CheckStage,
    pub track_id: String,
    pub patch_id: Option<String>,
    pub note_id: Option<String>,
    pub channel: Option<PinChannel>,
    pub reason: LifecycleError,
}

pub fn inspect_support(
    digest: &BaseDigest<'_>,
    track_id: &str,
    notes: &[PinNote],
    voicebank_digest: Option<&str>,
    phonology_digest: Option<&str>,
    patch: &SvsPatch,
) -> Result<SupportEvidence, LifecycleError> {
    let channel = patch.pin_channel().ok_or_else(|| {
        LifecycleError::ChannelPayloadMismatch(PinChannel::Pitch, patch.payload.schema())
    })?;
    let descriptor = describe_payload(channel, &patch.payload)?;
    let key = match descriptor.base_schema {
        BaseSchema::ScoreRegionV1 => SCORE_REGION_ANCHOR_KEY,
        BaseSchema::PhonemeCorrespondenceV1 => PHONEME_CORRESPONDENCE_ANCHOR_KEY,
        BaseSchema::ModelOutputBaseV1 => {
            return Err(LifecycleError::OutputExtractionRequired);
        }
    };
    if patch.anchor_version != SUPPORT_ANCHOR_VERSION {
        return Err(LifecycleError::AnchorFailed(
            AnchorError::UnsupportedVersion(key.to_owned(), patch.anchor_version),
        ));
    }
    let base = derive_base(
        track_id,
        notes,
        voicebank_digest,
        phonology_digest,
        &patch.note_id(),
        &descriptor,
    )?;
    let expected = patch.base_digest.clone();
    let observed = digest(&base);
    Ok(inspect_aligned(
        patch.note_id(),
        patch.note_id(),
        expected.clone(),
        observed.clone(),
        |expected, observed| expected == observed,
        || Ok(()),
    ))
}

pub fn adjudicate_one(
    digest: &BaseDigest<'_>,
    track_id: &str,
    notes: &[PinNote],
    voicebank_digest: Option<&str>,
    phonology_digest: Option<&str>,
    patch: &SvsPatch,
    extras: &SvsExtras,
) -> Option<CheckIssue> {
    let issue = |reason| {
        Some(CheckIssue {
            stage: CheckStage::Probe,
            track_id: track_id.to_owned(),
            patch_id: Some(patch.pid()),
            note_id: Some(patch.note_id()),
            channel: patch.pin_channel(),
            reason,
        })
    };
    if patch.payload.is_model_output() {
        return None;
    }
    if !patch.semantics_implemented(extras) {
        return issue(LifecycleError::MissingPinSemantics);
    }
    match inspect_support(
        digest,
        track_id,
        notes,
        voicebank_digest,
        phonology_digest,
        patch,
    ) {
        Err(LifecycleError::UnknownNote(_)) => issue(LifecycleError::IdentityUnavailable),
        Err(reason) => issue(reason),
        Ok(Evidence::Matched {
            original, position, ..
        }) if original == position => None,
        Ok(_) => issue(LifecycleError::BaseChanged),
    }
}

pub fn adjudicate(
    digest: &BaseDigest<'_>,
    track_id: &str,
    notes: &[PinNote],
    voicebank_digest: Option<&str>,
    phonology_digest: Option<&str>,
    patches: &[SvsPatch],
    extras: &SvsExtras,
) -> Vec<CheckIssue> {
    patches
        .iter()
        .filter_map(|patch| {
            adjudicate_one(
                digest,
                track_id,
                notes,
                voicebank_digest,
                phonology_digest,
                patch,
                extras,
            )
        })
        .collect()
}

// 错误值直接保留完整检查证据，不为缩减 Err 尺寸而丢失定位字段。
#[allow(clippy::result_large_err)]
pub fn resolve_pins(
    track_id: &str,
    patches: &[SvsPatch],
    extras: &SvsExtras,
) -> Result<Vec<ResolvedPin>, CheckIssue> {
    let mut resolved = Vec::with_capacity(patches.len());
    for patch in patches {
        let issue = |reason| CheckIssue {
            stage: CheckStage::Probe,
            track_id: track_id.to_owned(),
            patch_id: Some(patch.pid()),
            note_id: Some(patch.note_id()),
            channel: patch.pin_channel(),
            reason,
        };
        if !patch.semantics_implemented(extras) {
            return Err(issue(LifecycleError::MissingPinSemantics));
        }
        let channel = patch.pin_channel().ok_or_else(|| {
            issue(LifecycleError::ChannelPayloadMismatch(
                PinChannel::Pitch,
                patch.payload.schema(),
            ))
        })?;
        let descriptor = describe_payload(channel, &patch.payload).map_err(&issue)?;
        resolved.push(ResolvedPin {
            patch_id: patch.pid(),
            channel,
            note_id: patch.note_id(),
            descriptor,
            base_digest: patch.base_digest.clone(),
            anchor_version: patch.anchor_version,
            payload: patch.payload.clone(),
        });
    }
    Ok(resolved)
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ProbeInput {
    pub model_errors: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CheckOutcome {
    Passed(LoweredPins),
    Failed(Vec<CheckIssue>),
}

pub fn checked_probe(
    digest: &BaseDigest<'_>,
    track_id: &str,
    notes: &[PinNote],
    voicebank_digest: Option<&str>,
    phonology_digest: Option<&str>,
    patches: &[SvsPatch],
    probe: &ProbeInput,
    space: &Space<String>,
    extras: &SvsExtras,
) -> CheckOutcome {
    let static_issues = patches
        .iter()
        .filter(|patch| !patch.aligned_in(space))
        .map(|patch| CheckIssue {
            stage: CheckStage::Static,
            track_id: track_id.to_owned(),
            patch_id: Some(patch.pid()),
            note_id: Some(patch.note_id()),
            channel: patch.pin_channel(),
            reason: LifecycleError::StaticTransportFailed(DeadReason::Discarded(
                "unaligned".to_owned(),
            )),
        })
        .collect::<Vec<_>>();
    if !static_issues.is_empty() {
        return CheckOutcome::Failed(static_issues);
    }
    let resolved = match resolve_pins(track_id, patches, extras) {
        Ok(resolved) => resolved,
        Err(issue) => return CheckOutcome::Failed(vec![issue]),
    };
    let identity = || {
        adjudicate(
            digest,
            track_id,
            notes,
            voicebank_digest,
            phonology_digest,
            patches,
            extras,
        )
    };
    match lower(&resolved, notes) {
        Err(reason) => {
            let mut issues = vec![CheckIssue {
                stage: CheckStage::Pin,
                track_id: track_id.to_owned(),
                patch_id: None,
                note_id: None,
                channel: None,
                reason,
            }];
            issues.extend(identity());
            CheckOutcome::Failed(issues)
        }
        Ok(lowered) => {
            let mut issues = probe
                .model_errors
                .iter()
                .map(|message| CheckIssue {
                    stage: CheckStage::Model,
                    track_id: track_id.to_owned(),
                    patch_id: None,
                    note_id: None,
                    channel: None,
                    reason: LifecycleError::ModelProbeFailed(message.clone()),
                })
                .collect::<Vec<_>>();
            issues.extend(identity());
            if issues.is_empty() {
                CheckOutcome::Passed(lowered)
            } else {
                CheckOutcome::Failed(issues)
            }
        }
    }
}

pub fn checked_probe_track(
    digest: &BaseDigest<'_>,
    track: &SvsTrack,
    voicebank_digest: Option<&str>,
    phonology_digest: Option<&str>,
    probe: &ProbeInput,
) -> CheckOutcome {
    checked_probe(
        digest,
        &track.id,
        &track_notes(track),
        voicebank_digest,
        phonology_digest,
        &track.patches,
        probe,
        &track.space,
        &track.extras,
    )
}

pub fn project_patch<Ph>(
    digest: &BaseDigest<'_>,
    track: &SvsTrack,
    voicebank_digest: Option<&str>,
    phonology_digest: Option<&str>,
    note_phonemes: &NotePhonemes<'_, Ph>,
    warp: &Warp,
    start_of: &dyn Fn(&SegmentRef) -> Option<Coord>,
    patch_id: &str,
) -> Result<Vec<FrameIntent>, ProjectionFailure> {
    let patch = track
        .patches
        .iter()
        .find(|patch| patch.id.as_deref() == Some(patch_id))
        .ok_or_else(|| {
            ProjectionFailure::Invalid(LifecycleError::PatchNotAlive(patch_id.to_owned()))
        })?;
    if !patch.aligned_in(&track.space) {
        return Err(ProjectionFailure::Invalid(
            LifecycleError::IdentityUnavailable,
        ));
    }
    let notes = track_notes(track);
    if let Some(issue) = adjudicate_one(
        digest,
        &track.id,
        &notes,
        voicebank_digest,
        phonology_digest,
        patch,
        &track.extras,
    ) {
        return Err(ProjectionFailure::Invalid(issue.reason));
    }
    project_intent(
        warp,
        &notes,
        note_phonemes,
        start_of,
        &patch.note_id(),
        &patch.payload,
    )
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RepatchItemStatus {
    Repatched(bool),
    Degraded(LifecycleError),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RepatchItemResult {
    pub patch_id: String,
    pub status: RepatchItemStatus,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RepatchPlan {
    pub discards: Vec<String>,
    pub attaches: Vec<SvsPatch>,
    pub results: Vec<RepatchItemResult>,
}

pub fn find_alive_patch<'a>(patches: &'a [SvsPatch], patch_id: &str) -> Option<&'a SvsPatch> {
    patches
        .iter()
        .find(|patch| patch.id.as_deref() == Some(patch_id))
}

pub fn fetch_alive_patches<'a>(
    patches: &'a [SvsPatch],
    patch_ids: &[String],
) -> Result<Vec<&'a SvsPatch>, LifecycleError> {
    patch_ids
        .iter()
        .map(|patch_id| {
            find_alive_patch(patches, patch_id)
                .ok_or_else(|| LifecycleError::PatchNotAlive(patch_id.clone()))
        })
        .collect()
}

pub fn sign_replacement(
    digest: &BaseDigest<'_>,
    fresh_base: &PinBase,
    patch: &SvsPatch,
    fresh: &str,
    intent: PinPayload,
) -> SvsPatch {
    SvsPatch {
        id: Some(fresh.to_owned()),
        base_digest: digest(fresh_base),
        anchor_version: SUPPORT_ANCHOR_VERSION,
        payload: intent,
        ..patch.clone()
    }
}

pub fn plan_repatch_one<Ph>(
    digest: &BaseDigest<'_>,
    track_id: &str,
    notes: &[PinNote],
    voicebank_digest: Option<&str>,
    phonology_digest: Option<&str>,
    note_phonemes: &NotePhonemes<'_, Ph>,
    patch: &SvsPatch,
    new_patch_id: &str,
    extras: &SvsExtras,
) -> Result<(SvsPatch, bool), LifecycleError> {
    if patch.track_id != track_id {
        return Err(LifecycleError::WrongTrack {
            expected: track_id.to_owned(),
            actual: patch.track_id.clone(),
        });
    }
    if !patch.semantics_implemented(extras) {
        return Err(LifecycleError::MissingPinSemantics);
    }
    let channel = patch.pin_channel().ok_or_else(|| {
        LifecycleError::ChannelPayloadMismatch(PinChannel::Pitch, patch.payload.schema())
    })?;
    let descriptor = describe_payload(channel, &patch.payload)?;
    let (effective, redirected) =
        expressible_or_redirect(notes, note_phonemes, &patch.note_id(), &patch.payload)?;
    let fresh_base = derive_base(
        track_id,
        notes,
        voicebank_digest,
        phonology_digest,
        &patch.note_id(),
        &descriptor,
    )?;
    Ok((
        sign_replacement(digest, &fresh_base, patch, new_patch_id, effective),
        redirected,
    ))
}

pub fn plan_repatch<Ph>(
    digest: &BaseDigest<'_>,
    track_id: &str,
    notes: &[PinNote],
    voicebank_digest: Option<&str>,
    phonology_digest: Option<&str>,
    note_phonemes: &NotePhonemes<'_, Ph>,
    targets: &[(SvsPatch, String)],
    extras: &SvsExtras,
) -> RepatchPlan {
    let mut plan = RepatchPlan::default();
    for (patch, new_patch_id) in targets {
        match plan_repatch_one(
            digest,
            track_id,
            notes,
            voicebank_digest,
            phonology_digest,
            note_phonemes,
            patch,
            new_patch_id,
            extras,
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
    plan
}

pub fn prepare_repatch<Ph>(
    digest: &BaseDigest<'_>,
    history: &SvsHistory,
    track_id: &str,
    voicebank_digest: Option<&str>,
    phonology_digest: Option<&str>,
    note_phonemes: &NotePhonemes<'_, Ph>,
    targets: &[(String, String)],
    pin: NodeId,
) -> Result<RepatchPlan, LifecycleError> {
    if pin != history.cursor {
        return Err(LifecycleError::StalePin {
            expected: pin,
            current: history.cursor,
        });
    }
    let track = history
        .present
        .fetch_track(track_id)
        .map_err(|_| LifecycleError::UnknownTrack(track_id.to_owned()))?;
    let (old_ids, new_ids): (Vec<_>, Vec<_>) = targets.iter().cloned().unzip();
    let patches = fetch_alive_patches(&track.patches, &old_ids)?;
    let targets = patches
        .into_iter()
        .cloned()
        .zip(new_ids)
        .collect::<Vec<_>>();
    Ok(plan_repatch(
        digest,
        track_id,
        &track_notes(track),
        voicebank_digest,
        phonology_digest,
        note_phonemes,
        &targets,
        &track.extras,
    ))
}

pub fn run_repatch<Ph>(
    digest: &BaseDigest<'_>,
    history: &SvsHistory,
    track_id: &str,
    voicebank_digest: Option<&str>,
    phonology_digest: Option<&str>,
    note_phonemes: &NotePhonemes<'_, Ph>,
    targets: &[(String, String)],
    pin: NodeId,
) -> Result<(SvsHistory, RepatchPlan), LifecycleError> {
    let plan = prepare_repatch(
        digest,
        history,
        track_id,
        voicebank_digest,
        phonology_digest,
        note_phonemes,
        targets,
        pin,
    )?;
    if plan.discards.is_empty() && plan.attaches.is_empty() {
        return Ok((history.clone(), plan));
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
    let next = history
        .run(
            execute_replay_default,
            &command,
            Some(pin),
            Some("repatch".to_owned()),
        )
        .map_err(LifecycleError::CommitFailed)?;
    Ok((next, plan))
}

pub fn replace_pin<Ph>(
    digest: &BaseDigest<'_>,
    history: &SvsHistory,
    track_id: &str,
    voicebank_digest: Option<&str>,
    phonology_digest: Option<&str>,
    note_phonemes: &NotePhonemes<'_, Ph>,
    patch_id: &str,
    new_patch_id: &str,
    new_payload: &PinPayload,
    pin: Option<NodeId>,
) -> Result<(SvsHistory, String, PayloadSchema), LifecycleError> {
    let track = history
        .present
        .fetch_track(track_id)
        .map_err(|_| LifecycleError::UnknownTrack(track_id.to_owned()))?;
    let old_patch = find_alive_patch(&track.patches, patch_id)
        .ok_or_else(|| LifecycleError::PatchNotAlive(patch_id.to_owned()))?;
    if !old_patch.semantics_implemented(&track.extras) {
        return Err(LifecycleError::MissingPinSemantics);
    }
    let channel = old_patch.pin_channel().ok_or_else(|| {
        LifecycleError::ChannelPayloadMismatch(PinChannel::Pitch, old_patch.payload.schema())
    })?;
    let old_descriptor = describe_payload(channel, &old_patch.payload)?;
    let new_descriptor = describe_payload(channel, new_payload)?;
    if !can_replace(old_descriptor.payload_schema, new_descriptor.payload_schema) {
        return if new_descriptor.payload_schema == PayloadSchema::ModelOutputV1 {
            Err(LifecycleError::OutputExtractionRequired)
        } else {
            Err(LifecycleError::OutputBoundaryViolation(
                old_descriptor.payload_schema,
                new_descriptor.payload_schema,
            ))
        };
    }
    let notes = track_notes(track);
    expressible(&notes, note_phonemes, &old_patch.note_id(), new_payload)?;
    let fresh_base = derive_base(
        track_id,
        &notes,
        voicebank_digest,
        phonology_digest,
        &old_patch.note_id(),
        &new_descriptor,
    )?;
    let replacement = sign_replacement(
        digest,
        &fresh_base,
        old_patch,
        new_patch_id,
        new_payload.clone(),
    );
    let command = SvsCommand::RepatchPatches {
        discards: vec![(
            track_id.to_owned(),
            patch_id.to_owned(),
            "replace_pin".to_owned(),
        )],
        patches: vec![replacement],
        label: "ReplacePin".to_owned(),
    };
    let next = history.run(
        execute_replay_default,
        &command,
        pin,
        Some("replace_pin".to_owned()),
    );
    match next {
        Ok(next) => Ok((next, new_patch_id.to_owned(), new_descriptor.payload_schema)),
        Err(HistoryError::StalePin { pin, current }) => Err(LifecycleError::StalePin {
            expected: pin,
            current,
        }),
        Err(error) => Err(LifecycleError::CommitFailed(error)),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::{
        editing::{
            track::{Delta, SideChanges, TrackKind},
            workspace::default_patch_id_minter,
        },
        temporal::op::Op,
    };

    fn coord(value: i64) -> Coord {
        Coord::from_integer(BigInt::from(value))
    }

    fn note(id: &str, start_tick: u64, end_tick: u64, melisma: bool) -> PinNote {
        PinNote {
            id: id.to_owned(),
            start_tick,
            end_tick,
            pitch: Pitch::Midi(coord(60)),
            lyric: Some("la".to_owned()),
            explicit_phonemes: None,
            melisma_flag: melisma,
        }
    }

    fn score(offset: i64) -> PinPayload {
        PinPayload::ScorePitchV2(vec![(BigInt::from(offset), Pitch::Midi(coord(60)))])
    }

    fn patch(id: &str, channel: PinChannel, payload: PinPayload) -> SvsPatch {
        mk_svs_patch(id, "vocal", "n1", channel, "old", payload, 0)
    }

    fn history(notes: &[PinNote], patches: &[SvsPatch]) -> SvsHistory {
        let track = Track::new(
            "vocal".to_owned(),
            TrackKind::Vocal,
            (),
            SvsExtras::default(),
        );
        let mut workspace =
            SvsWorkspace::empty("test".to_owned(), (), SvsExtras::default(), 480, None)
                .add_track(track)
                .unwrap();
        if !notes.is_empty() {
            let ops = notes
                .iter()
                .enumerate()
                .map(|(index, note)| Op::Insert {
                    id: note.id.clone(),
                    after_id: index.checked_sub(1).map(|index| notes[index].id.clone()),
                })
                .collect();
            let changes = SideChanges {
                elements: notes
                    .iter()
                    .map(|note| {
                        (
                            note.id.clone(),
                            Delta::Upsert(TrackElement::Content(note.clone())),
                        )
                    })
                    .collect(),
                span_snapshot: notes
                    .iter()
                    .map(|note| {
                        (
                            note.id.clone(),
                            Delta::Upsert((
                                Coord::from_integer(BigInt::from(note.start_tick)),
                                Coord::from_integer(BigInt::from(note.end_tick)),
                            )),
                        )
                    })
                    .collect(),
                patches_remove: Vec::new(),
                patches_add: Vec::new(),
            };
            workspace = workspace
                .apply_batches(
                    workspace.edit_version,
                    &[("vocal".to_owned(), ops, changes)],
                )
                .unwrap();
        }
        workspace = workspace
            .attach_patches(default_patch_id_minter, patches)
            .unwrap()
            .0;
        SvsHistory::new(workspace, 100, 100)
    }

    fn test_digest(base: &PinBase) -> String {
        match base {
            PinBase::ScoreRegionV1(base) => {
                format!("sr:{}:{}", base.track_id, base.note_id)
            }
            PinBase::PhonemeCorrespondenceV1(base) => format!(
                "co:{}:{}:{}:{}:{}",
                base.track_id,
                base.note_id,
                base.unit_head,
                base.members.len(),
                base.phonology_digest.as_deref().unwrap_or("")
            ),
        }
    }

    fn np_short(note_id: &str) -> Option<Vec<String>> {
        (note_id == "n1" || note_id == "n1b").then(|| vec!["a".to_owned()])
    }

    fn output_base() -> OutputBase {
        OutputBase {
            channel: OutputChannel::Pitch,
            start_frame: BigInt::from(0),
            end_frame: BigInt::from(1),
            frame_rate: coord(100),
            segments: Vec::new(),
            values: PacketValues::Pitch(vec![coord(60)]),
        }
    }

    #[test]
    fn describe_payload_obeys_the_complete_channel_matrix() {
        let payloads = vec![
            score(0),
            PinPayload::PitchOffsetV2(Vec::new()),
            PinPayload::PitchCurveV2(Vec::new()),
            PinPayload::PhonemeDurationV2(Vec::new()),
            PinPayload::ModelOutputV1 {
                channel: OutputChannel::Pitch,
                payload: OutputPayload::Pitch(Vec::new()),
                feature: None,
            },
            PinPayload::ModelOutputV1 {
                channel: OutputChannel::Duration,
                payload: OutputPayload::Duration(Vec::new()),
                feature: None,
            },
        ];
        for channel in [
            PinChannel::Pitch,
            PinChannel::PitchOffset,
            PinChannel::Duration,
        ] {
            for payload in &payloads {
                let accepted = matches!(
                    (channel, payload),
                    (PinChannel::Pitch, PinPayload::ScorePitchV2(_))
                        | (PinChannel::PitchOffset, PinPayload::PitchOffsetV2(_))
                        | (PinChannel::Pitch, PinPayload::PitchCurveV2(_))
                        | (PinChannel::Duration, PinPayload::PhonemeDurationV2(_))
                        | (
                            PinChannel::Pitch,
                            PinPayload::ModelOutputV1 {
                                channel: OutputChannel::Pitch,
                                payload: OutputPayload::Pitch(_),
                                ..
                            }
                        )
                        | (
                            PinChannel::Duration,
                            PinPayload::ModelOutputV1 {
                                channel: OutputChannel::Duration,
                                payload: OutputPayload::Duration(_),
                                feature: None,
                            }
                        )
                );
                assert_eq!(describe_payload(channel, payload).is_ok(), accepted);
            }
        }
        let featured = PinPayload::ModelOutputV1 {
            channel: OutputChannel::Pitch,
            payload: OutputPayload::Pitch(Vec::new()),
            feature: Some(Box::new((output_base(), coord(1)))),
        };
        assert!(describe_payload(PinChannel::Pitch, &featured).is_ok());
        let PinPayload::ModelOutputV1 {
            payload, feature, ..
        } = featured
        else {
            unreachable!()
        };
        assert_eq!(
            describe_payload(
                PinChannel::Duration,
                &PinPayload::ModelOutputV1 {
                    channel: OutputChannel::Duration,
                    payload: OutputPayload::Duration(Vec::new()),
                    feature,
                },
            ),
            Err(LifecycleError::ChannelPayloadMismatch(
                PinChannel::Duration,
                PayloadSchema::ModelOutputV1,
            ))
        );
        assert_eq!(payload, OutputPayload::Pitch(Vec::new()));
    }

    #[test]
    fn lifecycle_errors_follow_the_specified_priority() {
        assert_eq!(
            derive_base(
                "vocal",
                &[],
                Some("vb"),
                None,
                "missing",
                &describe(PayloadSchema::PhonemeDurationV2),
            ),
            Err(LifecycleError::MissingPhonologyDigest("vocal".to_owned()))
        );
        let reference = SegmentRef {
            unit: "wrong".to_owned(),
            member: 9,
            index: 99,
        };
        assert_eq!(
            expressible(
                &[note("n1", 0, 480, false)],
                &np_short,
                "n1",
                &PinPayload::PhonemeDurationV2(vec![SegmentDuration {
                    segment: reference,
                    duration_tick: BigInt::from(0),
                }]),
            ),
            Err(LifecycleError::InvalidDurationValue(BigInt::from(0)))
        );

        let foreign = SvsPatch {
            track_id: "other".to_owned(),
            ..patch("p", PinChannel::Pitch, score(999))
        };
        let extras = SvsExtras {
            unimplemented: vec!["p".to_owned()],
            ..Default::default()
        };
        assert_eq!(
            plan_repatch_one(
                &test_digest,
                "vocal",
                &[note("n1", 0, 480, false)],
                None,
                None,
                &np_short,
                &foreign,
                "fresh",
                &extras,
            ),
            Err(LifecycleError::WrongTrack {
                expected: "vocal".to_owned(),
                actual: "other".to_owned(),
            })
        );

        let resolved = ResolvedPin {
            patch_id: "p".to_owned(),
            channel: PinChannel::Pitch,
            note_id: "n1".to_owned(),
            descriptor: describe(PayloadSchema::ScorePitchV2),
            base_digest: "old".to_owned(),
            anchor_version: 1,
            payload: PinPayload::ModelOutputV1 {
                channel: OutputChannel::Pitch,
                payload: OutputPayload::Pitch(Vec::new()),
                feature: None,
            },
        };
        assert_eq!(
            lower_one(&[note("n1", 0, 480, false)], &[], &resolved),
            Err(LifecycleError::DescriptorMismatch(
                PayloadSchema::ScorePitchV2
            ))
        );
    }

    #[test]
    fn redirect_recheck_failure_preserves_the_original_first_error() {
        let notes = vec![note("n1", 0, 480, false), note("n1b", 720, 960, true)];
        let original = SegmentRef {
            unit: "n1".to_owned(),
            member: 1,
            index: 0,
        };
        let payload = PinPayload::PhonemeDurationV2(vec![
            SegmentDuration {
                segment: original.clone(),
                duration_tick: BigInt::from(96),
            },
            SegmentDuration {
                segment: SegmentRef {
                    index: 2,
                    ..original.clone()
                },
                duration_tick: BigInt::from(96),
            },
        ]);
        assert_eq!(
            expressible_or_redirect(&notes, &np_short, "n1b", &payload),
            Err(LifecycleError::SegmentRefMismatch {
                note_id: "n1b".to_owned(),
                reference: original,
            })
        );
        assert_eq!(
            expressible_or_redirect(&notes, &np_short, "n1", &score(999)),
            Err(LifecycleError::PitchOffsetOutOfRange {
                note_id: "n1".to_owned(),
                offset: BigInt::from(999),
                span: BigInt::from(480),
            })
        );
    }

    #[test]
    fn repatch_commit_failure_is_atomic_even_after_all_plans_succeed() {
        let notes = [note("n1", 0, 480, false)];
        let patches = [
            patch("p1", PinChannel::Pitch, score(0)),
            patch("p2", PinChannel::Pitch, score(1)),
        ];
        let history = history(&notes, &patches);
        let original = history.clone();
        let result = run_repatch(
            &test_digest,
            &history,
            "vocal",
            None,
            None,
            &np_short,
            &[
                ("p1".to_owned(), "same".to_owned()),
                ("p2".to_owned(), "same".to_owned()),
            ],
            0,
        );
        assert_eq!(
            result,
            Err(LifecycleError::CommitFailed(HistoryError::ExecFailed(
                WorkspaceError::TrackInvalid(
                    "vocal".to_owned(),
                    crate::editing::track::TrackError::DuplicatePatchId("same".to_owned()),
                ),
            )))
        );
        assert_eq!(history, original);
        assert_eq!(history.seq, 0);
        assert_eq!(
            history.present.fetch_track("vocal").unwrap().patches,
            patches
        );
    }

    #[test]
    fn replacement_cannot_cross_from_a_model_output_source() {
        let output = patch(
            "out",
            PinChannel::Pitch,
            PinPayload::ModelOutputV1 {
                channel: OutputChannel::Pitch,
                payload: OutputPayload::Pitch(Vec::new()),
                feature: None,
            },
        );
        let history = history(&[note("n1", 0, 480, false)], &[output]);
        assert_eq!(
            replace_pin(
                &test_digest,
                &history,
                "vocal",
                None,
                None,
                &np_short,
                "out",
                "ordinary",
                &score(0),
                None,
            ),
            Err(LifecycleError::OutputBoundaryViolation(
                PayloadSchema::ModelOutputV1,
                PayloadSchema::ScorePitchV2,
            ))
        );
        assert_eq!(history.seq, 0);
    }

    #[test]
    fn static_transport_veto_skips_identity_and_model_callbacks() {
        let calls = Cell::new(0);
        let digest = |_: &PinBase| {
            calls.set(calls.get() + 1);
            "unexpected".to_owned()
        };
        let outcome = checked_probe(
            &digest,
            "vocal",
            &[note("n1", 0, 480, false)],
            None,
            None,
            &[patch("dead", PinChannel::Pitch, score(999))],
            &ProbeInput {
                model_errors: vec!["model failed".to_owned()],
            },
            &Space {
                ids: Vec::new(),
                seen: Vec::new(),
                version: 0,
                base_version: 0,
                log: Vec::new(),
            },
            &SvsExtras::default(),
        );
        assert!(matches!(
            outcome,
            CheckOutcome::Failed(ref issues)
                if issues.len() == 1 && issues[0].stage == CheckStage::Static
        ));
        assert_eq!(calls.get(), 0);
    }

    #[test]
    fn unsupported_support_version_is_not_a_digest_mismatch() {
        let calls = Cell::new(0);
        let digest = |_: &PinBase| {
            calls.set(calls.get() + 1);
            "unexpected".to_owned()
        };
        let old = SvsPatch {
            anchor_version: 99,
            ..patch("p", PinChannel::Pitch, score(0))
        };
        assert_eq!(
            inspect_support(
                &digest,
                "vocal",
                &[note("n1", 0, 480, false)],
                None,
                None,
                &old,
            ),
            Err(LifecycleError::AnchorFailed(
                AnchorError::UnsupportedVersion(SCORE_REGION_ANCHOR_KEY.to_owned(), 99),
            ))
        );
        assert_eq!(calls.get(), 0);
    }
}
