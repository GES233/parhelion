//! Pin 生命周期编排：底料、可表达性、lowering、检查、重挂与替换。
//!
//! 所有外部能力都通过显式回调传入；本模块不读取进程、全局状态或运行时。

// 公共入口逐项对应 Lean 真值源的显式参数，不把语义上下文藏进全局状态。
#![allow(clippy::too_many_arguments, clippy::result_large_err)]

use std::sync::Arc;

use num_bigint::BigInt;

use crate::{
    editing::{
        command::{Command, execute_replay_default},
        track::{DeadReason, EditPatch, Track, TrackElement},
        workspace::{Workspace, WorkspaceError},
    },
    generic::curve_channel::RegistryError,
    history::{History, HistoryError, NodeId},
    instances::{
        duration_curve::duration_spec,
        pitch_curve::{pitch_offset_spec, pitch_spec},
    },
    output::{default_output_stages, lookup_stage_spec},
    phonology::{
        phonology_ref::{SegmentRef, members_of_unit},
        syllable::{Membership, SyllableItem, derive_groups},
    },
    pin::{
        Descriptor, PhonemeCorrespondenceV1, PinNote, ScoreRegionV1, base_schema, can_replace,
        derive_phoneme_correspondence_v1, derive_score_region_v1, payload_schema,
    },
    pin_binding::{Evidence, inspect_aligned},
    pitch::Pitch,
    temporal::{
        anchor::{Anchor, Ordinal},
        coord::Coord,
        space::Space,
        warp::Warp,
    },
};

pub use crate::pin::{
    BaseSchema, Carrier, PayloadSchema, model_output_descriptor, phoneme_duration_descriptor,
    pitch_curve_descriptor, pitch_offset_descriptor, score_pitch_descriptor,
};

pub const SUPPORT_ANCHOR_VERSION: u64 = 1;
pub const SCORE_REGION_ANCHOR_KEY: &str = "svs.scoreRegionV1";
pub const PHONEME_CORRESPONDENCE_ANCHOR_KEY: &str = "svs.phonemeCorrespondenceV1";

pub type PinChannel = String;

pub mod pin_channel {
    pub const PITCH: &str = "pitch";
    pub const PITCH_OFFSET: &str = "pitch_offset";
    pub const DURATION: &str = "duration";
}

pub type OutputChannel = String;

pub mod output_channel {
    pub const DURATION: &str = "duration";
    pub const PITCH: &str = "pitch";
}

pub fn curve_registry_error(error: RegistryError) -> LifecycleError {
    match error {
        RegistryError::UnknownChannel(channel) => LifecycleError::UnknownChannel(channel),
        RegistryError::DuplicateChannel(channel) => LifecycleError::DuplicateChannel(channel),
        RegistryError::UnsupportedPayload => LifecycleError::UnsupportedPayload,
    }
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
pub struct OutputBase<Values = PacketValues> {
    pub channel: OutputChannel,
    pub start_frame: BigInt,
    pub end_frame: BigInt,
    pub frame_rate: Coord,
    pub segments: Vec<SegmentShape>,
    pub values: Values,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutputPin<Values = PacketValues, Payload = OutputPayload> {
    pub patch_id: Option<String>,
    pub channel: OutputChannel,
    pub base_digest: String,
    pub payload: Payload,
    pub feature: Option<Box<(OutputBase<Values>, Coord)>>,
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
            Self::ScorePitchV2(_) => payload_schema::SCORE_PITCH_V2,
            Self::PitchOffsetV2(_) => payload_schema::PITCH_OFFSET_V2,
            Self::PitchCurveV2(_) => payload_schema::PITCH_CURVE_V2,
            Self::PhonemeDurationV2(_) => payload_schema::PHONEME_DURATION_V2,
            Self::ModelOutputV1 { .. } => payload_schema::MODEL_OUTPUT_V1,
        }
        .to_owned()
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
            Self::ScoreRegionV1(_) => base_schema::SCORE_REGION_V1,
            Self::PhonemeCorrespondenceV1(_) => base_schema::PHONEME_CORRESPONDENCE_V1,
        }
        .to_owned()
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
    pub seam: Option<crate::seam::TrackSeam>,
}

pub type SvsWorkspace = Workspace<PinNote, (), SvsExtras, PinPayload>;
pub type SvsTrack = Track<PinNote, (), SvsExtras, PinPayload>;
pub type SvsPatch = EditPatch<PinPayload>;
pub type SvsCommand = Command<PinNote, (), SvsExtras, PinPayload>;
pub type SvsHistory = History<SvsWorkspace, SvsCommand>;

pub trait SvsPatchExt {
    fn pin_channel(&self) -> Option<PinChannel>;
    fn semantics_implemented(&self, extras: &SvsExtras) -> bool;
}

impl SvsPatchExt for EditPatch<PinPayload> {
    fn pin_channel(&self) -> Option<PinChannel> {
        Some(self.channel.clone())
    }

    fn semantics_implemented(&self, extras: &SvsExtras) -> bool {
        !extras.unimplemented.contains(&self.pid())
    }
}

pub fn svs_pin_channel(patch: &SvsPatch) -> PinChannel {
    patch.channel.clone()
}

pub fn mk_svs_patch(
    id: &str,
    track_id: &str,
    note_id: &str,
    channel: impl Into<String>,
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
        channel: channel.into(),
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
    UnknownChannel(String),
    DuplicateChannel(String),
    UnsupportedPayload,
    UnknownBaseSchema(BaseSchema),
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

fn no_phoneme_length(_: &str) -> Option<usize> {
    None
}

fn no_segment_start(_: &SegmentRef) -> Option<Coord> {
    None
}

pub struct CurveChannelContext<'a> {
    pub track_id: String,
    pub notes: Vec<PinNote>,
    pub voicebank_digest: Option<String>,
    pub phonology_digest: Option<String>,
    pub phoneme_length: &'a dyn Fn(&str) -> Option<usize>,
    pub warp: Warp,
    pub start_of: &'a dyn Fn(&SegmentRef) -> Option<Coord>,
    pub patch_id: String,
    pub base_digest: String,
    pub anchor_version: u64,
}

impl<'a> Default for CurveChannelContext<'a> {
    fn default() -> Self {
        Self {
            track_id: String::new(),
            notes: Vec::new(),
            voicebank_digest: None,
            phonology_digest: None,
            phoneme_length: &no_phoneme_length,
            warp: Warp::Identity,
            start_of: &no_segment_start,
            patch_id: String::new(),
            base_digest: String::new(),
            anchor_version: SUPPORT_ANCHOR_VERSION,
        }
    }
}

impl Clone for CurveChannelContext<'_> {
    fn clone(&self) -> Self {
        Self {
            track_id: self.track_id.clone(),
            notes: self.notes.clone(),
            voicebank_digest: self.voicebank_digest.clone(),
            phonology_digest: self.phonology_digest.clone(),
            phoneme_length: self.phoneme_length,
            warp: self.warp.clone(),
            start_of: self.start_of,
            patch_id: self.patch_id.clone(),
            base_digest: self.base_digest.clone(),
            anchor_version: self.anchor_version,
        }
    }
}

pub type SpecMatches = Arc<dyn Fn(&PinPayload) -> bool>;
pub type SpecDescribe = Arc<dyn Fn(&PinPayload) -> Result<Descriptor, LifecycleError>>;
pub type SpecDeriveBase =
    Arc<dyn Fn(&CurveChannelContext<'_>, &str, &Descriptor) -> Result<PinBase, LifecycleError>>;
pub type SpecExpressible =
    Arc<dyn Fn(&CurveChannelContext<'_>, &str, &PinPayload) -> Result<(), LifecycleError>>;
pub type SpecRedirect =
    Arc<dyn Fn(&CurveChannelContext<'_>, &str, &PinPayload) -> Option<PinPayload>>;
pub type SpecLower = Arc<
    dyn Fn(&CurveChannelContext<'_>, &str, &PinPayload) -> Result<LoweredPayload, LifecycleError>,
>;
pub type SpecMergeBucket = Arc<
    dyn Fn(
        &[(String, LoweredPayload)],
        &str,
        &LoweredPayload,
    ) -> Result<Vec<(String, LoweredPayload)>, LifecycleError>,
>;
pub type SpecProjectFrames = Arc<
    dyn Fn(
        &CurveChannelContext<'_>,
        &str,
        &PinPayload,
    ) -> Result<Vec<FrameIntent>, ProjectionFailure>,
>;

pub struct SvsCurveSpec {
    pub id: PinChannel,
    pub matches: SpecMatches,
    pub describe: SpecDescribe,
    pub derive_base: SpecDeriveBase,
    pub support_anchor_key: String,
    pub expressible: SpecExpressible,
    pub redirect: SpecRedirect,
    pub lower: SpecLower,
    pub merge_bucket: SpecMergeBucket,
    pub project_frames: SpecProjectFrames,
    pub requires_probe: bool,
    pub is_model_output: Arc<dyn Fn(&PinPayload) -> bool>,
}

impl Clone for SvsCurveSpec {
    fn clone(&self) -> Self {
        Self {
            id: self.id.clone(),
            matches: self.matches.clone(),
            describe: self.describe.clone(),
            derive_base: self.derive_base.clone(),
            support_anchor_key: self.support_anchor_key.clone(),
            expressible: self.expressible.clone(),
            redirect: self.redirect.clone(),
            lower: self.lower.clone(),
            merge_bucket: self.merge_bucket.clone(),
            project_frames: self.project_frames.clone(),
            requires_probe: self.requires_probe,
            is_model_output: self.is_model_output.clone(),
        }
    }
}

impl std::fmt::Debug for SvsCurveSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SvsCurveSpec")
            .field("id", &self.id)
            .field("support_anchor_key", &self.support_anchor_key)
            .field("requires_probe", &self.requires_probe)
            .finish()
    }
}

pub type BaseProvider =
    Arc<dyn Fn(&CurveChannelContext<'_>, &str) -> Result<PinBase, LifecycleError>>;

pub fn assoc_lookup<'a, K: PartialEq, V>(xs: &'a [(K, V)], key: &K) -> Option<&'a V> {
    xs.iter()
        .find(|(candidate, _)| candidate == key)
        .map(|(_, v)| v)
}

pub fn assoc_put<K: PartialEq + Clone, V: Clone>(xs: &[(K, V)], key: K, value: V) -> Vec<(K, V)> {
    let mut out = xs.to_vec();
    if let Some((_, current)) = out.iter_mut().find(|(candidate, _)| *candidate == key) {
        *current = value;
    } else {
        out.push((key, value));
    }
    out
}

pub fn lookup_bucket<Target: Clone, Lowered: Clone>(
    buckets: &[(String, Vec<(Target, Lowered)>)],
    channel: &str,
) -> Vec<(Target, Lowered)> {
    assoc_lookup(buckets, &channel.to_owned())
        .cloned()
        .unwrap_or_default()
}

pub fn resolve_spec<'a>(
    channels: &'a [SvsCurveSpec],
    channel: &str,
) -> Result<&'a SvsCurveSpec, LifecycleError> {
    let mut matching = channels.iter().filter(|spec| spec.id == channel);
    let Some(first) = matching.next() else {
        return Err(LifecycleError::UnknownChannel(channel.to_owned()));
    };
    if matching.next().is_some() {
        return Err(LifecycleError::DuplicateChannel(channel.to_owned()));
    }
    Ok(first)
}

pub fn find_for_payload<'a>(
    channels: &'a [SvsCurveSpec],
    payload: &PinPayload,
) -> Result<&'a SvsCurveSpec, LifecycleError> {
    let mut matching = channels.iter().filter(|spec| (spec.matches)(payload));
    let Some(first) = matching.next() else {
        return Err(LifecycleError::UnsupportedPayload);
    };
    if matching.next().is_some() {
        return Err(LifecycleError::DuplicateChannel(first.id.clone()));
    }
    Ok(first)
}

pub fn default_curve_channels() -> Vec<SvsCurveSpec> {
    vec![pitch_spec(), pitch_offset_spec(), duration_spec()]
}

pub fn output_matches_pin_channel(pin_ch: impl AsRef<str>, out_ch: impl AsRef<str>) -> bool {
    output_matches_pin_channel_with_stages(pin_ch, out_ch, &default_output_stages())
}

pub fn output_matches_pin_channel_with_stages(
    pin_ch: impl AsRef<str>,
    out_ch: impl AsRef<str>,
    stages: &[crate::output::OutputStageSpec<PacketValues, OutputPayload>],
) -> bool {
    lookup_stage_spec(stages, out_ch.as_ref())
        .and_then(|spec| spec.pin_channel.as_deref())
        .is_some_and(|pin| pin == pin_ch.as_ref())
}

pub fn describe_payload(
    channel: impl AsRef<str>,
    payload: &PinPayload,
) -> Result<Descriptor, LifecycleError> {
    describe_payload_with_channels(channel, payload, &default_curve_channels())
}

pub fn describe_payload_with_channels(
    channel: impl AsRef<str>,
    payload: &PinPayload,
    channels: &[SvsCurveSpec],
) -> Result<Descriptor, LifecycleError> {
    let spec = resolve_spec(channels, channel.as_ref())?;
    (spec.describe)(payload)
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

pub fn derive_base_with(
    providers: &[(BaseSchema, BaseProvider)],
    ctx: &CurveChannelContext<'_>,
    note_id: &str,
    desc: &Descriptor,
) -> Result<PinBase, LifecycleError> {
    match providers
        .iter()
        .find(|(schema, _)| *schema == desc.base_schema)
    {
        Some((_, derive)) => derive(ctx, note_id),
        None => Err(LifecycleError::UnknownBaseSchema(desc.base_schema.clone())),
    }
}

pub fn default_base_providers() -> Vec<(BaseSchema, BaseProvider)> {
    vec![
        (
            base_schema::SCORE_REGION_V1.to_owned(),
            Arc::new(|ctx: &CurveChannelContext<'_>, note_id: &str| {
                find_note(&ctx.notes, note_id)
                    .map(|note| PinBase::ScoreRegionV1(derive_score_region_v1(&ctx.track_id, note)))
                    .ok_or_else(|| LifecycleError::UnknownNote(note_id.to_owned()))
            }),
        ),
        (
            base_schema::PHONEME_CORRESPONDENCE_V1.to_owned(),
            Arc::new(|ctx: &CurveChannelContext<'_>, note_id: &str| {
                ensure_phonology_digest(
                    &ctx.track_id,
                    ctx.voicebank_digest.as_deref(),
                    ctx.phonology_digest.as_deref(),
                )?;
                let memberships = memberships_of(&ctx.notes);
                match (
                    find_note(&ctx.notes, note_id),
                    find_membership(&memberships, note_id),
                ) {
                    (Some(note), Some(membership)) => {
                        let member_ids = members_of_unit(&membership.head_id, &memberships)
                            .into_iter()
                            .map(|membership| membership.id)
                            .collect::<Vec<_>>();
                        let members = member_ids
                            .iter()
                            .filter_map(|id| find_note(&ctx.notes, id))
                            .cloned()
                            .collect::<Vec<_>>();
                        Ok(PinBase::PhonemeCorrespondenceV1(
                            derive_phoneme_correspondence_v1(
                                &ctx.track_id,
                                note,
                                membership,
                                &members,
                                ctx.phonology_digest.clone(),
                            ),
                        ))
                    }
                    _ => Err(LifecycleError::UnknownNote(note_id.to_owned())),
                }
            }),
        ),
        (
            base_schema::MODEL_OUTPUT_BASE_V1.to_owned(),
            Arc::new(|_: &CurveChannelContext<'_>, _: &str| {
                Err(LifecycleError::OutputExtractionRequired)
            }),
        ),
    ]
}

pub fn derive_base(
    track_id: &str,
    notes: &[PinNote],
    voicebank_digest: Option<&str>,
    phonology_digest: Option<&str>,
    note_id: &str,
    descriptor: &Descriptor,
) -> Result<PinBase, LifecycleError> {
    let ctx = CurveChannelContext {
        track_id: track_id.to_owned(),
        notes: notes.to_vec(),
        voicebank_digest: voicebank_digest.map(str::to_owned),
        phonology_digest: phonology_digest.map(str::to_owned),
        ..Default::default()
    };
    derive_base_with(&default_base_providers(), &ctx, note_id, descriptor)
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
            descriptor.base_schema.clone(),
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

pub fn check_pitch_offsets(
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

pub fn check_duration_v2_length(
    note_id: &str,
    membership: &Membership,
    seq_len: u64,
    values: &[SegmentDuration],
) -> Result<(), LifecycleError> {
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
        if value.segment.index >= seq_len {
            return Err(LifecycleError::PhonemeIndexOutOfRange {
                index: value.segment.index,
                len: seq_len,
            });
        }
    }
    Ok(())
}

pub fn frame_at_warp(warp: &Warp, tick: &Coord) -> Result<Coord, ProjectionFailure> {
    warp.eval_at(tick)
        .ok_or_else(|| ProjectionFailure::Uncovered(tick.clone()))
}

pub fn put_curve_bucket(
    channel: &str,
    bucket: &[(String, LoweredPayload)],
    target: &str,
    value: &LoweredPayload,
) -> Result<Vec<(String, LoweredPayload)>, LifecycleError> {
    if let Some((_, previous)) = bucket.iter().find(|(id, _)| id == target)
        && (previous.is_model_output() || value.is_model_output())
    {
        return Err(LifecycleError::AmbiguousOutputPins(
            channel.to_owned(),
            target.to_owned(),
        ));
    }
    Ok(assoc_put(bucket, target.to_owned(), value.clone()))
}

pub fn expressible<Ph>(
    notes: &[PinNote],
    note_phonemes: &NotePhonemes<'_, Ph>,
    note_id: &str,
    payload: &PinPayload,
) -> Result<(), LifecycleError> {
    expressible_with_channels(
        notes,
        note_phonemes,
        note_id,
        payload,
        &default_curve_channels(),
    )
}

pub fn expressible_with_channels<Ph>(
    notes: &[PinNote],
    note_phonemes: &NotePhonemes<'_, Ph>,
    note_id: &str,
    payload: &PinPayload,
    channels: &[SvsCurveSpec],
) -> Result<(), LifecycleError> {
    let length = |id: &str| note_phonemes(id).map(|seq| seq.len());
    let ctx = CurveChannelContext {
        notes: notes.to_vec(),
        phoneme_length: &length,
        ..Default::default()
    };
    let spec = find_for_payload(channels, payload)?;
    (spec.expressible)(&ctx, note_id, payload)
}

/// 按 `channel` 解析 spec 检查可表达性，避免共用 `PitchOffsetV2` 载荷的自定义通道触发 `DuplicateChannel`。
pub fn expressible_on_channel<Ph>(
    notes: &[PinNote],
    note_phonemes: &NotePhonemes<'_, Ph>,
    channel: &str,
    note_id: &str,
    payload: &PinPayload,
    channels: &[SvsCurveSpec],
) -> Result<(), LifecycleError> {
    let length = |id: &str| note_phonemes(id).map(|seq| seq.len());
    let ctx = CurveChannelContext {
        notes: notes.to_vec(),
        phoneme_length: &length,
        ..Default::default()
    };
    let spec = resolve_spec(channels, channel)?;
    (spec.expressible)(&ctx, note_id, payload)
}

pub fn redirect_payload(
    notes: &[PinNote],
    note_id: &str,
    payload: &PinPayload,
) -> Option<PinPayload> {
    redirect_payload_with_channels(notes, note_id, payload, &default_curve_channels())
}

pub fn redirect_payload_with_channels(
    notes: &[PinNote],
    note_id: &str,
    payload: &PinPayload,
    channels: &[SvsCurveSpec],
) -> Option<PinPayload> {
    let ctx = CurveChannelContext {
        notes: notes.to_vec(),
        ..Default::default()
    };
    let spec = find_for_payload(channels, payload).ok()?;
    (spec.redirect)(&ctx, note_id, payload)
}

pub fn expressible_or_redirect<Ph>(
    notes: &[PinNote],
    note_phonemes: &NotePhonemes<'_, Ph>,
    note_id: &str,
    payload: &PinPayload,
) -> Result<(PinPayload, bool), LifecycleError> {
    expressible_or_redirect_with_channels(
        notes,
        note_phonemes,
        note_id,
        payload,
        &default_curve_channels(),
    )
}

pub fn expressible_or_redirect_with_channels<Ph>(
    notes: &[PinNote],
    note_phonemes: &NotePhonemes<'_, Ph>,
    note_id: &str,
    payload: &PinPayload,
    channels: &[SvsCurveSpec],
) -> Result<(PinPayload, bool), LifecycleError> {
    let length = |id: &str| note_phonemes(id).map(|seq| seq.len());
    let ctx = CurveChannelContext {
        notes: notes.to_vec(),
        phoneme_length: &length,
        ..Default::default()
    };
    let spec = find_for_payload(channels, payload)?;
    match (spec.expressible)(&ctx, note_id, payload) {
        Ok(()) => Ok((payload.clone(), false)),
        Err(first_err) => match (spec.redirect)(&ctx, note_id, payload) {
            None => Err(first_err),
            Some(rewritten) => match (spec.expressible)(&ctx, note_id, &rewritten) {
                Ok(()) => Ok((rewritten, true)),
                Err(_) => Err(first_err),
            },
        },
    }
}

/// 按 `channel` 解析 spec 做可表达性或重定向，避免共用 `PitchOffsetV2` 载荷的自定义通道触发 `DuplicateChannel`。
pub fn expressible_or_redirect_on_channel<Ph>(
    notes: &[PinNote],
    note_phonemes: &NotePhonemes<'_, Ph>,
    channel: &str,
    note_id: &str,
    payload: &PinPayload,
    channels: &[SvsCurveSpec],
) -> Result<(PinPayload, bool), LifecycleError> {
    let length = |id: &str| note_phonemes(id).map(|seq| seq.len());
    let ctx = CurveChannelContext {
        notes: notes.to_vec(),
        phoneme_length: &length,
        ..Default::default()
    };
    let spec = resolve_spec(channels, channel)?;
    match (spec.expressible)(&ctx, note_id, payload) {
        Ok(()) => Ok((payload.clone(), false)),
        Err(first_err) => match (spec.redirect)(&ctx, note_id, payload) {
            None => Err(first_err),
            Some(rewritten) => match (spec.expressible)(&ctx, note_id, &rewritten) {
                Ok(()) => Ok((rewritten, true)),
                Err(_) => Err(first_err),
            },
        },
    }
}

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
    project_intent_with_channels(
        warp,
        notes,
        note_phonemes,
        start_of,
        note_id,
        payload,
        &default_curve_channels(),
    )
}

pub fn project_intent_with_channels<Ph>(
    warp: &Warp,
    notes: &[PinNote],
    note_phonemes: &NotePhonemes<'_, Ph>,
    start_of: &dyn Fn(&SegmentRef) -> Option<Coord>,
    note_id: &str,
    payload: &PinPayload,
    channels: &[SvsCurveSpec],
) -> Result<Vec<FrameIntent>, ProjectionFailure> {
    let (effective, _) =
        expressible_or_redirect_with_channels(notes, note_phonemes, note_id, payload, channels)
            .map_err(ProjectionFailure::Invalid)?;
    let length = |id: &str| note_phonemes(id).map(|seq| seq.len());
    let ctx = CurveChannelContext {
        notes: notes.to_vec(),
        phoneme_length: &length,
        warp: warp.clone(),
        start_of,
        ..Default::default()
    };
    let spec = find_for_payload(channels, &effective).map_err(ProjectionFailure::Invalid)?;
    (spec.project_frames)(&ctx, note_id, &effective)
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
    ValuePoints(PinChannel, Vec<(BigInt, Coord)>),
}

impl LoweredPayload {
    pub fn is_model_output(&self) -> bool {
        matches!(self, Self::ModelOutput(_))
    }
}

pub type BucketMap = Vec<(PinChannel, Vec<(String, LoweredPayload)>)>;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LoweredPins {
    pub buckets: BucketMap,
}

impl LoweredPins {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn sort_buckets(&mut self) {
        self.buckets.sort_by(|a, b| a.0.cmp(&b.0));
    }

    pub fn sorted_buckets(mut buckets: BucketMap) -> BucketMap {
        buckets.sort_by(|a, b| a.0.cmp(&b.0));
        buckets
    }

    pub fn for_channel(&self, ch: &str) -> Vec<(String, LoweredPayload)> {
        lookup_bucket(&self.buckets, ch)
    }

    pub fn pitch(&self) -> Vec<(String, LoweredPayload)> {
        self.for_channel(pin_channel::PITCH)
    }

    pub fn pitch_offset(&self) -> Vec<(String, LoweredPayload)> {
        self.for_channel(pin_channel::PITCH_OFFSET)
    }

    pub fn duration(&self) -> Vec<(String, LoweredPayload)> {
        self.for_channel(pin_channel::DURATION)
    }
}

pub fn base_support_keys() -> Vec<(BaseSchema, String)> {
    vec![
        (
            base_schema::SCORE_REGION_V1.to_owned(),
            SCORE_REGION_ANCHOR_KEY.to_owned(),
        ),
        (
            base_schema::PHONEME_CORRESPONDENCE_V1.to_owned(),
            PHONEME_CORRESPONDENCE_ANCHOR_KEY.to_owned(),
        ),
    ]
}

pub fn lower_duration_v2_values(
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

pub fn lower_intent(
    notes: &[PinNote],
    memberships: &[Membership],
    note_id: &str,
    intent: &PinPayload,
) -> Result<LoweredPayload, LifecycleError> {
    lower_intent_with_channels(
        notes,
        memberships,
        note_id,
        intent,
        &default_curve_channels(),
    )
}

pub fn lower_intent_with_channels(
    notes: &[PinNote],
    _memberships: &[Membership],
    note_id: &str,
    intent: &PinPayload,
    channels: &[SvsCurveSpec],
) -> Result<LoweredPayload, LifecycleError> {
    if intent.is_model_output() {
        return Err(LifecycleError::OutputExtractionRequired);
    }
    let ctx = CurveChannelContext {
        notes: notes.to_vec(),
        ..Default::default()
    };
    let spec = find_for_payload(channels, intent)?;
    (spec.lower)(&ctx, note_id, intent)
}

pub fn lower_one(
    notes: &[PinNote],
    memberships: &[Membership],
    pin: &ResolvedPin,
) -> Result<LoweredPayload, LifecycleError> {
    lower_one_with_channels(notes, memberships, pin, &default_curve_channels())
}

pub fn lower_one_with_channels(
    notes: &[PinNote],
    _memberships: &[Membership],
    pin: &ResolvedPin,
    channels: &[SvsCurveSpec],
) -> Result<LoweredPayload, LifecycleError> {
    if pin.descriptor.payload_schema != pin.payload.schema() {
        return Err(LifecycleError::DescriptorMismatch(
            pin.descriptor.payload_schema.clone(),
        ));
    }
    let ctx = CurveChannelContext {
        notes: notes.to_vec(),
        patch_id: pin.patch_id.clone(),
        base_digest: pin.base_digest.clone(),
        anchor_version: pin.anchor_version,
        ..Default::default()
    };
    let spec = resolve_spec(channels, &pin.channel)?;
    (spec.lower)(&ctx, &pin.note_id, &pin.payload)
}

pub fn put_channel_pin(
    acc: &LoweredPins,
    channel: &str,
    note_id: &str,
    payload: LoweredPayload,
) -> Result<LoweredPins, LifecycleError> {
    put_channel_pin_with_channels(acc, channel, note_id, payload, &default_curve_channels())
}

pub fn put_channel_pin_with_channels(
    acc: &LoweredPins,
    channel: &str,
    note_id: &str,
    payload: LoweredPayload,
    channels: &[SvsCurveSpec],
) -> Result<LoweredPins, LifecycleError> {
    let spec = resolve_spec(channels, channel)?;
    let updated = (spec.merge_bucket)(&lookup_bucket(&acc.buckets, channel), note_id, &payload)?;
    let mut buckets = assoc_put(&acc.buckets, channel.to_owned(), updated);
    buckets.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(LoweredPins { buckets })
}

pub fn lower(resolved: &[ResolvedPin], notes: &[PinNote]) -> Result<LoweredPins, LifecycleError> {
    lower_with_channels(resolved, notes, &default_curve_channels())
}

pub fn lower_with_channels(
    resolved: &[ResolvedPin],
    notes: &[PinNote],
    channels: &[SvsCurveSpec],
) -> Result<LoweredPins, LifecycleError> {
    let memberships = memberships_of(notes);
    let mut lowered = LoweredPins::empty();
    for pin in resolved {
        let payload = lower_one_with_channels(notes, &memberships, pin, channels)?;
        lowered =
            put_channel_pin_with_channels(&lowered, &pin.channel, &pin.note_id, payload, channels)?;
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
    inspect_support_with_channels(
        digest,
        track_id,
        notes,
        voicebank_digest,
        phonology_digest,
        patch,
        &default_curve_channels(),
    )
}

pub fn inspect_support_with_channels(
    digest: &BaseDigest<'_>,
    track_id: &str,
    notes: &[PinNote],
    voicebank_digest: Option<&str>,
    phonology_digest: Option<&str>,
    patch: &SvsPatch,
    channels: &[SvsCurveSpec],
) -> Result<SupportEvidence, LifecycleError> {
    let channel = patch
        .pin_channel()
        .ok_or_else(|| LifecycleError::UnknownChannel(patch.channel.clone()))?;
    let descriptor = describe_payload_with_channels(&channel, &patch.payload, channels)?;
    if descriptor.base_schema == base_schema::MODEL_OUTPUT_BASE_V1 {
        return Err(LifecycleError::OutputExtractionRequired);
    }
    let key = assoc_lookup(&base_support_keys(), &descriptor.base_schema)
        .cloned()
        .ok_or_else(|| LifecycleError::UnknownBaseSchema(descriptor.base_schema.clone()))?;
    if patch.anchor_version != SUPPORT_ANCHOR_VERSION {
        return Err(LifecycleError::AnchorFailed(
            AnchorError::UnsupportedVersion(key, patch.anchor_version),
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
        expected,
        observed,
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
    adjudicate_one_with_channels(
        digest,
        track_id,
        notes,
        voicebank_digest,
        phonology_digest,
        patch,
        extras,
        &default_curve_channels(),
    )
}

pub fn adjudicate_one_with_channels(
    digest: &BaseDigest<'_>,
    track_id: &str,
    notes: &[PinNote],
    voicebank_digest: Option<&str>,
    phonology_digest: Option<&str>,
    patch: &SvsPatch,
    extras: &SvsExtras,
    channels: &[SvsCurveSpec],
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
    match inspect_support_with_channels(
        digest,
        track_id,
        notes,
        voicebank_digest,
        phonology_digest,
        patch,
        channels,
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
    adjudicate_with_channels(
        digest,
        track_id,
        notes,
        voicebank_digest,
        phonology_digest,
        patches,
        extras,
        &default_curve_channels(),
    )
}

pub fn adjudicate_with_channels(
    digest: &BaseDigest<'_>,
    track_id: &str,
    notes: &[PinNote],
    voicebank_digest: Option<&str>,
    phonology_digest: Option<&str>,
    patches: &[SvsPatch],
    extras: &SvsExtras,
    channels: &[SvsCurveSpec],
) -> Vec<CheckIssue> {
    patches
        .iter()
        .filter_map(|patch| {
            adjudicate_one_with_channels(
                digest,
                track_id,
                notes,
                voicebank_digest,
                phonology_digest,
                patch,
                extras,
                channels,
            )
        })
        .collect()
}

pub fn resolve_pins(
    track_id: &str,
    patches: &[SvsPatch],
    extras: &SvsExtras,
) -> Result<Vec<ResolvedPin>, CheckIssue> {
    resolve_pins_with_channels(track_id, patches, extras, &default_curve_channels())
}

// 错误值直接保留完整检查证据，不为缩减 Err 尺寸而丢失定位字段。
#[allow(clippy::result_large_err)]
pub fn resolve_pins_with_channels(
    track_id: &str,
    patches: &[SvsPatch],
    extras: &SvsExtras,
    channels: &[SvsCurveSpec],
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
        let channel = patch
            .pin_channel()
            .ok_or_else(|| issue(LifecycleError::UnknownChannel(patch.channel.clone())))?;
        let descriptor =
            describe_payload_with_channels(&channel, &patch.payload, channels).map_err(&issue)?;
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
    checked_probe_with_channels(
        digest,
        track_id,
        notes,
        voicebank_digest,
        phonology_digest,
        patches,
        probe,
        space,
        extras,
        &default_curve_channels(),
    )
}

pub fn checked_probe_with_channels(
    digest: &BaseDigest<'_>,
    track_id: &str,
    notes: &[PinNote],
    voicebank_digest: Option<&str>,
    phonology_digest: Option<&str>,
    patches: &[SvsPatch],
    probe: &ProbeInput,
    space: &Space<String>,
    extras: &SvsExtras,
    channels: &[SvsCurveSpec],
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
    let resolved = match resolve_pins_with_channels(track_id, patches, extras, channels) {
        Ok(resolved) => resolved,
        Err(issue) => return CheckOutcome::Failed(vec![issue]),
    };
    let identity = || {
        adjudicate_with_channels(
            digest,
            track_id,
            notes,
            voicebank_digest,
            phonology_digest,
            patches,
            extras,
            channels,
        )
    };
    match lower_with_channels(&resolved, notes, channels) {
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
    checked_probe_track_with_channels(
        digest,
        track,
        voicebank_digest,
        phonology_digest,
        probe,
        &default_curve_channels(),
    )
}

pub fn checked_probe_track_with_channels(
    digest: &BaseDigest<'_>,
    track: &SvsTrack,
    voicebank_digest: Option<&str>,
    phonology_digest: Option<&str>,
    probe: &ProbeInput,
    channels: &[SvsCurveSpec],
) -> CheckOutcome {
    checked_probe_with_channels(
        digest,
        &track.id,
        &track_notes(track),
        voicebank_digest,
        phonology_digest,
        &track.patches,
        probe,
        &track.space,
        &track.extras,
        channels,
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
    project_patch_with_channels(
        digest,
        track,
        voicebank_digest,
        phonology_digest,
        note_phonemes,
        warp,
        start_of,
        patch_id,
        &default_curve_channels(),
    )
}

pub fn project_patch_with_channels<Ph>(
    digest: &BaseDigest<'_>,
    track: &SvsTrack,
    voicebank_digest: Option<&str>,
    phonology_digest: Option<&str>,
    note_phonemes: &NotePhonemes<'_, Ph>,
    warp: &Warp,
    start_of: &dyn Fn(&SegmentRef) -> Option<Coord>,
    patch_id: &str,
    channels: &[SvsCurveSpec],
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
    if let Some(issue) = adjudicate_one_with_channels(
        digest,
        &track.id,
        &notes,
        voicebank_digest,
        phonology_digest,
        patch,
        &track.extras,
        channels,
    ) {
        return Err(ProjectionFailure::Invalid(issue.reason));
    }
    project_intent_with_channels(
        warp,
        &notes,
        note_phonemes,
        start_of,
        &patch.note_id(),
        &patch.payload,
        channels,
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
    plan_repatch_one_with_channels(
        digest,
        track_id,
        notes,
        voicebank_digest,
        phonology_digest,
        note_phonemes,
        patch,
        new_patch_id,
        extras,
        &default_curve_channels(),
    )
}

pub fn plan_repatch_one_with_channels<Ph>(
    digest: &BaseDigest<'_>,
    track_id: &str,
    notes: &[PinNote],
    voicebank_digest: Option<&str>,
    phonology_digest: Option<&str>,
    note_phonemes: &NotePhonemes<'_, Ph>,
    patch: &SvsPatch,
    new_patch_id: &str,
    extras: &SvsExtras,
    channels: &[SvsCurveSpec],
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
    let channel = patch
        .pin_channel()
        .ok_or_else(|| LifecycleError::UnknownChannel(patch.channel.clone()))?;
    let descriptor = describe_payload_with_channels(&channel, &patch.payload, channels)?;
    let (effective, redirected) = expressible_or_redirect_with_channels(
        notes,
        note_phonemes,
        &patch.note_id(),
        &patch.payload,
        channels,
    )?;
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
    plan_repatch_with_channels(
        digest,
        track_id,
        notes,
        voicebank_digest,
        phonology_digest,
        note_phonemes,
        targets,
        extras,
        &default_curve_channels(),
    )
}

pub fn plan_repatch_with_channels<Ph>(
    digest: &BaseDigest<'_>,
    track_id: &str,
    notes: &[PinNote],
    voicebank_digest: Option<&str>,
    phonology_digest: Option<&str>,
    note_phonemes: &NotePhonemes<'_, Ph>,
    targets: &[(SvsPatch, String)],
    extras: &SvsExtras,
    channels: &[SvsCurveSpec],
) -> RepatchPlan {
    let mut plan = RepatchPlan::default();
    for (patch, new_patch_id) in targets {
        match plan_repatch_one_with_channels(
            digest,
            track_id,
            notes,
            voicebank_digest,
            phonology_digest,
            note_phonemes,
            patch,
            new_patch_id,
            extras,
            channels,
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
    prepare_repatch_with_channels(
        digest,
        history,
        track_id,
        voicebank_digest,
        phonology_digest,
        note_phonemes,
        targets,
        pin,
        &default_curve_channels(),
    )
}

pub fn prepare_repatch_with_channels<Ph>(
    digest: &BaseDigest<'_>,
    history: &SvsHistory,
    track_id: &str,
    voicebank_digest: Option<&str>,
    phonology_digest: Option<&str>,
    note_phonemes: &NotePhonemes<'_, Ph>,
    targets: &[(String, String)],
    pin: NodeId,
    channels: &[SvsCurveSpec],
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
    Ok(plan_repatch_with_channels(
        digest,
        track_id,
        &track_notes(track),
        voicebank_digest,
        phonology_digest,
        note_phonemes,
        &targets,
        &track.extras,
        channels,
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
    run_repatch_with_channels(
        digest,
        history,
        track_id,
        voicebank_digest,
        phonology_digest,
        note_phonemes,
        targets,
        pin,
        &default_curve_channels(),
    )
}

pub fn run_repatch_with_channels<Ph>(
    digest: &BaseDigest<'_>,
    history: &SvsHistory,
    track_id: &str,
    voicebank_digest: Option<&str>,
    phonology_digest: Option<&str>,
    note_phonemes: &NotePhonemes<'_, Ph>,
    targets: &[(String, String)],
    pin: NodeId,
    channels: &[SvsCurveSpec],
) -> Result<(SvsHistory, RepatchPlan), LifecycleError> {
    let plan = prepare_repatch_with_channels(
        digest,
        history,
        track_id,
        voicebank_digest,
        phonology_digest,
        note_phonemes,
        targets,
        pin,
        channels,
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

/// 按 `channel` 解析 spec 规划单个 pin 重适配，避免共用 `PitchOffsetV2` 载荷的自定义通道触发 `DuplicateChannel`。
pub fn plan_repatch_one_by_channel<Ph>(
    digest: &BaseDigest<'_>,
    track_id: &str,
    notes: &[PinNote],
    voicebank_digest: Option<&str>,
    phonology_digest: Option<&str>,
    note_phonemes: &NotePhonemes<'_, Ph>,
    patch: &SvsPatch,
    new_patch_id: &str,
    extras: &SvsExtras,
    channels: &[SvsCurveSpec],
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
    let channel = patch
        .pin_channel()
        .ok_or_else(|| LifecycleError::UnknownChannel(patch.channel.clone()))?;
    let descriptor = describe_payload_with_channels(&channel, &patch.payload, channels)?;
    let (effective, redirected) = expressible_or_redirect_on_channel(
        notes,
        note_phonemes,
        &channel,
        &patch.note_id(),
        &patch.payload,
        channels,
    )?;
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

/// 按 `channel` 解析 spec 批量规划重适配，避免共用 `PitchOffsetV2` 载荷的自定义通道触发 `DuplicateChannel`。
pub fn plan_repatch_by_channel<Ph>(
    digest: &BaseDigest<'_>,
    track_id: &str,
    notes: &[PinNote],
    voicebank_digest: Option<&str>,
    phonology_digest: Option<&str>,
    note_phonemes: &NotePhonemes<'_, Ph>,
    targets: &[(SvsPatch, String)],
    extras: &SvsExtras,
    channels: &[SvsCurveSpec],
) -> RepatchPlan {
    let mut plan = RepatchPlan::default();
    for (patch, new_patch_id) in targets {
        match plan_repatch_one_by_channel(
            digest,
            track_id,
            notes,
            voicebank_digest,
            phonology_digest,
            note_phonemes,
            patch,
            new_patch_id,
            extras,
            channels,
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

/// 按 `channel` 解析 spec 准备重适配计划，避免共用 `PitchOffsetV2` 载荷的自定义通道触发 `DuplicateChannel`。
pub fn prepare_repatch_by_channel<Ph>(
    digest: &BaseDigest<'_>,
    history: &SvsHistory,
    track_id: &str,
    voicebank_digest: Option<&str>,
    phonology_digest: Option<&str>,
    note_phonemes: &NotePhonemes<'_, Ph>,
    targets: &[(String, String)],
    pin: NodeId,
    channels: &[SvsCurveSpec],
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
    Ok(plan_repatch_by_channel(
        digest,
        track_id,
        &track_notes(track),
        voicebank_digest,
        phonology_digest,
        note_phonemes,
        &targets,
        &track.extras,
        channels,
    ))
}

/// 按 `channel` 解析 spec 执行原子重适配，避免共用 `PitchOffsetV2` 载荷的自定义通道触发 `DuplicateChannel`。
pub fn run_repatch_by_channel<Ph>(
    digest: &BaseDigest<'_>,
    history: &SvsHistory,
    track_id: &str,
    voicebank_digest: Option<&str>,
    phonology_digest: Option<&str>,
    note_phonemes: &NotePhonemes<'_, Ph>,
    targets: &[(String, String)],
    pin: NodeId,
    channels: &[SvsCurveSpec],
) -> Result<(SvsHistory, RepatchPlan), LifecycleError> {
    let plan = prepare_repatch_by_channel(
        digest,
        history,
        track_id,
        voicebank_digest,
        phonology_digest,
        note_phonemes,
        targets,
        pin,
        channels,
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
    replace_pin_with_channels(
        digest,
        history,
        track_id,
        voicebank_digest,
        phonology_digest,
        note_phonemes,
        patch_id,
        new_patch_id,
        new_payload,
        pin,
        &default_curve_channels(),
    )
}

pub fn replace_pin_with_channels<Ph>(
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
    channels: &[SvsCurveSpec],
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
    let channel = old_patch
        .pin_channel()
        .ok_or_else(|| LifecycleError::UnknownChannel(old_patch.channel.clone()))?;
    let old_descriptor = describe_payload_with_channels(&channel, &old_patch.payload, channels)?;
    let new_descriptor = describe_payload_with_channels(&channel, new_payload, channels)?;
    if !can_replace(
        &old_descriptor.payload_schema,
        &new_descriptor.payload_schema,
    ) {
        return if new_descriptor.payload_schema == payload_schema::MODEL_OUTPUT_V1 {
            Err(LifecycleError::OutputExtractionRequired)
        } else {
            Err(LifecycleError::OutputBoundaryViolation(
                old_descriptor.payload_schema,
                new_descriptor.payload_schema,
            ))
        };
    }
    let notes = track_notes(track);
    expressible_with_channels(
        &notes,
        note_phonemes,
        &old_patch.note_id(),
        new_payload,
        channels,
    )?;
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
        pin::{describe, pitch_offset_descriptor},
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

    fn patch(id: &str, channel: &str, payload: PinPayload) -> SvsPatch {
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
            channel: output_channel::PITCH.to_owned(),
            start_frame: BigInt::from(0),
            end_frame: BigInt::from(1),
            frame_rate: coord(100),
            segments: Vec::new(),
            values: PacketValues::Pitch(vec![coord(60)]),
        }
    }

    fn detune_spec() -> SvsCurveSpec {
        let channel = "detune_curve";
        SvsCurveSpec {
            id: channel.to_owned(),
            matches: Arc::new(|p| matches!(p, PinPayload::PitchOffsetV2(_))),
            describe: Arc::new(move |p| match p {
                PinPayload::PitchOffsetV2(_) => Ok(Descriptor {
                    payload_schema: p.schema(),
                    base_schema: base_schema::SCORE_REGION_V1.to_owned(),
                    carrier: crate::pin::carrier::SCORE.to_owned(),
                }),
                _ => Err(LifecycleError::ChannelPayloadMismatch(
                    channel.to_owned(),
                    p.schema(),
                )),
            }),
            derive_base: Arc::new(|ctx, note_id, desc| {
                derive_base_with(&default_base_providers(), ctx, note_id, desc)
            }),
            support_anchor_key: SCORE_REGION_ANCHOR_KEY.to_owned(),
            expressible: Arc::new(|ctx, note_id, payload| match payload {
                PinPayload::PitchOffsetV2(values) => {
                    let note = find_note(&ctx.notes, note_id)
                        .ok_or_else(|| LifecycleError::UnknownNote(note_id.to_owned()))?;
                    let span = BigInt::from(note.end_tick) - BigInt::from(note.start_tick);
                    check_pitch_offsets(note_id, &span, values.iter().map(|(o, _)| o.clone()))
                }
                _ => Err(LifecycleError::ChannelPayloadMismatch(
                    channel.to_owned(),
                    payload.schema(),
                )),
            }),
            redirect: Arc::new(|_, _, _| None),
            lower: Arc::new(
                move |ctx: &CurveChannelContext<'_>, note_id, payload| match payload {
                    PinPayload::PitchOffsetV2(values) => {
                        let note = find_note(&ctx.notes, note_id)
                            .ok_or_else(|| LifecycleError::UnknownNote(note_id.to_owned()))?;
                        Ok(LoweredPayload::ValuePoints(
                            channel.to_owned(),
                            crate::pin::lower_pitch_v2(note.start_tick, values),
                        ))
                    }
                    _ => Err(LifecycleError::ChannelPayloadMismatch(
                        channel.to_owned(),
                        payload.schema(),
                    )),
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

    #[test]
    fn describe_payload_obeys_the_complete_channel_matrix() {
        let payloads = vec![
            score(0),
            PinPayload::PitchOffsetV2(Vec::new()),
            PinPayload::PitchCurveV2(Vec::new()),
            PinPayload::PhonemeDurationV2(Vec::new()),
            PinPayload::ModelOutputV1 {
                channel: output_channel::PITCH.to_owned(),
                payload: OutputPayload::Pitch(Vec::new()),
                feature: None,
            },
            PinPayload::ModelOutputV1 {
                channel: output_channel::DURATION.to_owned(),
                payload: OutputPayload::Duration(Vec::new()),
                feature: None,
            },
        ];
        for channel in [
            pin_channel::PITCH,
            pin_channel::PITCH_OFFSET,
            pin_channel::DURATION,
        ] {
            for payload in &payloads {
                let accepted = match (channel, payload) {
                    ("pitch", PinPayload::ScorePitchV2(_))
                    | ("pitch_offset", PinPayload::PitchOffsetV2(_))
                    | ("pitch", PinPayload::PitchCurveV2(_))
                    | ("duration", PinPayload::PhonemeDurationV2(_)) => true,
                    (
                        "pitch",
                        PinPayload::ModelOutputV1 {
                            channel: out_ch,
                            payload: OutputPayload::Pitch(_),
                            ..
                        },
                    ) => out_ch == "pitch",
                    (
                        "duration",
                        PinPayload::ModelOutputV1 {
                            channel: out_ch,
                            payload: OutputPayload::Duration(_),
                            feature: None,
                        },
                    ) => out_ch == "duration",
                    _ => false,
                };
                assert_eq!(
                    describe_payload(channel, payload).is_ok(),
                    accepted,
                    "channel={channel} payload={payload:?}"
                );
            }
        }
        let featured = PinPayload::ModelOutputV1 {
            channel: output_channel::PITCH.to_owned(),
            payload: OutputPayload::Pitch(Vec::new()),
            feature: Some(Box::new((output_base(), coord(1)))),
        };
        assert!(describe_payload(pin_channel::PITCH, &featured).is_ok());
        let PinPayload::ModelOutputV1 { feature, .. } = featured else {
            unreachable!()
        };
        assert_eq!(
            describe_payload(
                pin_channel::DURATION,
                &PinPayload::ModelOutputV1 {
                    channel: output_channel::DURATION.to_owned(),
                    payload: OutputPayload::Duration(Vec::new()),
                    feature,
                },
            ),
            Err(LifecycleError::ChannelPayloadMismatch(
                pin_channel::DURATION.to_owned(),
                payload_schema::MODEL_OUTPUT_V1.to_owned(),
            ))
        );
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
                &describe(payload_schema::PHONEME_DURATION_V2).unwrap(),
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
            ..patch("p", pin_channel::PITCH, score(999))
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
            channel: pin_channel::PITCH.to_owned(),
            note_id: "n1".to_owned(),
            descriptor: describe(payload_schema::SCORE_PITCH_V2).unwrap(),
            base_digest: "old".to_owned(),
            anchor_version: 1,
            payload: PinPayload::ModelOutputV1 {
                channel: output_channel::PITCH.to_owned(),
                payload: OutputPayload::Pitch(Vec::new()),
                feature: None,
            },
        };
        assert_eq!(
            lower_one(&[note("n1", 0, 480, false)], &[], &resolved),
            Err(LifecycleError::DescriptorMismatch(
                payload_schema::SCORE_PITCH_V2.to_owned()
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
            patch("p1", pin_channel::PITCH, score(0)),
            patch("p2", pin_channel::PITCH, score(1)),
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
            pin_channel::PITCH,
            PinPayload::ModelOutputV1 {
                channel: output_channel::PITCH.to_owned(),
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
                payload_schema::MODEL_OUTPUT_V1.to_owned(),
                payload_schema::SCORE_PITCH_V2.to_owned(),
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
            &[patch("dead", pin_channel::PITCH, score(999))],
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
            ..patch("p", pin_channel::PITCH, score(0))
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

    #[test]
    fn unregistered_channels_report_unknown_channel_everywhere() {
        assert_eq!(
            describe_payload(
                "detune_curve",
                &PinPayload::PitchOffsetV2(vec![(10.into(), coord(2))])
            ),
            Err(LifecycleError::UnknownChannel("detune_curve".to_owned()))
        );
        let p = patch("pd", "detune_curve", score(0));
        assert_eq!(p.pin_channel(), Some("detune_curve".to_owned()));
        let issue =
            resolve_pins("vocal", std::slice::from_ref(&p), &SvsExtras::default()).unwrap_err();
        assert_eq!(issue.channel.as_deref(), Some("detune_curve"));
        assert_eq!(
            issue.reason,
            LifecycleError::UnknownChannel("detune_curve".to_owned())
        );
        assert_eq!(
            inspect_support(&test_digest, "vocal", &[], None, None, &p),
            Err(LifecycleError::UnknownChannel("detune_curve".to_owned()))
        );
    }

    #[test]
    fn custom_channel_lowers_into_sorted_value_points_bucket() {
        let mut custom = vec![detune_spec()];
        custom.extend(default_curve_channels());
        let notes = [note("n1", 0, 480, false)];
        let resolved = vec![ResolvedPin {
            patch_id: "p-detune".to_owned(),
            channel: "detune_curve".to_owned(),
            note_id: "n1".to_owned(),
            descriptor: pitch_offset_descriptor(),
            base_digest: "b".to_owned(),
            anchor_version: 1,
            payload: PinPayload::PitchOffsetV2(vec![(BigInt::from(10), coord(2))]),
        }];
        let lp = lower_with_channels(&resolved, &notes, &custom).unwrap();
        assert_eq!(lp.buckets.len(), 1);
        assert_eq!(
            lp.for_channel("detune_curve"),
            vec![(
                "n1".to_owned(),
                LoweredPayload::ValuePoints(
                    "detune_curve".to_owned(),
                    vec![(BigInt::from(10), coord(2))]
                )
            )]
        );
        assert!(lp.pitch_offset().is_empty());

        let pitch_first = vec![
            ResolvedPin {
                channel: pin_channel::PITCH.to_owned(),
                descriptor: describe(payload_schema::SCORE_PITCH_V2).unwrap(),
                payload: score(0),
                ..resolved[0].clone()
            },
            resolved[0].clone(),
        ];
        let rev_custom = custom.clone();
        let sorted_a = lower_with_channels(&pitch_first, &notes, &custom).unwrap();
        let mut swapped = pitch_first.clone();
        swapped.swap(0, 1);
        let sorted_b = lower_with_channels(&swapped, &notes, &rev_custom).unwrap();
        assert_eq!(sorted_a, sorted_b);
        assert_eq!(
            sorted_a
                .buckets
                .iter()
                .map(|(ch, _)| ch.as_str())
                .collect::<Vec<_>>(),
            vec!["detune_curve", "pitch"]
        );

        let cross_channel = ResolvedPin {
            channel: pin_channel::PITCH.to_owned(),
            ..resolved[0].clone()
        };
        assert_eq!(
            lower_one_with_channels(&notes, &[], &cross_channel, &custom),
            Err(LifecycleError::ChannelPayloadMismatch(
                pin_channel::PITCH.to_owned(),
                payload_schema::PITCH_OFFSET_V2.to_owned(),
            ))
        );
        assert_eq!(
            lower_with_channels(&[cross_channel], &notes, &[]),
            Err(LifecycleError::UnknownChannel(
                pin_channel::PITCH.to_owned()
            ))
        );
    }

    #[test]
    fn duplicate_channel_registration_is_loud() {
        let dup = vec![pitch_spec(), pitch_spec()];
        assert_eq!(
            describe_payload_with_channels(pin_channel::PITCH, &score(0), &dup),
            Err(LifecycleError::DuplicateChannel(
                pin_channel::PITCH.to_owned()
            ))
        );
    }

    fn custom_scalar_spec(id: &'static str) -> SvsCurveSpec {
        SvsCurveSpec {
            id: id.to_owned(),
            matches: Arc::new(|p| matches!(p, PinPayload::PitchOffsetV2(_))),
            describe: Arc::new(move |p| match p {
                PinPayload::PitchOffsetV2(_) => Ok(Descriptor {
                    payload_schema: p.schema(),
                    base_schema: base_schema::SCORE_REGION_V1.to_owned(),
                    carrier: crate::pin::carrier::SCORE.to_owned(),
                }),
                _ => Err(LifecycleError::ChannelPayloadMismatch(
                    id.to_owned(),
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
                    id.to_owned(),
                    payload.schema(),
                )),
            }),
            redirect: Arc::new(|_, _, _| None),
            lower: Arc::new(
                move |ctx: &CurveChannelContext<'_>, note_id, payload| match payload {
                    PinPayload::PitchOffsetV2(values) => {
                        let note = find_note(&ctx.notes, note_id)
                            .ok_or_else(|| LifecycleError::UnknownNote(note_id.to_owned()))?;
                        Ok(LoweredPayload::ValuePoints(
                            id.to_owned(),
                            crate::pin::lower_pitch_v2(note.start_tick, values),
                        ))
                    }
                    _ => Err(LifecycleError::ChannelPayloadMismatch(
                        id.to_owned(),
                        payload.schema(),
                    )),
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

    fn mixed_scalar_channels() -> Vec<SvsCurveSpec> {
        let mut channels = vec![
            custom_scalar_spec("demo/detune"),
            custom_scalar_spec("demo/vibrato"),
        ];
        channels.extend(default_curve_channels());
        channels
    }

    #[test]
    fn custom_scalar_channels_expressible_resolves_by_channel() {
        let channels = mixed_scalar_channels();
        let notes = [note("n1", 0, 480, false)];
        let valid = PinPayload::PitchOffsetV2(vec![(BigInt::from(10), coord(2))]);
        // 内置 pitch_offset 与两个自定义 spec 同时匹配 PitchOffsetV2，按 payload 猜 spec 必报 DuplicateChannel。
        assert_eq!(
            expressible_with_channels(&notes, &np_short, "n1", &valid, &channels),
            Err(LifecycleError::DuplicateChannel("demo/detune".to_owned()))
        );

        for channel in ["demo/detune", "demo/vibrato", pin_channel::PITCH_OFFSET] {
            assert_eq!(
                expressible_on_channel(&notes, &np_short, channel, "n1", &valid, &channels),
                Ok(())
            );
            let out_of_range = PinPayload::PitchOffsetV2(vec![(BigInt::from(480), coord(1))]);
            assert_eq!(
                expressible_on_channel(&notes, &np_short, channel, "n1", &out_of_range, &channels),
                Err(LifecycleError::PitchOffsetOutOfRange {
                    note_id: "n1".to_owned(),
                    offset: BigInt::from(480),
                    span: BigInt::from(480),
                })
            );
        }

        assert_eq!(
            expressible_on_channel(
                &notes,
                &np_short,
                pin_channel::PITCH,
                "n1",
                &score(0),
                &channels
            ),
            Ok(())
        );
        let memberships = memberships_of(&notes);
        let duration = PinPayload::PhonemeDurationV2(vec![SegmentDuration {
            segment: crate::phonology::phonology_ref::segment_of(&memberships[0], 0),
            duration_tick: BigInt::from(120),
        }]);
        assert_eq!(
            expressible_on_channel(
                &notes,
                &np_short,
                pin_channel::DURATION,
                "n1",
                &duration,
                &channels
            ),
            Ok(())
        );
        assert_eq!(
            expressible_on_channel(&notes, &np_short, "demo/missing", "n1", &valid, &channels),
            Err(LifecycleError::UnknownChannel("demo/missing".to_owned()))
        );
    }

    #[test]
    fn custom_scalar_channels_repatch_by_channel() {
        let channels = mixed_scalar_channels();
        let notes = [note("n1", 0, 480, false)];
        let det_payload = PinPayload::PitchOffsetV2(vec![(BigInt::from(10), coord(2))]);
        let vib_payload = PinPayload::PitchOffsetV2(vec![(BigInt::from(20), coord(-3))]);
        let patches = [
            patch("p-det", "demo/detune", det_payload.clone()),
            patch("p-vib", "demo/vibrato", vib_payload.clone()),
            patch(
                "p-bad",
                "demo/vibrato",
                PinPayload::PitchOffsetV2(vec![(BigInt::from(600), coord(1))]),
            ),
        ];
        let history = history(&notes, &patches);

        let targets = vec![
            (patches[0].clone(), "d-new".to_owned()),
            (patches[1].clone(), "v-new".to_owned()),
            (patches[2].clone(), "bad-new".to_owned()),
        ];
        let plan = plan_repatch_by_channel(
            &test_digest,
            "vocal",
            &notes,
            None,
            None,
            &np_short,
            &targets,
            &SvsExtras::default(),
            &channels,
        );
        assert_eq!(plan.discards, vec!["p-det", "p-vib"]);
        assert_eq!(plan.attaches.len(), 2);
        assert_eq!(plan.attaches[0].channel, "demo/detune");
        assert_eq!(plan.attaches[0].payload, det_payload);
        assert_eq!(plan.attaches[1].channel, "demo/vibrato");
        assert_eq!(plan.attaches[1].payload, vib_payload);
        assert_eq!(
            plan.results,
            vec![
                RepatchItemResult {
                    patch_id: "p-det".to_owned(),
                    status: RepatchItemStatus::Repatched(false),
                },
                RepatchItemResult {
                    patch_id: "p-vib".to_owned(),
                    status: RepatchItemStatus::Repatched(false),
                },
                RepatchItemResult {
                    patch_id: "p-bad".to_owned(),
                    status: RepatchItemStatus::Degraded(LifecycleError::PitchOffsetOutOfRange {
                        note_id: "n1".to_owned(),
                        offset: BigInt::from(600),
                        span: BigInt::from(480),
                    }),
                },
            ]
        );
        assert_eq!(
            plan_repatch_one_by_channel(
                &test_digest,
                "vocal",
                &notes,
                None,
                None,
                &np_short,
                &patches[0],
                "d-new",
                &SvsExtras::default(),
                &channels,
            ),
            Ok((plan.attaches[0].clone(), false))
        );

        let good_targets = vec![
            ("p-det".to_owned(), "d-new".to_owned()),
            ("p-vib".to_owned(), "v-new".to_owned()),
        ];
        let prepared = prepare_repatch_by_channel(
            &test_digest,
            &history,
            "vocal",
            None,
            None,
            &np_short,
            &good_targets,
            history.cursor,
            &channels,
        )
        .unwrap();
        assert_eq!(prepared.discards, plan.discards);
        assert_eq!(prepared.attaches, plan.attaches);

        let degraded_only = prepare_repatch_by_channel(
            &test_digest,
            &history,
            "vocal",
            None,
            None,
            &np_short,
            &[("p-bad".to_owned(), "bad-new".to_owned())],
            history.cursor,
            &channels,
        )
        .unwrap();
        assert!(degraded_only.discards.is_empty());
        assert!(degraded_only.attaches.is_empty());
        let (unchanged, _) = run_repatch_by_channel(
            &test_digest,
            &history,
            "vocal",
            None,
            None,
            &np_short,
            &[("p-bad".to_owned(), "bad-new".to_owned())],
            history.cursor,
            &channels,
        )
        .unwrap();
        assert_eq!(unchanged, history);

        let (next, run_plan) = run_repatch_by_channel(
            &test_digest,
            &history,
            "vocal",
            None,
            None,
            &np_short,
            &good_targets,
            history.cursor,
            &channels,
        )
        .unwrap();
        assert_eq!(run_plan, prepared);
        assert_eq!(next.seq, history.seq + 1);
        let track = next.present.fetch_track("vocal").unwrap();
        assert!(find_alive_patch(&track.patches, "p-det").is_none());
        assert!(find_alive_patch(&track.patches, "p-vib").is_none());
        assert_eq!(
            find_alive_patch(&track.patches, "d-new").map(|p| p.channel.as_str()),
            Some("demo/detune")
        );
        assert_eq!(
            find_alive_patch(&track.patches, "v-new").map(|p| p.channel.as_str()),
            Some("demo/vibrato")
        );

        let alive_custom: Vec<_> = track
            .patches
            .iter()
            .filter(|p| p.channel.starts_with("demo/"))
            .cloned()
            .collect();
        let resolved =
            resolve_pins_with_channels("vocal", &alive_custom, &track.extras, &channels).unwrap();
        let lowered = lower_with_channels(&resolved, &notes, &channels).unwrap();
        assert_eq!(
            lowered.for_channel("demo/detune"),
            vec![(
                "n1".to_owned(),
                LoweredPayload::ValuePoints(
                    "demo/detune".to_owned(),
                    vec![(BigInt::from(10), coord(2))],
                )
            )]
        );
        assert_eq!(
            lowered.for_channel("demo/vibrato"),
            vec![(
                "n1".to_owned(),
                LoweredPayload::ValuePoints(
                    "demo/vibrato".to_owned(),
                    vec![(BigInt::from(20), coord(-3))],
                )
            )]
        );
        assert!(lowered.pitch_offset().is_empty());
    }

    #[test]
    fn prepare_repatch_by_channel_matches_legacy_on_default_channels() {
        let notes = [note("n1", 0, 480, false)];
        let redirect_duration = PinPayload::PhonemeDurationV2(vec![SegmentDuration {
            segment: SegmentRef {
                unit: "stale-note".to_owned(),
                member: 9,
                index: 0,
            },
            duration_tick: BigInt::from(120),
        }]);
        let zero_duration = PinPayload::PhonemeDurationV2(vec![SegmentDuration {
            segment: SegmentRef {
                unit: "n1".to_owned(),
                member: 0,
                index: 0,
            },
            duration_tick: BigInt::from(0),
        }]);
        let out_of_index_duration = PinPayload::PhonemeDurationV2(vec![SegmentDuration {
            segment: SegmentRef {
                unit: "n1".to_owned(),
                member: 0,
                index: 3,
            },
            duration_tick: BigInt::from(120),
        }]);
        let patches = [
            patch("p1", pin_channel::PITCH, score(0)),
            patch("p2", pin_channel::PITCH, score(999)),
            patch(
                "p3",
                pin_channel::PITCH_OFFSET,
                PinPayload::PitchOffsetV2(vec![(BigInt::from(10), coord(3))]),
            ),
            patch(
                "p4",
                pin_channel::PITCH_OFFSET,
                PinPayload::PitchOffsetV2(vec![(BigInt::from(480), coord(1))]),
            ),
            patch("p5", pin_channel::DURATION, redirect_duration.clone()),
            patch("p6", pin_channel::DURATION, zero_duration),
            patch("p7", pin_channel::DURATION, out_of_index_duration),
            patch(
                "p8",
                pin_channel::PITCH,
                PinPayload::ModelOutputV1 {
                    channel: output_channel::PITCH.to_owned(),
                    payload: OutputPayload::Pitch(vec![(BigInt::from(0), coord(60))]),
                    feature: None,
                },
            ),
        ];
        let history = history(&notes, &patches);
        let defaults = default_curve_channels();

        assert_eq!(
            expressible_or_redirect_on_channel(
                &notes,
                &np_short,
                pin_channel::DURATION,
                "n1",
                &redirect_duration,
                &defaults,
            ),
            expressible_or_redirect(&notes, &np_short, "n1", &redirect_duration,)
        );
        assert!(matches!(
            expressible_or_redirect_on_channel(
                &notes,
                &np_short,
                pin_channel::DURATION,
                "n1",
                &redirect_duration,
                &defaults,
            ),
            Ok((_, true))
        ));

        let all_targets: Vec<(String, String)> = patches
            .iter()
            .map(|p| (p.pid(), format!("{}-new", p.pid())))
            .collect();
        let target_groups = vec![
            all_targets,
            vec![
                ("p2".to_owned(), "p2-new".to_owned()),
                ("p4".to_owned(), "p4-new".to_owned()),
                ("p6".to_owned(), "p6-new".to_owned()),
            ],
            Vec::new(),
        ];
        for targets in &target_groups {
            let legacy = prepare_repatch(
                &test_digest,
                &history,
                "vocal",
                None,
                None,
                &np_short,
                targets,
                history.cursor,
            );
            let by_channel = prepare_repatch_by_channel(
                &test_digest,
                &history,
                "vocal",
                None,
                None,
                &np_short,
                targets,
                history.cursor,
                &defaults,
            );
            assert_eq!(by_channel, legacy);
            assert_eq!(
                by_channel,
                prepare_repatch_with_channels(
                    &test_digest,
                    &history,
                    "vocal",
                    None,
                    None,
                    &np_short,
                    targets,
                    history.cursor,
                    &defaults,
                )
            );
            assert_eq!(
                run_repatch_by_channel(
                    &test_digest,
                    &history,
                    "vocal",
                    None,
                    None,
                    &np_short,
                    targets,
                    history.cursor,
                    &defaults,
                ),
                run_repatch(
                    &test_digest,
                    &history,
                    "vocal",
                    None,
                    None,
                    &np_short,
                    targets,
                    history.cursor,
                )
            );
        }

        for (track_id, targets, pin) in [
            ("vocal", &target_groups[0][..], history.cursor + 1),
            ("other", &target_groups[0][..], history.cursor),
        ] {
            assert_eq!(
                prepare_repatch_by_channel(
                    &test_digest,
                    &history,
                    track_id,
                    None,
                    None,
                    &np_short,
                    targets,
                    pin,
                    &defaults,
                ),
                prepare_repatch(
                    &test_digest,
                    &history,
                    track_id,
                    None,
                    None,
                    &np_short,
                    targets,
                    pin,
                )
            );
        }
        let missing = [("missing".to_owned(), "m-new".to_owned())];
        assert_eq!(
            prepare_repatch_by_channel(
                &test_digest,
                &history,
                "vocal",
                None,
                None,
                &np_short,
                &missing,
                history.cursor,
                &defaults,
            ),
            prepare_repatch(
                &test_digest,
                &history,
                "vocal",
                None,
                None,
                &np_short,
                &missing,
                history.cursor,
            )
        );
    }
}
