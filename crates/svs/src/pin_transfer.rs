//! Pin 移植、来源谱系、注解与生成依赖的纯语义编排。

#![allow(clippy::too_many_arguments)]

use std::sync::Arc;

use num_bigint::BigInt;
use num_traits::Zero;

use crate::{
    editing::{
        annotation::{Annotation, SourceStatus},
        command::execute_replay_default,
        operation_archive::{OperationArchive, Origin as ArchiveOrigin},
        workspace::{WorkspaceError, default_patch_id_minter},
    },
    generic::dependency_graph::DependencyGraph,
    history::{HistoryError, NodeId},
    phonology::phonology_ref::segment_of,
    pin::PinNote,
    pin_binding::Decision,
    pin_lifecycle::*,
    pitch::Pitch,
    temporal::{anchor::Anchor, coord::Coord},
};

/// 音高 pin 的点列；绝对音高与相对偏移已在 [`PitchValue`] 中分开量纲。
pub type Points = Vec<(BigInt, PitchValue)>;

impl PitchValue {
    /// 在值自身坐标域内的数值：MIDI 为半音、ratio 为频率比、offset 为偏移量。
    /// 该值用于同域内的排序与容差比较，不把不同量纲混在一起。
    pub fn measure(&self) -> Coord {
        match self {
            Self::Absolute(Pitch::Midi(semitones)) | Self::Absolute(Pitch::Ratio(semitones)) => {
                semitones.clone()
            }
            Self::Offset(offset) => offset.clone(),
        }
    }

    /// 只有同一量纲（MIDI 半音、频率比或偏移）才可比较。
    pub fn same_domain(&self, other: &Self) -> bool {
        matches!(
            (self, other),
            (
                Self::Absolute(Pitch::Midi(_)),
                Self::Absolute(Pitch::Midi(_))
            ) | (
                Self::Absolute(Pitch::Ratio(_)),
                Self::Absolute(Pitch::Ratio(_))
            ) | (Self::Offset(_), Self::Offset(_))
        )
    }

    /// 在值自身的坐标域内比较容差；跨量纲直接判否。
    pub fn accepts(tolerance: &Coord, reference: &Self, observed: &Self) -> bool {
        reference.same_domain(observed)
            && accepts(tolerance, &reference.measure(), &observed.measure())
    }

    /// 两个同域值之差；跨量纲返回 `None`。
    pub fn delta(before: &Self, after: &Self) -> Option<Coord> {
        before
            .same_domain(after)
            .then(|| after.measure() - before.measure())
    }
}

pub type PointKind = PinChannel;

pub mod point_kind {
    pub const ABSOLUTE_PITCH: &str = "pitch";
    pub const PITCH_OFFSET: &str = "pitch_offset";
}

pub fn point_kind_channel(kind: &str) -> PinChannel {
    kind.to_owned()
}

pub type CodecDecode = Arc<dyn Fn(&PinPayload) -> Option<Points>>;
pub type CodecEncode = Arc<dyn Fn(&Points) -> Option<PinPayload>>;

pub struct Codec {
    pub channel: PinChannel,
    pub decode: CodecDecode,
    pub encode: CodecEncode,
}

impl Clone for Codec {
    fn clone(&self) -> Self {
        Self {
            channel: self.channel.clone(),
            decode: self.decode.clone(),
            encode: self.encode.clone(),
        }
    }
}

impl std::fmt::Debug for Codec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Codec")
            .field("channel", &self.channel)
            .finish()
    }
}

pub fn absolute_codec() -> Codec {
    Codec {
        channel: pin_channel::PITCH.to_owned(),
        decode: Arc::new(|p| match p {
            PinPayload::ScorePitchV2(pts) => Some(
                pts.iter()
                    .map(|(o, v)| (o.clone(), PitchValue::Absolute(v.clone())))
                    .collect(),
            ),
            _ => None,
        }),
        encode: Arc::new(|points: &Points| {
            points
                .iter()
                .map(|(offset, value)| match value {
                    PitchValue::Absolute(pitch) => Ok((offset.clone(), pitch.clone())),
                    PitchValue::Offset(_) => Err(()),
                })
                .collect::<Result<Vec<_>, _>>()
                .ok()
                .map(PinPayload::ScorePitchV2)
        }),
    }
}

pub fn offset_codec() -> Codec {
    Codec {
        channel: pin_channel::PITCH_OFFSET.to_owned(),
        decode: Arc::new(|p| match p {
            PinPayload::PitchOffsetV2(pts) => Some(
                pts.iter()
                    .map(|(o, v)| (o.clone(), PitchValue::Offset(v.clone())))
                    .collect(),
            ),
            _ => None,
        }),
        encode: Arc::new(|points: &Points| {
            points
                .iter()
                .map(|(offset, value)| match value {
                    PitchValue::Offset(offset_value) => Ok((offset.clone(), offset_value.clone())),
                    PitchValue::Absolute(_) => Err(()),
                })
                .collect::<Result<Vec<_>, _>>()
                .ok()
                .map(PinPayload::PitchOffsetV2)
        }),
    }
}

pub fn default_codecs() -> Vec<Codec> {
    vec![absolute_codec(), offset_codec()]
}

pub fn lookup_codec<'a>(codecs: &'a [Codec], channel: &str) -> Option<&'a Codec> {
    codecs.iter().find(|codec| codec.channel == channel)
}

pub fn encode_point_kind(kind: &str, points: &Points, codecs: &[Codec]) -> Option<PinPayload> {
    lookup_codec(codecs, kind).and_then(|codec| (codec.encode)(points))
}

pub fn encode_default(kind: &str, points: &Points) -> Option<PinPayload> {
    encode_point_kind(kind, points, &default_codecs())
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Slice {
    pub kind: PointKind,
    pub points: Points,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Address {
    pub node: NodeId,
    pub track: String,
    pub patch: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Tag {
    pub name: String,
    pub annotation: String,
    pub source: Address,
    pub snapshot: SvsWorkspace,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Mode {
    Replace,
    Merge(Coord),
}

impl Default for Mode {
    fn default() -> Self {
        Self::Merge(Coord::zero())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Request {
    pub tag: String,
    pub cursor: NodeId,
    pub track: String,
    pub note: String,
    pub fresh: String,
    pub mode: Mode,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TransferOrigin {
    pub source: Address,
    pub target: Address,
    pub previous: Option<Address>,
    pub request: Request,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Fragment {
    pub track: String,
    pub notes: Vec<String>,
    pub channels: Option<Vec<PinChannel>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FragmentRef {
    pub node: NodeId,
    pub fragment: Fragment,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Session {
    pub history: SvsHistory,
    pub tags: Vec<Tag>,
    pub origins: Vec<TransferOrigin>,
    pub archive: OperationArchive<SvsWorkspace, SvsCommand>,
    pub annotations: Vec<(NodeId, Annotation<NodeId>)>,
    pub fragment_notes: Vec<(FragmentRef, Annotation<FragmentRef>)>,
}

impl Session {
    pub fn new(history: SvsHistory) -> Self {
        Self {
            history,
            tags: Vec::new(),
            origins: Vec::new(),
            archive: OperationArchive { nodes: Vec::new() },
            annotations: Vec::new(),
            fragment_notes: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TransferError {
    DuplicateTag(String),
    UnknownTag(String),
    History(HistoryError<WorkspaceError>),
    Workspace(WorkspaceError),
    Pin(LifecycleError),
    Unsupported(String),
    StaleBase(String),
    AmbiguousTarget,
    InvalidPoints,
    InvalidTolerance,
    Conflict(BigInt),
    NotAtTip,
    ShortHistory,
    IncompatibleGrid,
    CorrespondenceUnavailable(String),
    CorrespondenceMismatch(String),
    DuplicateSegment(u64),
    NoParent(NodeId),
    MissingObservation(NodeId),
    Incomparable,
    EmptySelection,
}

pub fn replay(
    workspace: &SvsWorkspace,
    command: &SvsCommand,
) -> Result<(SvsWorkspace, SvsCommand), WorkspaceError> {
    command.execute(workspace, default_patch_id_minter, None)
}

pub fn revisit(session: &Session, node: NodeId) -> Result<SvsWorkspace, TransferError> {
    session
        .archive
        .revisit(&session.history, node, execute_replay_default)
        .map_err(TransferError::History)
}

pub fn reference_candidates(session: &Session, recent_first: &[NodeId]) -> Vec<NodeId> {
    crate::editing::annotation::reference_candidates(recent_first, |node| {
        revisit(session, *node).is_ok()
    })
}

pub fn annotation_status(
    session: &Session,
    annotation: &Annotation<NodeId>,
) -> SourceStatus<NodeId> {
    annotation.status(|node| revisit(session, *node).is_ok())
}

pub fn annotations_at(session: &Session, subject: NodeId) -> Vec<Annotation<NodeId>> {
    session
        .annotations
        .iter()
        .filter(|(node, _)| *node == subject)
        .map(|(_, annotation)| annotation.clone())
        .collect()
}

pub fn annotate(
    session: &Session,
    subject: NodeId,
    annotation: Annotation<NodeId>,
) -> Result<Session, TransferError> {
    revisit(session, subject)?;
    let mut result = session.clone();
    result.annotations.insert(0, (subject, annotation));
    Ok(result)
}

pub fn operations_named(session: &Session, label: &str) -> Vec<NodeId> {
    session.archive.named(label)
}

pub fn remember(
    session: &Session,
    source: &Address,
    name: &str,
    annotation: &str,
) -> Result<Session, TransferError> {
    if session.tags.iter().any(|tag| tag.name == name) {
        return Err(TransferError::DuplicateTag(name.to_owned()));
    }
    let snapshot = revisit(session, source.node)?;
    let track = snapshot
        .fetch_track(&source.track)
        .map_err(TransferError::Workspace)?;
    if find_alive_patch(&track.patches, &source.patch).is_none() {
        return Err(TransferError::Pin(LifecycleError::PatchNotAlive(
            source.patch.clone(),
        )));
    }
    let mut result = session.clone();
    result.tags.insert(
        0,
        Tag {
            name: name.to_owned(),
            annotation: annotation.to_owned(),
            source: source.clone(),
            snapshot,
        },
    );
    Ok(result)
}

pub fn locate(session: &Session, name: &str) -> Result<Tag, TransferError> {
    session
        .tags
        .iter()
        .find(|tag| tag.name == name)
        .cloned()
        .ok_or_else(|| TransferError::UnknownTag(name.to_owned()))
}

pub fn trace(session: &Session, target: &Address) -> Option<TransferOrigin> {
    session
        .origins
        .iter()
        .find(|origin| &origin.target == target)
        .cloned()
}

pub fn uses(session: &Session, source: &Address) -> Vec<TransferOrigin> {
    session
        .origins
        .iter()
        .filter(|origin| &origin.source == source || origin.previous.as_ref() == Some(source))
        .cloned()
        .collect()
}

fn advance(
    session: &Session,
    next: SvsHistory,
    command: &SvsCommand,
    label: Option<String>,
) -> Session {
    let archive = session
        .archive
        .record(&session.history, &next, command, label);
    Session {
        history: next,
        archive,
        ..session.clone()
    }
}

pub fn edit(
    session: &Session,
    command: &SvsCommand,
    pin: Option<NodeId>,
    label: Option<String>,
) -> Result<Session, TransferError> {
    let next = session
        .history
        .run(execute_replay_default, command, pin, label.clone())
        .map_err(TransferError::History)?;
    Ok(advance(session, next, command, label))
}

pub fn lineage(session: &Session, observed: &Address) -> Vec<TransferOrigin> {
    let mut address = observed.clone();
    let mut result = Vec::new();
    for edge in &session.origins {
        if edge.target.track == address.track
            && edge.target.patch == address.patch
            && session
                .archive
                .descends_from(&session.history, edge.target.node, address.node)
        {
            result.push(edge.clone());
            address = edge.source.clone();
        }
    }
    result
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Fact {
    Input {
        track: String,
        note: String,
        digest: String,
    },
    Seed {
        stage: String,
        value: u64,
    },
    Intervention(Address),
    Output {
        track: String,
        note: String,
        channel: PinChannel,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Generation {
    pub graph: DependencyGraph,
    pub facts: Vec<Fact>,
}

impl Generation {
    pub fn fact(&self, node: usize) -> Option<&Fact> {
        self.facts.get(node)
    }

    pub fn inputs(&self, node: usize) -> Vec<Fact> {
        self.graph
            .upstream(node)
            .into_iter()
            .filter_map(|node| self.fact(node).cloned())
            .collect()
    }

    pub fn impact(&self, node: usize) -> Vec<Fact> {
        self.graph
            .downstream(node)
            .into_iter()
            .filter_map(|node| self.fact(node).cloned())
            .collect()
    }

    pub fn input_origins(
        &self,
        node: usize,
        session: &Session,
        reader: &dyn FactReader,
    ) -> Vec<(Fact, FactOrigin)> {
        self.inputs(node)
            .into_iter()
            .map(|fact| {
                let origin = fact_origin(session, reader, &fact);
                (fact, origin)
            })
            .collect()
    }

    pub fn fragment_outputs(&self, fragment: &Fragment) -> Vec<usize> {
        (0..self.graph.size())
            .filter(|&node| self.fact(node).is_some_and(|fact| fragment.selects(fact)))
            .collect()
    }

    pub fn fragment_inputs(
        &self,
        fragment: &Fragment,
        session: &Session,
        reader: &dyn FactReader,
    ) -> Vec<(usize, Fact, FactOrigin)> {
        let outputs = self.fragment_outputs(fragment);
        let closure = outputs
            .into_iter()
            .flat_map(|node| self.graph.upstream(node))
            .collect::<Vec<_>>();
        (0..self.graph.size())
            .filter(|node| closure.contains(node))
            .filter_map(|node| {
                let fact = self.fact(node)?.clone();
                let origin = fact_origin(session, reader, &fact);
                Some((node, fact, origin))
            })
            .collect()
    }

    pub fn operation_impact(
        &self,
        session: &Session,
        operation: NodeId,
        reader: &dyn FactReader,
    ) -> Vec<usize> {
        let sources = (0..self.graph.size())
            .filter(|&node| {
                self.fact(node).is_some_and(|fact| {
                    fact_origin(session, reader, fact) == FactOrigin::ChangedAt(operation)
                })
            })
            .collect::<Vec<_>>();
        let closure = sources
            .into_iter()
            .flat_map(|node| self.graph.downstream(node))
            .collect::<Vec<_>>();
        (0..self.graph.size())
            .filter(|node| closure.contains(node))
            .collect()
    }
}

pub trait FactReader {
    fn input(&self, workspace: &SvsWorkspace, track: &str, note: &str) -> Option<String>;
    fn seed(&self, node: NodeId, stage: &str) -> Option<u64>;
}

pub struct EmptyFactReader;

impl FactReader for EmptyFactReader {
    fn input(&self, _: &SvsWorkspace, _: &str, _: &str) -> Option<String> {
        None
    }

    fn seed(&self, _: NodeId, _: &str) -> Option<u64> {
        None
    }
}

pub type FactOrigin = ArchiveOrigin;

pub fn fact_origin(session: &Session, reader: &dyn FactReader, fact: &Fact) -> FactOrigin {
    let cursor = session.history.cursor;
    match fact {
        Fact::Input {
            track,
            note,
            digest,
        } => session.archive.origin(
            &session.history,
            |_, workspace| {
                reader
                    .input(workspace, track, note)
                    .map(|value| value == *digest)
            },
            cursor,
            execute_replay_default,
        ),
        Fact::Seed { stage, value } => session.archive.origin(
            &session.history,
            |node, _| reader.seed(node, stage).map(|observed| observed == *value),
            cursor,
            execute_replay_default,
        ),
        Fact::Output { .. } => FactOrigin::Derived,
        Fact::Intervention(address) => {
            if !session
                .archive
                .descends_from(&session.history, address.node, cursor)
            {
                return FactOrigin::Mismatch;
            }
            let lookup = |workspace: &SvsWorkspace| {
                workspace
                    .fetch_track(&address.track)
                    .ok()
                    .and_then(|track| find_alive_patch(&track.patches, &address.patch))
                    .cloned()
            };
            let observed = match revisit(session, address.node) {
                Ok(workspace) => workspace,
                Err(_) => return FactOrigin::Unavailable,
            };
            let Some(patch) = lookup(&observed) else {
                return FactOrigin::Mismatch;
            };
            session.archive.origin(
                &session.history,
                |_, workspace| Some(lookup(workspace) == Some(patch.clone())),
                cursor,
                execute_replay_default,
            )
        }
    }
}

impl Fragment {
    pub fn selects(&self, fact: &Fact) -> bool {
        match fact {
            Fact::Output {
                track,
                note,
                channel,
            } => {
                *track == self.track
                    && self.notes.contains(note)
                    && self
                        .channels
                        .as_ref()
                        .is_none_or(|channels| channels.contains(channel))
            }
            _ => false,
        }
    }
}

pub fn validate<Value>(note: &PinNote, points: &[(BigInt, Value)]) -> Result<(), TransferError> {
    let offsets = points
        .iter()
        .map(|(offset, _)| offset.clone())
        .collect::<Vec<_>>();
    if offsets.is_empty() || !offsets.windows(2).all(|pair| pair[0] < pair[1]) {
        return Err(TransferError::InvalidPoints);
    }
    let span = BigInt::from(note.end_tick) - BigInt::from(note.start_tick);
    check_pitch_offsets(&note.id, &span, offsets).map_err(TransferError::Pin)
}

pub fn extract(
    digest: &BaseDigest<'_>,
    track: &SvsTrack,
    patch: &SvsPatch,
) -> Result<Slice, TransferError> {
    extract_with_codecs(
        digest,
        track,
        patch,
        &default_codecs(),
        &default_curve_channels(),
    )
}

pub fn extract_with(
    digest: &BaseDigest<'_>,
    track: &SvsTrack,
    patch: &SvsPatch,
    codecs: &[Codec],
) -> Result<Slice, TransferError> {
    extract_with_codecs(digest, track, patch, codecs, &default_curve_channels())
}

pub fn extract_with_codecs(
    digest: &BaseDigest<'_>,
    track: &SvsTrack,
    patch: &SvsPatch,
    codecs: &[Codec],
    channels: &[SvsCurveSpec],
) -> Result<Slice, TransferError> {
    let codec = lookup_codec(codecs, &patch.channel)
        .ok_or_else(|| TransferError::Unsupported(patch.pid()))?;
    let points =
        (codec.decode)(&patch.payload).ok_or_else(|| TransferError::Unsupported(patch.pid()))?;
    let segment = Slice {
        kind: patch.channel.clone(),
        points,
    };
    let Anchor::Ordinal(anchor) = &patch.anchor else {
        return Err(TransferError::Unsupported(patch.pid()));
    };
    if anchor.refs != [patch.note_id()]
        || patch.track_id != track.id
        || patch.pin_channel() != Some(segment.kind.clone())
        || !patch.aligned_in(&track.space)
        || !patch.semantics_implemented(&track.extras)
    {
        return Err(TransferError::Unsupported(patch.pid()));
    }
    let notes = track_notes(track);
    let note = find_note(&notes, &patch.note_id())
        .ok_or_else(|| TransferError::Pin(LifecycleError::UnknownNote(patch.note_id())))?;
    let support =
        inspect_support_with_channels(digest, &track.id, &notes, None, None, patch, channels)
            .map_err(TransferError::Pin)?;
    if support.decision() != Decision::Accepted {
        return Err(TransferError::StaleBase(patch.pid()));
    }
    validate(note, &segment.points)?;
    Ok(segment)
}

pub fn slice(digest: &BaseDigest<'_>, tag: &Tag) -> Result<Slice, TransferError> {
    slice_with_codecs(digest, tag, &default_codecs(), &default_curve_channels())
}

pub fn slice_with_codecs(
    digest: &BaseDigest<'_>,
    tag: &Tag,
    codecs: &[Codec],
    channels: &[SvsCurveSpec],
) -> Result<Slice, TransferError> {
    let track = tag
        .snapshot
        .fetch_track(&tag.source.track)
        .map_err(TransferError::Workspace)?;
    let patch = find_alive_patch(&track.patches, &tag.source.patch).ok_or_else(|| {
        TransferError::Pin(LifecycleError::PatchNotAlive(tag.source.patch.clone()))
    })?;
    extract_with_codecs(digest, track, patch, codecs, channels)
}

pub fn accepts(tolerance: &Coord, reference: &Coord, observed: &Coord) -> bool {
    reference <= &(observed + tolerance) && observed <= &(reference + tolerance)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Acceptance {
    Exact,
    Within(Coord),
}

pub fn matches_feature(
    policy: &Acceptance,
    reference: &Slice,
    observed: &Slice,
) -> Result<bool, TransferError> {
    let tolerance = match policy {
        Acceptance::Exact => Coord::zero(),
        Acceptance::Within(value) => value.clone(),
    };
    if tolerance < Coord::zero() {
        return Err(TransferError::InvalidTolerance);
    }
    let offsets = reference
        .points
        .iter()
        .map(|(offset, _)| offset.clone())
        .collect::<Vec<_>>();
    if offsets.is_empty() || !offsets.windows(2).all(|pair| pair[0] < pair[1]) {
        return Err(TransferError::InvalidPoints);
    }
    Ok(reference.kind == observed.kind
        && offsets
            == observed
                .points
                .iter()
                .map(|(offset, _)| offset.clone())
                .collect::<Vec<_>>()
        && reference
            .points
            .iter()
            .zip(&observed.points)
            .all(|((_, before), (_, after))| PitchValue::accepts(&tolerance, before, after)))
}

pub fn compose<Value: Clone>(
    mode: &Mode,
    source: &[Value],
    target: &[Value],
    key: impl Fn(&Value) -> BigInt,
    measure: impl Fn(&Value) -> Coord,
    compatible: impl Fn(&Value, &Value) -> bool,
) -> Result<Vec<Value>, TransferError> {
    match mode {
        Mode::Replace => Ok(source.to_vec()),
        Mode::Merge(tolerance) => {
            if tolerance < &Coord::zero() {
                return Err(TransferError::InvalidTolerance);
            }
            let existing = |value: &Value| {
                let value_key = key(value);
                target.iter().find(|item| key(item) == value_key)
            };
            for value in source {
                if let Some(old) = existing(value)
                    && (!compatible(value, old)
                        || !accepts(tolerance, &measure(value), &measure(old)))
                {
                    return Err(TransferError::Conflict(key(value)));
                }
            }
            let mut result = target.to_vec();
            result.extend(
                source
                    .iter()
                    .filter(|value| existing(value).is_none())
                    .cloned(),
            );
            result.sort_by_key(|value| key(value));
            Ok(result)
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Prepared {
    pub replacement: SvsPatch,
    pub source: Address,
    pub previous: Option<Address>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Pronunciation {
    pub dictionary: String,
    pub phonemes: Vec<String>,
}

pub type Probe<'a> = dyn Fn(&SvsWorkspace, &str, &str) -> Option<Pronunciation> + 'a;

fn duration_values(
    digest: &BaseDigest<'_>,
    track: &SvsTrack,
    patch: &SvsPatch,
    facts: &Pronunciation,
) -> Result<Vec<SegmentDuration>, TransferError> {
    let PinPayload::PhonemeDurationV2(values) = &patch.payload else {
        return Err(TransferError::Unsupported(patch.pid()));
    };
    let Anchor::Ordinal(anchor) = &patch.anchor else {
        return Err(TransferError::Unsupported(patch.pid()));
    };
    if anchor.refs != [patch.note_id()]
        || patch.track_id != track.id
        || patch.pin_channel().as_deref() != Some(pin_channel::DURATION)
        || !patch.aligned_in(&track.space)
        || !patch.semantics_implemented(&track.extras)
    {
        return Err(TransferError::Unsupported(patch.pid()));
    }
    let notes = track_notes(track);
    let support = inspect_support(
        digest,
        &track.id,
        &notes,
        None,
        Some(&facts.dictionary),
        patch,
    )
    .map_err(TransferError::Pin)?;
    if support.decision() != Decision::Accepted {
        return Err(TransferError::StaleBase(patch.pid()));
    }
    expressible(
        &notes,
        &|_| Some(facts.phonemes.clone()),
        &patch.note_id(),
        &patch.payload,
    )
    .map_err(TransferError::Pin)?;
    if values.is_empty() {
        return Err(TransferError::InvalidPoints);
    }
    let mut seen = Vec::new();
    for value in values {
        if seen.contains(&value.segment.index) {
            return Err(TransferError::DuplicateSegment(value.segment.index));
        }
        seen.push(value.segment.index);
    }
    Ok(values.clone())
}

fn read_target<Value>(
    track: &SvsTrack,
    request: &Request,
    channel: &str,
    read_values: impl Fn(&SvsPatch) -> Result<Vec<Value>, TransferError>,
) -> Result<(Option<Address>, Vec<Value>), TransferError> {
    let mut patches = track
        .patches
        .iter()
        .filter(|patch| patch.note_id() == request.note && patch.channel == channel);
    let Some(old) = patches.next() else {
        return Ok((None, Vec::new()));
    };
    if patches.next().is_some() {
        return Err(TransferError::AmbiguousTarget);
    }
    let previous = Some(Address {
        node: request.cursor,
        track: track.id.clone(),
        patch: old.pid(),
    });
    Ok((previous, read_values(old)?))
}

fn prepare_replacement(
    digest: &BaseDigest<'_>,
    tag: &Tag,
    request: &Request,
    track: &SvsTrack,
    previous: Option<Address>,
    dictionary: Option<&str>,
    channel: &str,
    payload: PinPayload,
) -> Result<Prepared, TransferError> {
    let descriptor = describe_payload(channel, &payload).map_err(TransferError::Pin)?;
    let notes = track_notes(track);
    let base = derive_base(
        &track.id,
        &notes,
        None,
        dictionary,
        &request.note,
        &descriptor,
    )
    .map_err(TransferError::Pin)?;
    let replacement = mk_svs_patch(
        &request.fresh,
        &track.id,
        &request.note,
        channel,
        &digest(&base),
        payload,
        track.space.version,
    );
    if !replacement.semantics_implemented(&track.extras) {
        return Err(TransferError::Pin(LifecycleError::MissingPinSemantics));
    }
    Ok(Prepared {
        replacement,
        source: tag.source.clone(),
        previous,
    })
}

fn duration_plan(
    digest: &BaseDigest<'_>,
    probe: &Probe<'_>,
    tag: &Tag,
    source: &SvsTrack,
    patch: &SvsPatch,
    workspace: &SvsWorkspace,
    request: &Request,
) -> Result<Prepared, TransferError> {
    let original = probe(&tag.snapshot, &source.id, &patch.note_id())
        .ok_or_else(|| TransferError::CorrespondenceUnavailable(patch.note_id()))?;
    let values = duration_values(digest, source, patch, &original)?;
    let track = workspace
        .fetch_track(&request.track)
        .map_err(TransferError::Workspace)?;
    let notes = track_notes(track);
    let memberships = memberships_of(&notes);
    let membership = find_membership(&memberships, &request.note)
        .ok_or_else(|| TransferError::Pin(LifecycleError::UnknownNote(request.note.clone())))?;
    let current = probe(workspace, &track.id, &request.note)
        .ok_or_else(|| TransferError::CorrespondenceUnavailable(request.note.clone()))?;
    if original.phonemes != current.phonemes {
        return Err(TransferError::CorrespondenceMismatch(request.note.clone()));
    }
    let (previous, prior) = read_target(track, request, pin_channel::DURATION, |old| {
        duration_values(digest, track, old, &current)
    })?;
    let moved = values
        .iter()
        .map(|value| SegmentDuration {
            segment: segment_of(membership, value.segment.index),
            duration_tick: value.duration_tick.clone(),
        })
        .collect::<Vec<_>>();
    let combined = compose(
        &request.mode,
        &moved,
        &prior,
        |value| BigInt::from(value.segment.index),
        |value| Coord::from_integer(value.duration_tick.clone()),
        |_, _| true,
    )?;
    if matches!(request.mode, Mode::Replace) {
        let mut combined = combined;
        combined.sort_by_key(|value| value.segment.index);
        return prepare_replacement(
            digest,
            tag,
            request,
            track,
            previous,
            Some(&current.dictionary),
            pin_channel::DURATION,
            PinPayload::PhonemeDurationV2(combined),
        );
    }
    prepare_replacement(
        digest,
        tag,
        request,
        track,
        previous,
        Some(&current.dictionary),
        pin_channel::DURATION,
        PinPayload::PhonemeDurationV2(combined),
    )
}

pub fn prepare(
    digest: &BaseDigest<'_>,
    session: &Session,
    request: &Request,
    probe: &Probe<'_>,
) -> Result<Prepared, TransferError> {
    prepare_with_codecs(digest, session, request, probe, &default_codecs())
}

pub fn prepare_with_codecs(
    digest: &BaseDigest<'_>,
    session: &Session,
    request: &Request,
    probe: &Probe<'_>,
    codecs: &[Codec],
) -> Result<Prepared, TransferError> {
    let history = &session.history;
    if request.cursor != history.cursor {
        return Err(TransferError::History(HistoryError::StalePin {
            pin: request.cursor,
            current: history.cursor,
        }));
    }
    if history.cursor != history.seq {
        return Err(TransferError::NotAtTip);
    }
    if history.max_edges < 2 {
        return Err(TransferError::ShortHistory);
    }
    let tag = locate(session, &request.tag)?;
    if tag.snapshot.tpqn != history.present.tpqn {
        return Err(TransferError::IncompatibleGrid);
    }
    let source = tag
        .snapshot
        .fetch_track(&tag.source.track)
        .map_err(TransferError::Workspace)?;
    let patch = find_alive_patch(&source.patches, &tag.source.patch).ok_or_else(|| {
        TransferError::Pin(LifecycleError::PatchNotAlive(tag.source.patch.clone()))
    })?;
    if matches!(patch.payload, PinPayload::PhonemeDurationV2(_)) {
        return duration_plan(
            digest,
            probe,
            &tag,
            source,
            patch,
            &history.present,
            request,
        );
    }
    let segment = extract_with_codecs(digest, source, patch, codecs, &default_curve_channels())?;
    let channel = segment.kind.clone();
    let track = history
        .present
        .fetch_track(&request.track)
        .map_err(TransferError::Workspace)?;
    let notes = track_notes(track);
    let note = find_note(&notes, &request.note)
        .ok_or_else(|| TransferError::Pin(LifecycleError::UnknownNote(request.note.clone())))?;
    let (previous, prior) = read_target(track, request, &channel, |old| {
        Ok(extract_with_codecs(digest, track, old, codecs, &default_curve_channels())?.points)
    })?;
    let merged = compose(
        &request.mode,
        &segment.points,
        &prior,
        |(offset, _)| offset.clone(),
        |(_, value)| value.measure(),
        |(_, left), (_, right)| left.same_domain(right),
    )?;
    validate(note, &merged)?;
    let payload =
        encode_point_kind(&channel, &merged, codecs).ok_or(TransferError::InvalidPoints)?;
    prepare_replacement(
        digest, &tag, request, track, previous, None, &channel, payload,
    )
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Comparison<Value> {
    pub before: Value,
    pub after: Value,
}

pub fn compare_states<Value>(
    session: &Session,
    left: NodeId,
    right: NodeId,
    observe: impl Fn(&SvsWorkspace) -> Value,
) -> Result<Comparison<Value>, TransferError> {
    let before = revisit(session, left)?;
    let after = revisit(session, right)?;
    Ok(Comparison {
        before: observe(&before),
        after: observe(&after),
    })
}

pub fn compare_operation<Value>(
    session: &Session,
    node: NodeId,
    observe: impl Fn(&SvsWorkspace) -> Value,
) -> Result<Comparison<Value>, TransferError> {
    revisit(session, node)?;
    let parent = session
        .archive
        .parent_of(&session.history, node)
        .ok_or(TransferError::NoParent(node))?;
    compare_states(session, parent, node, observe)
}

pub fn resolve_fragment(
    session: &Session,
    reference: &FragmentRef,
) -> Result<SvsWorkspace, TransferError> {
    let workspace = revisit(session, reference.node)?;
    let fragment = &reference.fragment;
    if fragment.notes.is_empty()
        || fragment
            .channels
            .as_ref()
            .is_some_and(|channels| channels.is_empty())
    {
        return Err(TransferError::EmptySelection);
    }
    let track = workspace
        .fetch_track(&fragment.track)
        .map_err(TransferError::Workspace)?;
    let notes = track_notes(track);
    for note in &fragment.notes {
        if find_note(&notes, note).is_none() {
            return Err(TransferError::Pin(LifecycleError::UnknownNote(
                note.clone(),
            )));
        }
    }
    Ok(workspace)
}

pub fn compare_observations(
    session: &Session,
    left: &FragmentRef,
    right: &FragmentRef,
    observe: impl Fn(&FragmentRef, &SvsWorkspace) -> Option<Slice>,
) -> Result<Vec<(BigInt, Coord)>, TransferError> {
    let first = resolve_fragment(session, left)?;
    let second = resolve_fragment(session, right)?;
    let before = observe(left, &first).ok_or(TransferError::MissingObservation(left.node))?;
    let after = observe(right, &second).ok_or(TransferError::MissingObservation(right.node))?;
    let offsets = before
        .points
        .iter()
        .map(|(offset, _)| offset.clone())
        .collect::<Vec<_>>();
    if before.kind != after.kind
        || offsets
            != after
                .points
                .iter()
                .map(|(offset, _)| offset.clone())
                .collect::<Vec<_>>()
        || offsets.is_empty()
        || !offsets.windows(2).all(|pair| pair[0] < pair[1])
    {
        return Err(TransferError::Incomparable);
    }
    before
        .points
        .iter()
        .zip(&after.points)
        .map(|((offset, old), (_, new))| {
            PitchValue::delta(old, new)
                .map(|delta| (offset.clone(), delta))
                .ok_or(TransferError::Incomparable)
        })
        .collect()
}

pub fn cite_fragment(
    session: &Session,
    subject: &FragmentRef,
    note: Annotation<FragmentRef>,
) -> Result<Session, TransferError> {
    resolve_fragment(session, subject)?;
    let mut result = session.clone();
    result.fragment_notes.insert(0, (subject.clone(), note));
    Ok(result)
}

pub fn citations_at(
    session: &Session,
    subject: &FragmentRef,
) -> Vec<(Annotation<FragmentRef>, SourceStatus<FragmentRef>)> {
    session
        .fragment_notes
        .iter()
        .filter(|(reference, _)| reference == subject)
        .map(|(_, note)| {
            let status = note.status(|source| resolve_fragment(session, source).is_ok());
            (note.clone(), status)
        })
        .collect()
}

pub fn prepare_many(
    digest: &BaseDigest<'_>,
    session: &Session,
    requests: &[Request],
    probe: &Probe<'_>,
) -> Result<(SvsCommand, Vec<(Prepared, Request)>), TransferError> {
    if requests.is_empty() {
        return Err(TransferError::EmptySelection);
    }
    let mut slots = Vec::new();
    let mut discards = Vec::new();
    let mut patches = Vec::new();
    let mut origins = Vec::new();
    for request in requests {
        let plan = prepare(digest, session, request, probe)?;
        let patch = plan.replacement.clone();
        let slot = (
            request.track.clone(),
            request.note.clone(),
            patch.pin_channel(),
        );
        if slots.contains(&slot) {
            return Err(TransferError::AmbiguousTarget);
        }
        slots.push(slot);
        if let Some(old) = &plan.previous {
            discards.push((
                old.track.clone(),
                old.patch.clone(),
                "pin_transfer".to_owned(),
            ));
        }
        patches.push(patch);
        origins.push((plan, request.clone()));
    }
    Ok((
        SvsCommand::RepatchPatches {
            discards,
            patches,
            label: "PinTransfer".to_owned(),
        },
        origins,
    ))
}

pub fn transplant_many(
    digest: &BaseDigest<'_>,
    session: &Session,
    requests: &[Request],
    probe: &Probe<'_>,
) -> Result<Session, TransferError> {
    let (command, origins) = prepare_many(digest, session, requests, probe)?;
    let next = edit(
        session,
        &command,
        Some(session.history.cursor),
        Some("pin_transfer".to_owned()),
    )?;
    let edges = origins
        .into_iter()
        .map(|(plan, request)| TransferOrigin {
            source: plan.source,
            target: Address {
                node: next.history.cursor,
                track: request.track.clone(),
                patch: request.fresh.clone(),
            },
            previous: plan.previous,
            request,
        })
        .collect::<Vec<_>>();
    let mut result = next;
    result.origins = edges
        .into_iter()
        .chain(session.origins.iter().cloned())
        .collect();
    Ok(result)
}

pub fn transplant(
    digest: &BaseDigest<'_>,
    session: &Session,
    request: &Request,
    probe: &Probe<'_>,
) -> Result<Session, TransferError> {
    transplant_many(digest, session, std::slice::from_ref(request), probe)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        editing::{
            track::{Delta, SideChanges, Track, TrackElement, TrackKind},
            workspace::Workspace,
        },
        temporal::op::Op,
    };

    fn coord(value: i64) -> Coord {
        Coord::from_integer(BigInt::from(value))
    }

    fn note(id: &str, start: u64, stop: u64) -> PinNote {
        PinNote {
            id: id.to_owned(),
            start_tick: start,
            end_tick: stop,
            pitch: Pitch::Midi(coord(60)),
            lyric: None,
            explicit_phonemes: None,
            melisma_flag: false,
        }
    }

    fn score_workspace() -> SvsWorkspace {
        let workspace = Workspace::empty("project".to_owned(), (), SvsExtras::default(), 480, None)
            .add_track(Track::new(
                "lead".to_owned(),
                TrackKind::Vocal,
                (),
                SvsExtras::default(),
            ))
            .unwrap();
        workspace
            .apply_batches(
                workspace.edit_version,
                &[
                    (
                        "lead".to_owned(),
                        vec![Op::Insert {
                            id: "a".to_owned(),
                            after_id: None,
                        }],
                        SideChanges {
                            elements: vec![(
                                "a".to_owned(),
                                Delta::Upsert(TrackElement::Content(note("a", 0, 480))),
                            )],
                            span_snapshot: vec![(
                                "a".to_owned(),
                                Delta::Upsert((coord(0), coord(480))),
                            )],
                            patches_remove: Vec::new(),
                            patches_add: Vec::new(),
                        },
                    ),
                    (
                        "lead".to_owned(),
                        vec![Op::Insert {
                            id: "b".to_owned(),
                            after_id: Some("a".to_owned()),
                        }],
                        SideChanges {
                            elements: vec![(
                                "b".to_owned(),
                                Delta::Upsert(TrackElement::Content(note("b", 480, 960))),
                            )],
                            span_snapshot: vec![(
                                "b".to_owned(),
                                Delta::Upsert((coord(480), coord(960))),
                            )],
                            patches_remove: Vec::new(),
                            patches_add: Vec::new(),
                        },
                    ),
                ],
            )
            .unwrap()
    }

    fn digest(base: &PinBase) -> String {
        match base {
            PinBase::ScoreRegionV1(base) => format!("{}/{}", base.track_id, base.note_id),
            _ => "unsupported".to_owned(),
        }
    }

    fn pitch(id: &str, note: &str, values: &[(i64, i64)], version: u64) -> SvsPatch {
        mk_svs_patch(
            id,
            "lead",
            note,
            pin_channel::PITCH.to_owned(),
            &format!("lead/{note}"),
            PinPayload::ScorePitchV2(
                values
                    .iter()
                    .map(|(offset, value)| (BigInt::from(*offset), Pitch::Midi(coord(*value))))
                    .collect(),
            ),
            version,
        )
    }

    fn transferred_session() -> (Session, Session) {
        let workspace = score_workspace();
        let version = workspace.fetch_track("lead").unwrap().space.version;
        let source = pitch("src", "a", &[(0, 60), (10, 62)], version);
        let prior = pitch("dst", "b", &[(5, 63), (10, 63)], version);
        let initial = SvsHistory::new(workspace, 10, 10);
        let with_source = initial
            .run(
                execute_replay_default,
                &SvsCommand::AttachPatches {
                    patches: vec![source],
                    label: "Attach".to_owned(),
                },
                None,
                None,
            )
            .unwrap();
        let saved = remember(
            &Session::new(with_source.clone()),
            &Address {
                node: with_source.cursor,
                track: "lead".to_owned(),
                patch: "src".to_owned(),
            },
            "take",
            "opening",
        )
        .unwrap();
        let current = with_source
            .run(
                execute_replay_default,
                &SvsCommand::AttachPatches {
                    patches: vec![prior],
                    label: "Attach".to_owned(),
                },
                None,
                None,
            )
            .unwrap();
        let session = Session {
            history: current,
            ..saved
        };
        let request = Request {
            tag: "take".to_owned(),
            cursor: session.history.cursor,
            track: "lead".to_owned(),
            note: "b".to_owned(),
            fresh: "new".to_owned(),
            mode: Mode::Merge(coord(1)),
        };
        let result = transplant(&digest, &session, &request, &|_, _, _| None).unwrap();
        (session, result)
    }

    #[test]
    fn zero_tolerance_is_exact_and_invalid_samples_stay_loud() {
        assert!(accepts(&coord(0), &coord(3), &coord(3)));
        assert!(!accepts(&coord(0), &coord(3), &coord(4)));
        let reference = Slice {
            kind: point_kind::ABSOLUTE_PITCH.to_owned(),
            points: vec![(
                BigInt::from(0),
                PitchValue::Absolute(Pitch::Midi(coord(60))),
            )],
        };
        let mut observed = reference.clone();
        observed.points[0].1 = PitchValue::Absolute(Pitch::Midi(coord(61)));
        assert_eq!(
            matches_feature(&Acceptance::Exact, &reference, &observed),
            Ok(false)
        );
        assert_eq!(
            matches_feature(&Acceptance::Within(coord(1)), &reference, &observed),
            Ok(true)
        );
        assert_eq!(
            matches_feature(&Acceptance::Within(coord(-1)), &reference, &reference),
            Err(TransferError::InvalidTolerance)
        );
        assert_eq!(
            matches_feature(
                &Acceptance::Exact,
                &Slice {
                    points: Vec::new(),
                    ..reference.clone()
                },
                &reference,
            ),
            Err(TransferError::InvalidPoints)
        );
    }

    #[test]
    fn merge_preserves_target_values_and_adds_only_absent_keys() {
        let source = vec![(BigInt::from(0), coord(60)), (BigInt::from(10), coord(62))];
        let target = vec![(BigInt::from(5), coord(63)), (BigInt::from(10), coord(63))];
        assert_eq!(
            compose(
                &Mode::Merge(coord(1)),
                &source,
                &target,
                |point| point.0.clone(),
                |point| point.1.clone(),
                |_, _| true,
            ),
            Ok(vec![
                (BigInt::from(0), coord(60)),
                (BigInt::from(5), coord(63)),
                (BigInt::from(10), coord(63)),
            ])
        );
        assert_eq!(
            compose(
                &Mode::Merge(coord(0)),
                &source,
                &target,
                |point| point.0.clone(),
                |point| point.1.clone(),
                |_, _| true,
            ),
            Err(TransferError::Conflict(BigInt::from(10)))
        );
    }

    #[test]
    fn transplant_many_is_one_atomic_edge_and_redo_replays_it() {
        let (session, result) = transferred_session();
        assert_eq!(result.history.seq, session.history.seq + 1);
        assert_eq!(result.history.cursor, session.history.seq + 1);
        let undone = result.history.undo(execute_replay_default).unwrap();
        assert_eq!(undone.present, session.history.present);
        let redone = undone.redo(execute_replay_default).unwrap();
        assert_eq!(redone.present, result.history.present);
        let track = result.history.present.fetch_track("lead").unwrap();
        assert_eq!(
            track.patches,
            [
                pitch("src", "a", &[(0, 60), (10, 62)], track.space.version),
                pitch(
                    "new",
                    "b",
                    &[(0, 60), (5, 63), (10, 63)],
                    track.space.version,
                )
            ]
        );
    }

    #[test]
    fn annotation_preserves_edit_state_and_generation_results() {
        let (_, result) = transferred_session();
        let run = Generation {
            graph: DependencyGraph::new(vec![vec![], vec![0]]).unwrap(),
            facts: vec![
                Fact::Input {
                    track: "lead".to_owned(),
                    note: "a".to_owned(),
                    digest: "lead/a".to_owned(),
                },
                Fact::Output {
                    track: "lead".to_owned(),
                    note: "a".to_owned(),
                    channel: pin_channel::PITCH.to_owned(),
                },
            ],
        };
        let fragment = Fragment {
            track: "lead".to_owned(),
            notes: vec!["a".to_owned()],
            channels: None,
        };
        let before_inputs = run.fragment_inputs(&fragment, &result, &EmptyFactReader);
        let before_impact = run.operation_impact(&result, 0, &EmptyFactReader);
        let noted = annotate(
            &result,
            result.history.cursor,
            Annotation {
                text: "manual note".to_owned(),
                source: None,
            },
        )
        .unwrap();
        assert_eq!(noted.history, result.history);
        assert_eq!(noted.archive, result.archive);
        assert_eq!(noted.origins, result.origins);
        assert_eq!(noted.tags, result.tags);
        assert_eq!(
            run.fragment_inputs(&fragment, &noted, &EmptyFactReader),
            before_inputs
        );
        assert_eq!(
            run.operation_impact(&noted, 0, &EmptyFactReader),
            before_impact
        );
    }

    #[test]
    fn remember_does_not_move_history_or_retarget_duplicate_names() {
        let workspace = score_workspace();
        let version = workspace.fetch_track("lead").unwrap().space.version;
        let source = pitch("src", "a", &[(0, 60)], version);
        let history = SvsHistory::new(workspace, 10, 10)
            .run(
                execute_replay_default,
                &SvsCommand::AttachPatches {
                    patches: vec![source],
                    label: "Attach".to_owned(),
                },
                None,
                None,
            )
            .unwrap();
        let address = Address {
            node: history.cursor,
            track: "lead".to_owned(),
            patch: "src".to_owned(),
        };
        let saved = remember(&Session::new(history.clone()), &address, "take", "text").unwrap();
        assert_eq!(saved.history, history);
        assert_eq!(
            remember(&saved, &address, "take", "other"),
            Err(TransferError::DuplicateTag("take".to_owned()))
        );
        assert_eq!(saved.tags[0].annotation, "text");
        assert_eq!(saved.tags[0].source, address);
    }

    #[test]
    fn pitch_value_domains_stay_separate_for_measure_tolerance_and_delta() {
        let midi = PitchValue::Absolute(Pitch::Midi(coord(60)));
        let ratio = PitchValue::Absolute(Pitch::Ratio(crate::temporal::coord::div_int(
            BigInt::from(3),
            BigInt::from(2),
        )));
        let offset = PitchValue::Offset(coord(-2));
        assert!(midi.same_domain(&midi));
        assert!(ratio.same_domain(&ratio));
        assert!(offset.same_domain(&offset));
        assert!(!midi.same_domain(&ratio));
        assert!(!midi.same_domain(&offset));
        assert!(!ratio.same_domain(&offset));
        assert_eq!(PitchValue::delta(&midi, &ratio), None);
        assert_eq!(
            PitchValue::delta(&midi, &PitchValue::Absolute(Pitch::Midi(coord(62)))),
            Some(coord(2))
        );

        let source = [(BigInt::from(0), ratio.clone())];
        let target = [(BigInt::from(0), midi.clone())];
        assert_eq!(
            compose(
                &Mode::Merge(coord(1000)),
                &source,
                &target,
                |point| point.0.clone(),
                |point| point.1.measure(),
                |left, right| left.1.same_domain(&right.1),
            ),
            Err(TransferError::Conflict(BigInt::from(0)))
        );

        let reference = Slice {
            kind: point_kind::ABSOLUTE_PITCH.to_owned(),
            points: vec![(BigInt::from(0), midi)],
        };
        let observed = Slice {
            kind: point_kind::ABSOLUTE_PITCH.to_owned(),
            points: vec![(BigInt::from(0), ratio)],
        };
        assert_eq!(
            matches_feature(&Acceptance::Within(coord(1000)), &reference, &observed),
            Ok(false)
        );
    }

    #[test]
    fn custom_codec_lookup_encode_and_extract_failures_are_explicit() {
        let cent_codec = Codec {
            channel: "cent_curve".to_owned(),
            decode: Arc::new(|p| match p {
                PinPayload::PitchOffsetV2(pts) => Some(
                    pts.iter()
                        .map(|(o, v)| (o.clone(), PitchValue::Offset(v.clone())))
                        .collect(),
                ),
                _ => None,
            }),
            encode: Arc::new(|points: &Points| {
                if points.is_empty() {
                    None
                } else {
                    points
                        .iter()
                        .map(|(offset, value)| match value {
                            PitchValue::Offset(v) => Some((offset.clone(), v.clone())),
                            _ => None,
                        })
                        .collect::<Option<Vec<_>>>()
                        .map(PinPayload::PitchOffsetV2)
                }
            }),
        };
        let custom_codecs = vec![cent_codec, offset_codec()];
        let points = vec![(BigInt::from(5), PitchValue::Offset(coord(2)))];
        assert!(encode_point_kind("cent_curve", &points, &custom_codecs).is_some());
        assert_eq!(
            encode_point_kind("unknown_kind", &points, &custom_codecs),
            None
        );
        let bad_points = vec![(
            BigInt::from(5),
            PitchValue::Absolute(Pitch::Midi(coord(60))),
        )];
        assert_eq!(
            encode_point_kind("cent_curve", &bad_points, &custom_codecs),
            None
        );

        let track = Track::new(
            "lead".to_owned(),
            TrackKind::Vocal,
            (),
            SvsExtras::default(),
        );
        let p = pitch("p1", "a", &[(0, 60)], 0);
        assert_eq!(
            extract_with(&digest, &track, &p, &[offset_codec()]),
            Err(TransferError::Unsupported("p1".to_owned()))
        );
        let mismatch_codec = Codec {
            channel: "pitch".to_owned(),
            decode: Arc::new(|_| None),
            encode: Arc::new(|_| None),
        };
        assert_eq!(
            extract_with(&digest, &track, &p, &[mismatch_codec]),
            Err(TransferError::Unsupported("p1".to_owned()))
        );
    }
}
