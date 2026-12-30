//! 模型输出投影、干预合并、固定级联与输出编辑器。
//!
//! 所有摘要、模型生产与逐渲染 Warp 都由调用方显式提供。

#![allow(clippy::too_many_arguments, clippy::arc_with_non_send_sync)]

use std::sync::Arc;

use num_bigint::BigInt;
use num_traits::{ToPrimitive, Zero};

use crate::{
    editing::track::{lookup_assoc, put_assoc},
    history::HistoryError,
    pin::{PayloadSchema, payload_schema},
    pin_binding::{Evidence, inspect_aligned},
    pin_lifecycle::{
        AnchorError, PacketValues, PinPayload, SvsCommand, SvsHistory, SvsPatch, SvsTrack,
        SvsWorkspace, mk_svs_patch,
    },
    pin_transfer::replay,
    temporal::{coord::Coord, warp::Warp},
};

pub use crate::pin_lifecycle::{
    OutputBase, OutputChannel, OutputPayload, OutputPin, PinChannel, output_channel, pin_channel,
};

pub const OUTPUT_ANCHOR_VERSION: u64 = 1;
pub const OUTPUT_ANCHOR_KEY: &str = "svs.modelOutputBaseV1";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutputSegment {
    pub note_id: Option<String>,
    pub language: String,
    pub symbol: String,
    pub start_frame: u64,
    pub end_frame: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutputProjection<Values = PacketValues> {
    pub base: OutputBase<Values>,
    pub values: Values,
    pub segments: Vec<crate::pin_lifecycle::SegmentShape>,
    pub start_frame: u64,
    pub end_frame: u64,
    pub indices: Vec<u64>,
    pub frame_rate: Coord,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OutputConflictReason {
    UpstreamOutputConflict,
    OutputRegionUnavailable(String),
    BaseChanged,
    InvalidDurationBudget,
    InvalidOutputPitchPoints,
    InvalidOutputValues,
    UnknownChannel(OutputChannel),
    ModelFailed(String),
    AnchorResolutionFailed(AnchorError),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OutputEntryKind {
    Conflict,
    Model,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutputEntry {
    pub kind: OutputEntryKind,
    pub channel: OutputChannel,
    pub patch_id: Option<String>,
    pub note_id: Option<String>,
    pub reason: OutputConflictReason,
}

pub type ProjectionTable<Values = PacketValues> = Vec<(
    String,
    Result<OutputProjection<Values>, OutputConflictReason>,
)>;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutputPacket<Values = PacketValues> {
    pub channel: OutputChannel,
    pub values: Values,
    pub segments: Vec<OutputSegment>,
    pub entries: Vec<OutputEntry>,
    pub projections: Vec<(OutputChannel, ProjectionTable<Values>)>,
    pub frame_rate: Coord,
    pub frame_offset: BigInt,
    pub available: bool,
}

pub struct RenderContext<'a, Values = PacketValues, Payload = OutputPayload> {
    pub frame_warp: &'a dyn Fn(&str, &OutputPin<Values, Payload>) -> Warp,
}

fn identity_frame_warp<V, P>(_: &str, _: &OutputPin<V, P>) -> Warp {
    Warp::Identity
}

impl<'a, Values, Payload> Default for RenderContext<'a, Values, Payload> {
    fn default() -> Self {
        Self {
            frame_warp: &identity_frame_warp::<Values, Payload>,
        }
    }
}

pub type StageProjectValues<Values> = Arc<dyn Fn(&Values, u64, u64, &[u64]) -> Values>;
pub type StageValidate<Values, Payload> =
    Arc<dyn Fn(&Payload, &OutputProjection<Values>) -> Result<(), OutputConflictReason>>;
pub type StageApplyValues<Values, Payload> = Arc<
    dyn Fn(
        &[OutputSegment],
        &Values,
        &OutputProjection<Values>,
        &Payload,
    ) -> (Values, Vec<OutputSegment>),
>;
pub type StageFeatureAccepts<Values> =
    Arc<dyn Fn(&OutputBase<Values>, &OutputBase<Values>, &Coord, &Warp) -> bool>;
pub type StageValidateFeature<Values> = Arc<dyn Fn(&OutputBase<Values>, &Coord) -> bool>;

pub struct OutputStageSpec<Values = PacketValues, Payload = OutputPayload> {
    pub channel: OutputChannel,
    pub project_values: StageProjectValues<Values>,
    pub validate: StageValidate<Values, Payload>,
    pub apply_values: StageApplyValues<Values, Payload>,
    pub feature_accept: Option<StageFeatureAccepts<Values>>,
    pub validate_feature: Option<StageValidateFeature<Values>>,
    pub upstream_blockers: Vec<OutputChannel>,
    pub pin_channel: Option<String>,
}

impl<Values, Payload> Clone for OutputStageSpec<Values, Payload> {
    fn clone(&self) -> Self {
        Self {
            channel: self.channel.clone(),
            project_values: self.project_values.clone(),
            validate: self.validate.clone(),
            apply_values: self.apply_values.clone(),
            feature_accept: self.feature_accept.clone(),
            validate_feature: self.validate_feature.clone(),
            upstream_blockers: self.upstream_blockers.clone(),
            pin_channel: self.pin_channel.clone(),
        }
    }
}

impl<Values, Payload> std::fmt::Debug for OutputStageSpec<Values, Payload> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutputStageSpec")
            .field("channel", &self.channel)
            .field("upstream_blockers", &self.upstream_blockers)
            .field("pin_channel", &self.pin_channel)
            .finish()
    }
}

pub fn lookup_stage_spec<'a, Values, Payload>(
    stages: &'a [OutputStageSpec<Values, Payload>],
    channel: &str,
) -> Option<&'a OutputStageSpec<Values, Payload>> {
    stages.iter().find(|spec| spec.channel == channel)
}

pub fn project_duration_values(
    vals: &PacketValues,
    _first: u64,
    _last: u64,
    indices: &[u64],
) -> PacketValues {
    match vals {
        PacketValues::Duration(frames) => PacketValues::Duration(
            indices
                .iter()
                .map(|index| {
                    usize::try_from(*index)
                        .ok()
                        .and_then(|index| frames.get(index))
                        .copied()
                        .unwrap_or(0)
                })
                .collect(),
        ),
        PacketValues::Pitch(_) => PacketValues::Duration(Vec::new()),
    }
}

pub fn project_pitch_values(
    vals: &PacketValues,
    first: u64,
    last: u64,
    _indices: &[u64],
) -> PacketValues {
    match vals {
        PacketValues::Pitch(frames) => PacketValues::Pitch(
            frames
                .iter()
                .skip(usize::try_from(first).unwrap_or(usize::MAX))
                .take(usize::try_from(last.saturating_sub(first)).unwrap_or(usize::MAX))
                .cloned()
                .collect(),
        ),
        PacketValues::Duration(_) => PacketValues::Pitch(Vec::new()),
    }
}

pub fn validate_duration_payload(
    payload: &OutputPayload,
    projection: &OutputProjection,
) -> Result<(), OutputConflictReason> {
    if let (OutputPayload::Duration(values), PacketValues::Duration(base_values)) =
        (payload, &projection.values)
    {
        let sum = values.iter().sum::<BigInt>();
        let base_sum = base_values.iter().sum::<BigInt>();
        if values.len() == base_values.len()
            && values.iter().all(|value| value >= &BigInt::from(0))
            && sum > BigInt::from(0)
            && sum == base_sum
        {
            Ok(())
        } else {
            Err(OutputConflictReason::InvalidDurationBudget)
        }
    } else {
        Err(OutputConflictReason::InvalidOutputValues)
    }
}

fn strictly_increasing_frames(points: &[(BigInt, Coord)]) -> bool {
    points.windows(2).all(|pair| pair[0].0 < pair[1].0)
}

fn valid_pitch_point(frames: u64, point: &(BigInt, Coord)) -> bool {
    point.0 >= BigInt::from(0)
        && point.0 < BigInt::from(frames)
        && point.1 >= Coord::zero()
        && point.1 <= Coord::from_integer(BigInt::from(127))
}

pub fn validate_pitch_payload(
    payload: &OutputPayload,
    projection: &OutputProjection,
) -> Result<(), OutputConflictReason> {
    if let OutputPayload::Pitch(points) = payload {
        if points.is_empty() || points.len() > 256 {
            return Err(OutputConflictReason::InvalidOutputValues);
        }
        let frames = projection.end_frame - projection.start_frame;
        if points.iter().all(|point| valid_pitch_point(frames, point))
            && strictly_increasing_frames(points)
        {
            Ok(())
        } else {
            Err(OutputConflictReason::InvalidOutputPitchPoints)
        }
    } else {
        Err(OutputConflictReason::InvalidOutputValues)
    }
}

pub fn replace_by_index<T: Clone>(replacements: &[(u64, T)], values: &[T]) -> Vec<T> {
    values
        .iter()
        .enumerate()
        .map(|(index, value)| {
            replacements
                .iter()
                .find(|(replacement, _)| *replacement == index as u64)
                .map(|(_, replacement)| replacement.clone())
                .unwrap_or_else(|| value.clone())
        })
        .collect()
}

fn rebuild_segments(
    mut cursor: u64,
    segments: &[OutputSegment],
    durations: &[u64],
) -> Vec<OutputSegment> {
    let mut result = Vec::new();
    for (segment, duration) in segments.iter().zip(durations) {
        let mut segment = segment.clone();
        segment.start_frame = cursor;
        segment.end_frame = cursor + duration;
        cursor = segment.end_frame;
        result.push(segment);
    }
    result
}

pub fn interpolate(points: &[(BigInt, Coord)], frame: &BigInt) -> Coord {
    let Some((_, midi)) = points.first() else {
        return Coord::zero();
    };
    if points.len() == 1 {
        return midi.clone();
    }
    let mut rest = points;
    while let [(a, x), (b, y), ..] = rest {
        if frame <= b {
            if b == a {
                return x.clone();
            }
            let ratio = Coord::from_integer(frame - a) / Coord::from_integer(b - a);
            return x + (y - x) * ratio;
        }
        rest = &rest[1..];
    }
    rest.last()
        .map(|(_, midi)| midi.clone())
        .unwrap_or_else(Coord::zero)
}

fn pitch_replacements(start_frame: u64, points: &[(BigInt, Coord)]) -> Vec<(u64, Coord)> {
    let Some((first, _)) = points.first() else {
        return Vec::new();
    };
    let last = &points.last().expect("points is nonempty").0;
    if first > last {
        return Vec::new();
    }
    let count = (last - first).to_u64().unwrap_or(0).saturating_add(1);
    (0..count)
        .map(|index| {
            let frame = first + BigInt::from(index);
            let target = start_frame + frame.to_u64().unwrap_or(0);
            (target, interpolate(points, &frame))
        })
        .collect()
}

pub fn apply_duration_values(
    segs: &[OutputSegment],
    vals: &PacketValues,
    proj: &OutputProjection,
    payload: &OutputPayload,
) -> (PacketValues, Vec<OutputSegment>) {
    if let (PacketValues::Duration(durations), OutputPayload::Duration(values)) = (vals, payload) {
        let replacements = proj
            .indices
            .iter()
            .copied()
            .zip(values.iter().map(|value| value.to_u64().unwrap_or(0)))
            .collect::<Vec<_>>();
        let next_durations = replace_by_index(&replacements, durations);
        let next_segments = rebuild_segments(0, segs, &next_durations);
        (PacketValues::Duration(next_durations), next_segments)
    } else {
        (vals.clone(), segs.to_vec())
    }
}

pub fn apply_pitch_values(
    segs: &[OutputSegment],
    vals: &PacketValues,
    proj: &OutputProjection,
    payload: &OutputPayload,
) -> (PacketValues, Vec<OutputSegment>) {
    if let (PacketValues::Pitch(frames), OutputPayload::Pitch(points)) = (vals, payload) {
        let replacements = pitch_replacements(proj.start_frame, points);
        (
            PacketValues::Pitch(replace_by_index(&replacements, frames)),
            segs.to_vec(),
        )
    } else {
        (vals.clone(), segs.to_vec())
    }
}

fn covers_translation(start: &Coord, stop: &Coord, delta: &Coord, warp: &Warp) -> bool {
    match warp {
        Warp::Identity => delta == &Coord::zero(),
        Warp::Pieces(pieces) => {
            let mut cursor = start.clone();
            for piece in pieces {
                if &piece.old_stop < start || stop < &piece.old_start {
                    continue;
                }
                if piece.old_start >= piece.old_stop
                    || piece.old_start > cursor
                    || (cursor != *start && piece.old_start != cursor)
                    || piece.new_start != &piece.old_start + delta
                    || piece.new_stop != &piece.old_stop + delta
                {
                    return false;
                }
                cursor = piece.old_stop.clone();
            }
            stop <= &cursor
        }
    }
}

pub fn accepts_frames(
    reference: &OutputBase,
    observed: &OutputBase,
    tolerance: &Coord,
    warp: &Warp,
) -> bool {
    let (PacketValues::Pitch(before), PacketValues::Pitch(after)) =
        (&reference.values, &observed.values)
    else {
        return false;
    };
    let normalized = OutputBase {
        values: observed.values.clone(),
        start_frame: observed.start_frame.clone(),
        end_frame: observed.end_frame.clone(),
        ..reference.clone()
    };
    reference.channel.as_str() == output_channel::PITCH
        && tolerance >= &Coord::zero()
        && normalized == *observed
        && !before.is_empty()
        && before.len() == after.len()
        && reference.end_frame.clone() - &reference.start_frame == BigInt::from(before.len())
        && observed.end_frame.clone() - &observed.start_frame == BigInt::from(after.len())
        && covers_translation(
            &Coord::from_integer(reference.start_frame.clone()),
            &Coord::from_integer(reference.end_frame.clone()),
            &Coord::from_integer(&observed.start_frame - &reference.start_frame),
            warp,
        )
        && before
            .iter()
            .zip(after)
            .all(|(left, right)| left <= &(right + tolerance) && right <= &(left + tolerance))
}

pub fn validate_pitch_feature(reference: &OutputBase, tolerance: &Coord) -> bool {
    tolerance >= &Coord::zero()
        && match &reference.values {
            PacketValues::Pitch(values) => {
                !values.is_empty()
                    && reference.end_frame.clone() - &reference.start_frame
                        == BigInt::from(values.len())
            }
            PacketValues::Duration(_) => false,
        }
}

pub fn duration_stage_spec() -> OutputStageSpec<PacketValues, OutputPayload> {
    OutputStageSpec {
        channel: output_channel::DURATION.to_owned(),
        project_values: Arc::new(project_duration_values),
        validate: Arc::new(validate_duration_payload),
        apply_values: Arc::new(apply_duration_values),
        feature_accept: None,
        validate_feature: None,
        upstream_blockers: Vec::new(),
        pin_channel: Some(output_channel::DURATION.to_owned()),
    }
}

pub fn pitch_stage_spec() -> OutputStageSpec<PacketValues, OutputPayload> {
    OutputStageSpec {
        channel: output_channel::PITCH.to_owned(),
        project_values: Arc::new(project_pitch_values),
        validate: Arc::new(validate_pitch_payload),
        apply_values: Arc::new(apply_pitch_values),
        feature_accept: Some(Arc::new(accepts_frames)),
        validate_feature: Some(Arc::new(validate_pitch_feature)),
        upstream_blockers: vec![output_channel::DURATION.to_owned()],
        pin_channel: Some(output_channel::PITCH.to_owned()),
    }
}

pub fn default_output_stages() -> Vec<OutputStageSpec<PacketValues, OutputPayload>> {
    vec![duration_stage_spec(), pitch_stage_spec()]
}

pub fn project_values_with<Values, Payload>(
    stages: &[OutputStageSpec<Values, Payload>],
    packet: &OutputPacket<Values>,
    first: u64,
    last: u64,
    indices: &[u64],
) -> Result<Values, OutputConflictReason> {
    match lookup_stage_spec(stages, &packet.channel) {
        Some(spec) => Ok((spec.project_values)(&packet.values, first, last, indices)),
        None => Err(OutputConflictReason::UnknownChannel(packet.channel.clone())),
    }
}

pub fn project_values(
    packet: &OutputPacket,
    first: u64,
    last: u64,
    indices: &[u64],
) -> PacketValues {
    project_values_with(&default_output_stages(), packet, first, last, indices)
        .unwrap_or(PacketValues::Pitch(Vec::new()))
}

pub fn project_with<Values, Payload>(
    stages: &[OutputStageSpec<Values, Payload>],
    packet: &OutputPacket<Values>,
    note_id: &str,
) -> Result<OutputProjection<Values>, OutputConflictReason>
where
    Values: Clone,
{
    let matching = packet
        .segments
        .iter()
        .filter(|segment| segment.note_id.as_deref() == Some(note_id))
        .collect::<Vec<_>>();
    let Some(first_segment) = matching.first() else {
        return Err(OutputConflictReason::OutputRegionUnavailable(
            note_id.to_owned(),
        ));
    };
    let mut first = first_segment.start_frame;
    let mut last = first_segment.end_frame;
    for segment in &matching[1..] {
        first = first.min(segment.start_frame);
        last = last.max(segment.end_frame);
    }
    let indices = packet
        .segments
        .iter()
        .enumerate()
        .filter(|(_, segment)| segment.note_id.as_deref() == Some(note_id))
        .map(|(index, _)| index as u64)
        .collect::<Vec<_>>();
    let values = project_values_with(stages, packet, first, last, &indices)?;
    let segments = matching
        .iter()
        .map(|segment| crate::pin_lifecycle::SegmentShape {
            language: segment.language.clone(),
            phoneme: segment.symbol.clone(),
            start_offset: segment.start_frame - first,
            end_offset: segment.end_frame - first,
        })
        .collect::<Vec<_>>();
    let base = OutputBase {
        channel: packet.channel.clone(),
        start_frame: BigInt::from(first) + &packet.frame_offset,
        end_frame: BigInt::from(last) + &packet.frame_offset,
        frame_rate: packet.frame_rate.clone(),
        segments: segments.clone(),
        values: values.clone(),
    };
    Ok(OutputProjection {
        base,
        values,
        segments,
        start_frame: first,
        end_frame: last,
        indices,
        frame_rate: packet.frame_rate.clone(),
    })
}

pub fn project(
    packet: &OutputPacket,
    note_id: &str,
) -> Result<OutputProjection, OutputConflictReason> {
    project_with(&default_output_stages(), packet, note_id)
}

pub fn project_all_with<Values: Clone, Payload>(
    stages: &[OutputStageSpec<Values, Payload>],
    packet: &OutputPacket<Values>,
) -> ProjectionTable<Values> {
    let mut note_ids: Vec<&String> = Vec::new();
    for note_id in packet.segments.iter().filter_map(|s| s.note_id.as_ref()) {
        if !note_ids.contains(&note_id) {
            note_ids.push(note_id);
        }
    }
    note_ids
        .into_iter()
        .map(|note_id| {
            (
                note_id.clone(),
                project_with(stages, packet, note_id.as_str()),
            )
        })
        .collect()
}

pub fn project_all(packet: &OutputPacket) -> ProjectionTable {
    project_all_with(&default_output_stages(), packet)
}

pub fn validate_with<Values, Payload>(
    stages: &[OutputStageSpec<Values, Payload>],
    channel: &str,
    payload: &Payload,
    projection: &OutputProjection<Values>,
) -> Result<(), OutputConflictReason> {
    match lookup_stage_spec(stages, channel) {
        Some(spec) => (spec.validate)(payload, projection),
        None => Err(OutputConflictReason::UnknownChannel(channel.to_owned())),
    }
}

pub fn validate(
    channel: &str,
    payload: &OutputPayload,
    projection: &OutputProjection,
) -> Result<(), OutputConflictReason> {
    validate_with(&default_output_stages(), channel, payload, projection)
}

pub fn apply_values_with<Values: Clone, Payload>(
    stages: &[OutputStageSpec<Values, Payload>],
    packet: &OutputPacket<Values>,
    projection: &OutputProjection<Values>,
    payload: &Payload,
) -> OutputPacket<Values> {
    match lookup_stage_spec(stages, &packet.channel) {
        Some(spec) => {
            let (values, segments) =
                (spec.apply_values)(&packet.segments, &packet.values, projection, payload);
            OutputPacket {
                values,
                segments,
                ..packet.clone()
            }
        }
        None => packet.clone(),
    }
}

pub fn apply_values(
    packet: &OutputPacket,
    projection: &OutputProjection,
    payload: &OutputPayload,
) -> OutputPacket {
    apply_values_with(&default_output_stages(), packet, projection, payload)
}

pub fn supports_feature_with<Values, Payload>(
    stages: &[OutputStageSpec<Values, Payload>],
    channel: &str,
    base: &OutputBase<Values>,
    tolerance: &Coord,
) -> bool {
    match lookup_stage_spec(stages, channel) {
        Some(spec) => match (&spec.validate_feature, &spec.feature_accept) {
            (Some(valid), Some(accepts)) => {
                valid(base, tolerance) && accepts(base, base, tolerance, &Warp::Identity)
            }
            _ => false,
        },
        None => false,
    }
}

pub fn supports_feature(channel: &str, base: &OutputBase, tolerance: &Coord) -> bool {
    supports_feature_with(&default_output_stages(), channel, base, tolerance)
}

fn conflict_entry(
    channel: OutputChannel,
    patch_id: Option<String>,
    note_id: &str,
    reason: OutputConflictReason,
) -> OutputEntry {
    OutputEntry {
        kind: OutputEntryKind::Conflict,
        channel,
        patch_id,
        note_id: Some(note_id.to_owned()),
        reason,
    }
}

pub type OutputAnchorEvidence = Evidence<OutputChannel, String, OutputConflictReason>;

pub fn inspect_output(
    channel: OutputChannel,
    expected: &str,
    observed: &str,
    accepts: impl Fn(&String, &String) -> bool,
) -> OutputAnchorEvidence {
    inspect_aligned(
        channel.clone(),
        channel,
        expected.to_owned(),
        observed.to_owned(),
        accepts,
        || Ok(()),
    )
}

pub fn admit_output_with<Values, Payload>(
    stages: &[OutputStageSpec<Values, Payload>],
    evidence: &OutputAnchorEvidence,
    payload: &Payload,
    projection: &OutputProjection<Values>,
) -> Result<(), OutputConflictReason> {
    match evidence {
        Evidence::Matched { position, .. } => {
            validate_with(stages, position.as_str(), payload, projection)
        }
        Evidence::Rejected { reason, .. } => Err(reason.clone()),
        _ => Err(OutputConflictReason::BaseChanged),
    }
}

pub fn admit_output(
    evidence: &OutputAnchorEvidence,
    payload: &OutputPayload,
    projection: &OutputProjection,
) -> Result<(), OutputConflictReason> {
    admit_output_with(&default_output_stages(), evidence, payload, projection)
}

pub fn check_output_with<Values, Payload>(
    stages: &[OutputStageSpec<Values, Payload>],
    channel: &str,
    payload: &Payload,
    projection: &OutputProjection<Values>,
    expected: &str,
    observed: &str,
) -> Result<(), OutputConflictReason> {
    admit_output_with(
        stages,
        &inspect_output(
            channel.to_owned(),
            expected,
            observed,
            |expected, observed| expected == observed,
        ),
        payload,
        projection,
    )
}

pub fn check_output(
    channel: &str,
    payload: &OutputPayload,
    projection: &OutputProjection,
    expected: &str,
    observed: &str,
) -> Result<(), OutputConflictReason> {
    check_output_with(
        &default_output_stages(),
        channel,
        payload,
        projection,
        expected,
        observed,
    )
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutputAnchorCapture<Values = PacketValues> {
    pub expected: String,
    pub feature: Option<Box<(OutputBase<Values>, Coord)>>,
}

pub fn validate_output_capture_with<Values, Payload>(
    stages: &[OutputStageSpec<Values, Payload>],
    capture: &OutputAnchorCapture<Values>,
) -> Result<(), String> {
    if let Some(feature) = &capture.feature {
        let (reference, tolerance) = feature.as_ref();
        if tolerance < &Coord::zero() {
            return Err("negative tolerance".to_owned());
        }
        let spec = lookup_stage_spec(stages, &reference.channel)
            .ok_or_else(|| "unsupported feature channel".to_owned())?;
        if spec.feature_accept.is_none() || spec.validate_feature.is_none() {
            return Err("unsupported feature channel".to_owned());
        }
        let valid = spec.validate_feature.as_ref().expect("checked is_some");
        if !valid(reference, tolerance) {
            return Err("invalid feature extent".to_owned());
        }
    }
    Ok(())
}

pub fn validate_output_capture(capture: &OutputAnchorCapture) -> Result<(), String> {
    validate_output_capture_with(&default_output_stages(), capture)
}

pub fn evaluate_output_anchor_with<Values: Clone, Payload>(
    digest: &dyn Fn(&OutputBase<Values>) -> String,
    channel: &str,
    pin: &OutputPin<Values, Payload>,
    projection: &OutputProjection<Values>,
    warp: &Warp,
    stages: &[OutputStageSpec<Values, Payload>],
) -> Result<OutputAnchorEvidence, AnchorError> {
    if pin.anchor_version != OUTPUT_ANCHOR_VERSION {
        return Err(AnchorError::UnsupportedVersion(
            OUTPUT_ANCHOR_KEY.to_owned(),
            pin.anchor_version,
        ));
    }
    let capture = OutputAnchorCapture {
        expected: pin.base_digest.clone(),
        feature: pin.feature.clone(),
    };
    validate_output_capture_with(stages, &capture).map_err(|detail| {
        AnchorError::InvalidCapture(OUTPUT_ANCHOR_KEY.to_owned(), pin.anchor_version, detail)
    })?;
    let observed = digest(&projection.base);
    Ok(inspect_output(
        channel.to_owned(),
        &capture.expected,
        &observed,
        |expected, _| match &capture.feature {
            None => expected == &observed,
            Some(feature) => {
                let (reference, tolerance) = feature.as_ref();
                pin.channel == channel
                    && digest(reference).as_str() == expected.as_str()
                    && match lookup_stage_spec(stages, channel) {
                        Some(spec) => spec.feature_accept.as_ref().is_some_and(|accepts| {
                            accepts(reference, &projection.base, tolerance, warp)
                        }),
                        None => false,
                    }
            }
        },
    ))
}

pub fn evaluate_output_anchor(
    digest: &dyn Fn(&OutputBase) -> String,
    channel: &str,
    pin: &OutputPin,
    projection: &OutputProjection,
    warp: &Warp,
) -> Result<OutputAnchorEvidence, AnchorError> {
    evaluate_output_anchor_with(
        digest,
        channel,
        pin,
        projection,
        warp,
        &default_output_stages(),
    )
}

pub fn check_pin_output_with<Values: Clone, Payload>(
    stages: &[OutputStageSpec<Values, Payload>],
    digest: &dyn Fn(&OutputBase<Values>) -> String,
    channel: &str,
    pin: &OutputPin<Values, Payload>,
    projection: &OutputProjection<Values>,
    warp: &Warp,
) -> Result<(), OutputConflictReason> {
    match evaluate_output_anchor_with(digest, channel, pin, projection, warp, stages) {
        Err(reason) => Err(OutputConflictReason::AnchorResolutionFailed(reason)),
        Ok(evidence) => admit_output_with(stages, &evidence, &pin.payload, projection),
    }
}

pub fn check_pin_output(
    digest: &dyn Fn(&OutputBase) -> String,
    channel: &str,
    pin: &OutputPin,
    projection: &OutputProjection,
    warp: &Warp,
) -> Result<(), OutputConflictReason> {
    check_pin_output_with(
        &default_output_stages(),
        digest,
        channel,
        pin,
        projection,
        warp,
    )
}

pub fn merge_with<Values: Clone, Payload>(
    stages: &[OutputStageSpec<Values, Payload>],
    digest: &dyn Fn(&OutputBase<Values>) -> String,
    packet: &OutputPacket<Values>,
    pins: &[(String, OutputPin<Values, Payload>)],
    context: &RenderContext<'_, Values, Payload>,
) -> OutputPacket<Values> {
    let projections = if packet.available {
        project_all_with(stages, packet)
    } else {
        Vec::new()
    };
    let upstream_clean = packet.entries.is_empty();
    let mut result = OutputPacket {
        projections: put_assoc(
            &packet.projections,
            packet.channel.clone(),
            projections.clone(),
        ),
        ..packet.clone()
    };
    for (note_id, pin) in pins {
        if !upstream_clean {
            result.entries.push(conflict_entry(
                result.channel.clone(),
                pin.patch_id.clone(),
                note_id,
                OutputConflictReason::UpstreamOutputConflict,
            ));
            continue;
        }
        match lookup_assoc(&projections, note_id) {
            None => result.entries.push(conflict_entry(
                result.channel.clone(),
                pin.patch_id.clone(),
                note_id,
                OutputConflictReason::OutputRegionUnavailable(note_id.clone()),
            )),
            Some(Err(reason)) => result.entries.push(conflict_entry(
                result.channel.clone(),
                pin.patch_id.clone(),
                note_id,
                reason.clone(),
            )),
            Some(Ok(projection)) => {
                let warp = (context.frame_warp)(note_id, pin);
                match check_pin_output_with(stages, digest, &result.channel, pin, projection, &warp)
                {
                    Ok(()) => {
                        result = apply_values_with(stages, &result, projection, &pin.payload);
                    }
                    Err(reason) => result.entries.push(conflict_entry(
                        result.channel.clone(),
                        pin.patch_id.clone(),
                        note_id,
                        reason,
                    )),
                }
            }
        }
    }
    result
}

pub fn merge(
    digest: &dyn Fn(&OutputBase) -> String,
    packet: &OutputPacket,
    pins: &[(String, OutputPin)],
    context: &RenderContext<'_>,
) -> OutputPacket {
    merge_with(&default_output_stages(), digest, packet, pins, context)
}

pub trait OutputProducer {
    fn run_duration(&self) -> Result<OutputPacket, String>;
    fn run_pitch(&self, after_duration: &OutputPacket) -> Result<OutputPacket, String>;
}

pub type ModelStageRun = Arc<dyn Fn(&OutputPacket) -> Result<OutputPacket, String>>;

pub struct ModelStage {
    pub channel: OutputChannel,
    pub run: ModelStageRun,
    pub empty_values: PacketValues,
}

impl Clone for ModelStage {
    fn clone(&self) -> Self {
        Self {
            channel: self.channel.clone(),
            run: self.run.clone(),
            empty_values: self.empty_values.clone(),
        }
    }
}

impl std::fmt::Debug for ModelStage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModelStage")
            .field("channel", &self.channel)
            .finish()
    }
}

pub fn seed_packet(channel: &str, values: &PacketValues) -> OutputPacket {
    OutputPacket {
        channel: channel.to_owned(),
        values: values.clone(),
        segments: Vec::new(),
        entries: Vec::new(),
        projections: Vec::new(),
        frame_rate: Coord::from_integer(BigInt::from(100)),
        frame_offset: BigInt::from(0),
        available: true,
    }
}

pub fn run_model_stages(
    digest: &dyn Fn(&OutputBase) -> String,
    stages: &[ModelStage],
    pins_by_channel: &[(OutputChannel, Vec<(String, OutputPin)>)],
    context: &RenderContext<'_>,
    stage_specs: &[OutputStageSpec<PacketValues, OutputPayload>],
) -> Result<OutputPacket, String> {
    let initial = match stages.first() {
        Some(first) => seed_packet(&first.channel, &first.empty_values),
        None => seed_packet(output_channel::PITCH, &PacketValues::Pitch(Vec::new())),
    };
    let mut prev: Option<OutputPacket> = None;
    for stage in stages {
        let input = prev
            .clone()
            .unwrap_or_else(|| seed_packet(&stage.channel, &stage.empty_values));
        let merge_pins = lookup_assoc(pins_by_channel, &stage.channel)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let merged = match (stage.run)(&input) {
            Ok(raw) => {
                let next = match &prev {
                    None => raw,
                    Some(upstream) => OutputPacket {
                        channel: stage.channel.clone(),
                        projections: upstream.projections.clone(),
                        ..raw
                    },
                };
                merge_with(stage_specs, digest, &next, merge_pins, context)
            }
            Err(err) if prev.is_none() => return Err(err),
            Err(reason) => {
                let failed = OutputPacket {
                    channel: stage.channel.clone(),
                    values: stage.empty_values.clone(),
                    entries: prev
                        .as_ref()
                        .expect("non-first stage has upstream")
                        .entries
                        .iter()
                        .cloned()
                        .chain([OutputEntry {
                            kind: OutputEntryKind::Model,
                            channel: stage.channel.clone(),
                            patch_id: None,
                            note_id: None,
                            reason: OutputConflictReason::ModelFailed(reason),
                        }])
                        .collect(),
                    available: false,
                    ..prev.clone().expect("non-first stage has upstream")
                };
                return Ok(merge_with(
                    stage_specs,
                    digest,
                    &failed,
                    merge_pins,
                    context,
                ));
            }
        };
        prev = Some(merged);
    }
    Ok(prev.unwrap_or(initial))
}

pub fn default_model_stages(producer: Arc<dyn OutputProducer>) -> Vec<ModelStage> {
    let duration_producer = producer.clone();
    vec![
        ModelStage {
            channel: output_channel::DURATION.to_owned(),
            run: Arc::new(move |_| duration_producer.run_duration()),
            empty_values: PacketValues::Duration(Vec::new()),
        },
        ModelStage {
            channel: output_channel::PITCH.to_owned(),
            run: Arc::new(move |prev| producer.run_pitch(prev)),
            empty_values: PacketValues::Pitch(Vec::new()),
        },
    ]
}

pub fn default_pins_by_channel(
    duration_pins: &[(String, OutputPin)],
    pitch_pins: &[(String, OutputPin)],
) -> Vec<(OutputChannel, Vec<(String, OutputPin)>)> {
    vec![
        (output_channel::DURATION.to_owned(), duration_pins.to_vec()),
        (output_channel::PITCH.to_owned(), pitch_pins.to_vec()),
    ]
}

pub fn run_pipeline(
    digest: &dyn Fn(&OutputBase) -> String,
    producer: &dyn OutputProducer,
    duration_pins: &[(String, OutputPin)],
    pitch_pins: &[(String, OutputPin)],
    context: &RenderContext<'_>,
) -> Result<OutputPacket, String> {
    let duration = producer.run_duration()?;
    let after_duration = merge(digest, &duration, duration_pins, context);
    let pitch = match producer.run_pitch(&after_duration) {
        Ok(packet) => OutputPacket {
            channel: output_channel::PITCH.to_owned(),
            projections: after_duration.projections.clone(),
            ..packet
        },
        Err(reason) => OutputPacket {
            channel: output_channel::PITCH.to_owned(),
            values: PacketValues::Pitch(Vec::new()),
            entries: after_duration
                .entries
                .iter()
                .cloned()
                .chain([OutputEntry {
                    kind: OutputEntryKind::Model,
                    channel: output_channel::PITCH.to_owned(),
                    patch_id: None,
                    note_id: None,
                    reason: OutputConflictReason::ModelFailed(reason),
                }])
                .collect(),
            available: false,
            ..after_duration.clone()
        },
    };
    Ok(merge(digest, &pitch, pitch_pins, context))
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChannelPinRef {
    pub note_id: String,
    pub schema: PayloadSchema,
}

pub fn is_output_schema(schema: impl AsRef<str>) -> bool {
    schema.as_ref() == payload_schema::MODEL_OUTPUT_V1
}

pub fn split_pins(pins: &[ChannelPinRef]) -> (Vec<ChannelPinRef>, Vec<ChannelPinRef>) {
    (
        pins.iter()
            .filter(|pin| is_output_schema(&pin.schema))
            .cloned()
            .collect(),
        pins.iter()
            .filter(|pin| !is_output_schema(&pin.schema))
            .cloned()
            .collect(),
    )
}

pub fn has_output_pins(pins: &[ChannelPinRef]) -> bool {
    pins.iter().any(|pin| is_output_schema(&pin.schema))
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExtractedRegion {
    pub projection: OutputProjection,
    pub blocked: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExtractedOutput {
    pub regions: Vec<((String, OutputChannel), ExtractedRegion)>,
    pub entries: Vec<OutputEntry>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OutputEditorError {
    UpstreamOutputConflict,
    OutputRegionUnavailable(String, OutputChannel),
    OutputContextChanged,
    OrdinaryPinRequiresExplicitRemoval,
    OutputPinNotFound(String),
    InvalidPayload(OutputConflictReason),
    InvalidFeature,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SlotPatch {
    pub id: String,
    pub note_id: String,
    pub channel: OutputChannel,
    pub schema: PayloadSchema,
    pub base_digest: String,
    pub payload: Option<OutputPayload>,
    pub feature: Option<Box<(OutputBase, Coord)>>,
    pub anchor_version: u64,
}

impl SlotPatch {
    pub fn to_output_pin(&self) -> Result<(String, OutputPin), OutputEditorError> {
        if self.schema != payload_schema::MODEL_OUTPUT_V1 {
            return Err(OutputEditorError::OrdinaryPinRequiresExplicitRemoval);
        }
        let payload = self
            .payload
            .clone()
            .ok_or_else(|| OutputEditorError::OutputPinNotFound(self.id.clone()))?;
        Ok((
            self.note_id.clone(),
            OutputPin {
                patch_id: Some(self.id.clone()),
                channel: self.channel.clone(),
                base_digest: self.base_digest.clone(),
                payload,
                feature: self.feature.clone(),
                anchor_version: self.anchor_version,
            },
        ))
    }
}

pub fn output_patch(track: &SvsTrack, slot: &SlotPatch) -> Result<SvsPatch, OutputEditorError> {
    let (note_id, pin) = slot.to_output_pin()?;
    let channel = lookup_stage_spec(&default_output_stages(), &pin.channel)
        .and_then(|spec| spec.pin_channel.clone())
        .unwrap_or_else(|| pin.channel.clone());
    let mut patch = mk_svs_patch(
        &slot.id,
        &track.id,
        &note_id,
        channel,
        &pin.base_digest,
        PinPayload::ModelOutputV1 {
            channel: pin.channel,
            payload: pin.payload,
            feature: pin.feature,
        },
        track.space.version,
    );
    patch.anchor_version = pin.anchor_version;
    Ok(patch)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OutputRepatchStatus {
    Repatched,
    Degraded(OutputEditorError),
}

pub fn is_channel_blocked_with(
    stages: &[OutputStageSpec<PacketValues, OutputPayload>],
    channel: &str,
    entries: &[OutputEntry],
) -> bool {
    lookup_stage_spec(stages, channel).is_some_and(|spec| {
        spec.upstream_blockers
            .iter()
            .any(|dep| entries.iter().any(|entry| &entry.channel == dep))
    })
}

pub fn is_channel_blocked(channel: &str, entries: &[OutputEntry]) -> bool {
    is_channel_blocked_with(&default_output_stages(), channel, entries)
}

pub fn extract_from_packets_with(
    stages: &[OutputStageSpec<PacketValues, OutputPayload>],
    packets: &[OutputPacket],
) -> ExtractedOutput {
    let mut regions = Vec::new();
    let mut entries = Vec::new();
    for packet in packets {
        for (channel, table) in &packet.projections {
            for (note_id, result) in table {
                if let Ok(projection) = result {
                    let region = ExtractedRegion {
                        projection: projection.clone(),
                        blocked: is_channel_blocked_with(stages, channel, &packet.entries),
                    };
                    regions = put_assoc(&regions, (note_id.clone(), channel.clone()), region);
                }
            }
        }
        entries.extend(packet.entries.clone());
    }
    ExtractedOutput { regions, entries }
}

pub fn extract_from_packets(packets: &[OutputPacket]) -> ExtractedOutput {
    extract_from_packets_with(&default_output_stages(), packets)
}

pub fn fetch_region(
    extracted: &ExtractedOutput,
    note_id: &str,
    channel: &str,
) -> Result<OutputProjection, OutputEditorError> {
    let key = (note_id.to_owned(), channel.to_owned());
    match lookup_assoc(&extracted.regions, &key) {
        Some(region) if region.blocked => Err(OutputEditorError::UpstreamOutputConflict),
        Some(region) => Ok(region.projection.clone()),
        None => Err(OutputEditorError::OutputRegionUnavailable(
            note_id.to_owned(),
            channel.to_owned(),
        )),
    }
}

fn same_slot(note_id: &str, channel: &str, patch: &SlotPatch) -> bool {
    patch.channel == channel && patch.note_id == note_id
}

pub fn put_projection_with(
    stages: &[OutputStageSpec<PacketValues, OutputPayload>],
    digest: &dyn Fn(&OutputBase) -> String,
    patches: &[SlotPatch],
    new_patch_id: &str,
    note_id: &str,
    channel: &str,
    payload: &OutputPayload,
    projection: &OutputProjection,
    expected: Option<&str>,
    tolerance: Option<&Coord>,
) -> Result<Vec<SlotPatch>, OutputEditorError> {
    let observed = digest(&projection.base);
    match check_output_with(
        stages,
        channel,
        payload,
        projection,
        expected.unwrap_or(&observed),
        &observed,
    ) {
        Err(OutputConflictReason::BaseChanged) => {
            return Err(OutputEditorError::OutputContextChanged);
        }
        Err(reason) => return Err(OutputEditorError::InvalidPayload(reason)),
        Ok(()) => {}
    }
    let existing = patches
        .iter()
        .filter(|patch| same_slot(note_id, channel, patch))
        .collect::<Vec<_>>();
    if !existing.iter().all(|patch| is_output_schema(&patch.schema)) {
        return Err(OutputEditorError::OrdinaryPinRequiresExplicitRemoval);
    }
    if tolerance
        .is_some_and(|value| !supports_feature_with(stages, channel, &projection.base, value))
    {
        return Err(OutputEditorError::InvalidFeature);
    }
    let mut kept = patches
        .iter()
        .filter(|patch| !same_slot(note_id, channel, patch))
        .cloned()
        .collect::<Vec<_>>();
    kept.push(SlotPatch {
        id: new_patch_id.to_owned(),
        note_id: note_id.to_owned(),
        channel: channel.to_owned(),
        schema: payload_schema::MODEL_OUTPUT_V1.to_owned(),
        base_digest: observed,
        payload: Some(payload.clone()),
        feature: tolerance.map(|value| Box::new((projection.base.clone(), value.clone()))),
        anchor_version: OUTPUT_ANCHOR_VERSION,
    });
    Ok(kept)
}

pub fn put_projection(
    digest: &dyn Fn(&OutputBase) -> String,
    patches: &[SlotPatch],
    new_patch_id: &str,
    note_id: &str,
    channel: &str,
    payload: &OutputPayload,
    projection: &OutputProjection,
    expected: Option<&str>,
    tolerance: Option<&Coord>,
) -> Result<Vec<SlotPatch>, OutputEditorError> {
    put_projection_with(
        &default_output_stages(),
        digest,
        patches,
        new_patch_id,
        note_id,
        channel,
        payload,
        projection,
        expected,
        tolerance,
    )
}

pub fn output_put(
    digest: &dyn Fn(&OutputBase) -> String,
    extracted: &ExtractedOutput,
    patches: &[SlotPatch],
    new_patch_id: &str,
    note_id: &str,
    channel: &str,
    payload: &OutputPayload,
    expected_digest: &str,
    tolerance: Option<&Coord>,
) -> Result<Vec<SlotPatch>, OutputEditorError> {
    let projection = fetch_region(extracted, note_id, channel)?;
    put_projection(
        digest,
        patches,
        new_patch_id,
        note_id,
        channel,
        payload,
        &projection,
        Some(expected_digest),
        tolerance,
    )
}

pub fn output_repatch(
    digest: &dyn Fn(&OutputBase) -> String,
    extracted: &ExtractedOutput,
    patches: &[SlotPatch],
    patch_id: &str,
    new_patch_id: &str,
) -> Result<(Vec<SlotPatch>, OutputRepatchStatus), OutputEditorError> {
    let Some(patch) = patches.iter().find(|patch| patch.id == patch_id) else {
        return Err(OutputEditorError::OutputPinNotFound(patch_id.to_owned()));
    };
    if patch.schema != payload_schema::MODEL_OUTPUT_V1 {
        return Err(OutputEditorError::OutputPinNotFound(patch_id.to_owned()));
    }
    let Some(payload) = &patch.payload else {
        return Err(OutputEditorError::OutputPinNotFound(patch_id.to_owned()));
    };
    let projection = fetch_region(extracted, &patch.note_id, &patch.channel)?;
    match put_projection(
        digest,
        patches,
        new_patch_id,
        &patch.note_id,
        &patch.channel,
        payload,
        &projection,
        None,
        patch.feature.as_ref().map(|feature| &feature.1),
    ) {
        Ok(next) => Ok((next, OutputRepatchStatus::Repatched)),
        Err(reason) => Ok((patches.to_vec(), OutputRepatchStatus::Degraded(reason))),
    }
}

/// Output 使用的真实 SVS History 重放入口。
pub fn run_history(
    history: &SvsHistory,
    command: &SvsCommand,
) -> Result<SvsHistory, HistoryError<crate::editing::workspace::WorkspaceError>> {
    history.run(replay, command, None, None)
}

pub fn restore_history(
    snapshot: &crate::history::HistorySnapshot<SvsWorkspace, SvsCommand>,
) -> Result<SvsHistory, HistoryError<crate::editing::workspace::WorkspaceError>> {
    snapshot.restore(replay)
}

pub fn undo_history(
    history: &SvsHistory,
) -> Result<SvsHistory, HistoryError<crate::editing::workspace::WorkspaceError>> {
    history.undo(replay)
}

pub fn redo_history(
    history: &SvsHistory,
) -> Result<SvsHistory, HistoryError<crate::editing::workspace::WorkspaceError>> {
    history.redo(replay)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::temporal::warp::Piece;

    fn coord(value: i64) -> Coord {
        Coord::from_integer(BigInt::from(value))
    }

    fn projection(channel: &str, values: PacketValues, frames: u64) -> OutputProjection {
        let base = OutputBase {
            channel: channel.to_owned(),
            start_frame: BigInt::from(0),
            end_frame: BigInt::from(frames),
            frame_rate: coord(100),
            segments: Vec::new(),
            values: values.clone(),
        };
        OutputProjection {
            base,
            values,
            segments: Vec::new(),
            start_frame: 0,
            end_frame: frames,
            indices: Vec::new(),
            frame_rate: coord(100),
        }
    }

    fn output_pin(_base: &OutputBase) -> OutputPin {
        OutputPin {
            patch_id: Some("p".to_owned()),
            channel: output_channel::PITCH.to_owned(),
            base_digest: "signed".to_owned(),
            payload: OutputPayload::Pitch(vec![(BigInt::from(0), coord(65))]),
            feature: None,
            anchor_version: OUTPUT_ANCHOR_VERSION,
        }
    }

    #[test]
    fn pitch_validation_accepts_256_and_rejects_257_points() {
        let projection = projection(
            output_channel::PITCH,
            PacketValues::Pitch(vec![coord(60); 256]),
            256,
        );
        let points = (0..256)
            .map(|frame| (BigInt::from(frame), coord(60)))
            .collect::<Vec<_>>();
        assert_eq!(
            validate(
                output_channel::PITCH,
                &OutputPayload::Pitch(points.clone()),
                &projection,
            ),
            Ok(())
        );
        let mut too_many = points.clone();
        too_many.push((BigInt::from(256), coord(60)));
        assert_eq!(
            validate(
                output_channel::PITCH,
                &OutputPayload::Pitch(too_many),
                &projection,
            ),
            Err(OutputConflictReason::InvalidOutputValues)
        );
        assert_eq!(
            validate("unknown_stage", &OutputPayload::Pitch(points), &projection),
            Err(OutputConflictReason::UnknownChannel(
                "unknown_stage".to_owned()
            ))
        );
    }

    #[test]
    fn duration_zero_total_is_rejected_even_when_budget_matches() {
        let projection = projection(
            output_channel::DURATION,
            PacketValues::Duration(vec![0, 0]),
            0,
        );
        assert_eq!(
            validate(
                output_channel::DURATION,
                &OutputPayload::Duration(vec![BigInt::from(0), BigInt::from(0)]),
                &projection,
            ),
            Err(OutputConflictReason::InvalidDurationBudget)
        );
    }

    #[test]
    fn pipeline_run_duration_failure_prevents_pitch_producer() {
        struct FailingDuration;
        impl OutputProducer for FailingDuration {
            fn run_duration(&self) -> Result<OutputPacket, String> {
                Err("duration_unavailable".to_owned())
            }

            fn run_pitch(&self, _: &OutputPacket) -> Result<OutputPacket, String> {
                Err("pitch_must_not_run".to_owned())
            }
        }
        assert_eq!(
            run_pipeline(
                &|_| "unused".to_owned(),
                &FailingDuration,
                &[],
                &[],
                &RenderContext::default(),
            ),
            Err("duration_unavailable".to_owned())
        );
    }

    #[test]
    fn same_stage_conflict_does_not_block_a_sibling_note() {
        let packet = OutputPacket {
            channel: output_channel::DURATION.to_owned(),
            values: PacketValues::Duration(vec![20, 28, 10, 22]),
            segments: vec![
                OutputSegment {
                    note_id: Some("n1".to_owned()),
                    language: "zh".to_owned(),
                    symbol: "l".to_owned(),
                    start_frame: 0,
                    end_frame: 20,
                },
                OutputSegment {
                    note_id: Some("n1".to_owned()),
                    language: "zh".to_owned(),
                    symbol: "a".to_owned(),
                    start_frame: 20,
                    end_frame: 48,
                },
                OutputSegment {
                    note_id: Some("n2".to_owned()),
                    language: "zh".to_owned(),
                    symbol: "m".to_owned(),
                    start_frame: 48,
                    end_frame: 58,
                },
                OutputSegment {
                    note_id: Some("n2".to_owned()),
                    language: "zh".to_owned(),
                    symbol: "i".to_owned(),
                    start_frame: 58,
                    end_frame: 80,
                },
            ],
            entries: Vec::new(),
            projections: Vec::new(),
            frame_rate: coord(100),
            frame_offset: BigInt::from(0),
            available: true,
        };
        let n2 = project(&packet, "n2").unwrap();
        let digest = |base: &OutputBase| {
            format!(
                "{}:{}:{}",
                base.start_frame,
                base.end_frame,
                match &base.values {
                    PacketValues::Duration(values) => values.iter().sum::<u64>(),
                    PacketValues::Pitch(_) => 0,
                }
            )
        };
        let mut stale = output_pin(&n2.base);
        stale.channel = output_channel::DURATION.to_owned();
        stale.payload = OutputPayload::Duration(vec![BigInt::from(18), BigInt::from(30)]);
        stale.base_digest = "stale".to_owned();
        let mut valid = stale.clone();
        valid.patch_id = Some("p2".to_owned());
        valid.base_digest = digest(&n2.base);
        valid.payload = OutputPayload::Duration(vec![BigInt::from(12), BigInt::from(20)]);
        let merged = merge(
            &digest,
            &packet,
            &[("n1".to_owned(), stale), ("n2".to_owned(), valid)],
            &RenderContext::default(),
        );
        assert_eq!(merged.values, PacketValues::Duration(vec![20, 28, 12, 20]));
        assert_eq!(merged.entries.len(), 1);
        assert_eq!(merged.entries[0].patch_id.as_deref(), Some("p"));
        assert_eq!(merged.entries[0].reason, OutputConflictReason::BaseChanged);
    }

    #[test]
    fn feature_capture_errors_and_versions_remain_distinct() {
        let projection = projection(
            output_channel::PITCH,
            PacketValues::Pitch(vec![coord(60); 4]),
            4,
        );
        let pin = output_pin(&projection.base);
        for (feature, detail) in [
            (coord(-1), "negative tolerance"),
            (coord(0), "invalid feature extent"),
        ] {
            let mut reference = projection.base.clone();
            if detail == "invalid feature extent" {
                reference.end_frame += 1;
            }
            let invalid = OutputPin {
                feature: Some(Box::new((reference, feature))),
                ..pin.clone()
            };
            assert_eq!(
                check_pin_output(
                    &|_| "observed".to_owned(),
                    output_channel::PITCH,
                    &invalid,
                    &projection,
                    &Warp::Identity,
                ),
                Err(OutputConflictReason::AnchorResolutionFailed(
                    AnchorError::InvalidCapture(
                        OUTPUT_ANCHOR_KEY.to_owned(),
                        OUTPUT_ANCHOR_VERSION,
                        detail.to_owned(),
                    ),
                ))
            );
        }
        let unsupported_channel = OutputPin {
            feature: Some(Box::new((
                OutputBase {
                    channel: output_channel::DURATION.to_owned(),
                    ..projection.base.clone()
                },
                coord(0),
            ))),
            ..pin.clone()
        };
        assert_eq!(
            check_pin_output(
                &|_| "observed".to_owned(),
                output_channel::PITCH,
                &unsupported_channel,
                &projection,
                &Warp::Identity,
            ),
            Err(OutputConflictReason::AnchorResolutionFailed(
                AnchorError::InvalidCapture(
                    OUTPUT_ANCHOR_KEY.to_owned(),
                    1,
                    "unsupported feature channel".to_owned(),
                ),
            ))
        );
        let invalid_values = OutputPin {
            feature: Some(Box::new((
                OutputBase {
                    values: PacketValues::Duration(vec![4]),
                    ..projection.base.clone()
                },
                coord(0),
            ))),
            ..pin.clone()
        };
        assert_eq!(
            check_pin_output(
                &|_| "observed".to_owned(),
                output_channel::PITCH,
                &invalid_values,
                &projection,
                &Warp::Identity,
            ),
            Err(OutputConflictReason::AnchorResolutionFailed(
                AnchorError::InvalidCapture(
                    OUTPUT_ANCHOR_KEY.to_owned(),
                    1,
                    "invalid feature extent".to_owned(),
                ),
            ))
        );
        let unknown = OutputPin {
            anchor_version: 99,
            feature: Some(Box::new((projection.base.clone(), coord(-1)))),
            ..pin
        };
        assert_eq!(
            evaluate_output_anchor(
                &|_| "observed".to_owned(),
                output_channel::PITCH,
                &unknown,
                &projection,
                &Warp::Identity,
            ),
            Err(AnchorError::UnsupportedVersion(
                OUTPUT_ANCHOR_KEY.to_owned(),
                99,
            ))
        );
    }

    #[test]
    fn translation_coverage_rejects_equal_endpoint_resampling_and_gaps() {
        let reference = projection(
            output_channel::PITCH,
            PacketValues::Pitch(vec![coord(60); 4]),
            4,
        )
        .base;
        let observed = OutputBase {
            start_frame: BigInt::from(10),
            end_frame: BigInt::from(14),
            ..reference.clone()
        };
        let piece = |old_stop, new_stop| Piece {
            old_start: coord(0),
            old_stop: coord(old_stop),
            new_start: coord(10),
            new_stop: coord(new_stop),
        };
        assert!(accepts_frames(
            &reference,
            &observed,
            &coord(0),
            &Warp::Pieces(vec![piece(4, 14)]),
        ));
        assert!(!accepts_frames(
            &reference,
            &observed,
            &coord(0),
            &Warp::Pieces(vec![piece(4, 15)]),
        ));
        assert!(!accepts_frames(
            &reference,
            &observed,
            &coord(0),
            &Warp::Pieces(Vec::new()),
        ));
    }

    #[derive(Clone, Debug, Eq, PartialEq)]
    struct CustomCurvePayload {
        points: Vec<(BigInt, Coord)>,
    }

    fn linear_stage(
        channel: &str,
        lo: i64,
        hi: i64,
    ) -> OutputStageSpec<Vec<Coord>, CustomCurvePayload> {
        OutputStageSpec {
            channel: channel.to_owned(),
            project_values: Arc::new(|vals: &Vec<Coord>, first, last, _| {
                vals.iter()
                    .skip(first as usize)
                    .take(last.saturating_sub(first) as usize)
                    .cloned()
                    .collect()
            }),
            validate: Arc::new(
                move |payload: &CustomCurvePayload, proj: &OutputProjection<Vec<Coord>>| {
                    let span_len = BigInt::from(proj.end_frame - proj.start_frame);
                    if payload
                        .points
                        .iter()
                        .all(|(f, _)| f >= &BigInt::from(0) && f < &span_len)
                        && payload
                            .points
                            .iter()
                            .all(|(_, v)| v >= &coord(lo) && v <= &coord(hi))
                    {
                        Ok(())
                    } else {
                        Err(OutputConflictReason::InvalidOutputValues)
                    }
                },
            ),
            apply_values: Arc::new(
                |segs: &[OutputSegment],
                 vals: &Vec<Coord>,
                 proj: &OutputProjection<Vec<Coord>>,
                 payload: &CustomCurvePayload| {
                    let repls = payload
                        .points
                        .iter()
                        .map(|(f, v)| (proj.start_frame + f.to_u64().unwrap_or(0), v.clone()))
                        .collect::<Vec<_>>();
                    (replace_by_index(&repls, vals), segs.to_vec())
                },
            ),
            feature_accept: None,
            validate_feature: None,
            upstream_blockers: Vec::new(),
            pin_channel: None,
        }
    }

    fn linear_stages() -> Vec<OutputStageSpec<Vec<Coord>, CustomCurvePayload>> {
        vec![
            linear_stage("energy", 0, 1),
            linear_stage("tension", -12, 12),
        ]
    }

    fn linear_packet(channel: &str) -> OutputPacket<Vec<Coord>> {
        OutputPacket {
            channel: channel.to_owned(),
            values: vec![coord(10), coord(20), coord(30), coord(40)],
            segments: vec![OutputSegment {
                note_id: Some("n1".to_owned()),
                language: "en".to_owned(),
                symbol: "a".to_owned(),
                start_frame: 0,
                end_frame: 4,
            }],
            entries: Vec::new(),
            projections: Vec::new(),
            frame_rate: coord(100),
            frame_offset: BigInt::from(0),
            available: true,
        }
    }

    fn linear_proj(ch: &str) -> OutputProjection<Vec<Coord>> {
        project_with(&linear_stages(), &linear_packet(ch), "n1").unwrap()
    }

    #[test]
    fn custom_list_coord_stage_projects_validates_applies_and_merges() {
        for ch in ["energy", "tension"] {
            assert_eq!(
                project_with(&linear_stages(), &linear_packet(ch), "n1").map(|p| p.values),
                Ok(vec![coord(10), coord(20), coord(30), coord(40)])
            );
        }
        assert_eq!(
            validate_with(
                &linear_stages(),
                "tension",
                &CustomCurvePayload {
                    points: vec![(BigInt::from(0), coord(-10)), (BigInt::from(1), coord(3))]
                },
                &linear_proj("tension"),
            ),
            Ok(())
        );
        assert_eq!(
            validate_with(
                &linear_stages(),
                "energy",
                &CustomCurvePayload {
                    points: vec![(BigInt::from(0), coord(-1))]
                },
                &linear_proj("energy"),
            ),
            Err(OutputConflictReason::InvalidOutputValues)
        );
        assert_eq!(
            validate_with(
                &linear_stages(),
                "unknown_stage",
                &CustomCurvePayload { points: Vec::new() },
                &linear_proj("energy"),
            ),
            Err(OutputConflictReason::UnknownChannel(
                "unknown_stage".to_owned()
            ))
        );
        let applied = apply_values_with(
            &linear_stages(),
            &linear_packet("energy"),
            &linear_proj("energy"),
            &CustomCurvePayload {
                points: vec![
                    (BigInt::from(0), coord(1) / coord(2)),
                    (BigInt::from(3), coord(1)),
                ],
            },
        );
        assert_eq!(
            applied.values,
            vec![coord(1) / coord(2), coord(20), coord(30), coord(1)]
        );

        let pin: OutputPin<Vec<Coord>, CustomCurvePayload> = OutputPin {
            patch_id: Some("pe".to_owned()),
            channel: "energy".to_owned(),
            base_digest: "linear-base".to_owned(),
            payload: CustomCurvePayload {
                points: vec![
                    (BigInt::from(0), coord(1) / coord(2)),
                    (BigInt::from(3), coord(1)),
                ],
            },
            feature: None,
            anchor_version: 1,
        };
        let merged = merge_with(
            &linear_stages(),
            &|_| "linear-base".to_owned(),
            &linear_packet("energy"),
            &[("n1".to_owned(), pin)],
            &RenderContext::default(),
        );
        assert_eq!(
            merged.values,
            vec![coord(1) / coord(2), coord(20), coord(30), coord(1)]
        );
    }

    fn chain_seg(note: &str, s: u64, e: u64) -> OutputSegment {
        OutputSegment {
            note_id: Some(note.to_owned()),
            language: "en".to_owned(),
            symbol: "a".to_owned(),
            start_frame: s,
            end_frame: e,
        }
    }

    fn dur_pkt() -> OutputPacket {
        OutputPacket {
            channel: output_channel::DURATION.to_owned(),
            values: PacketValues::Duration(vec![10, 20]),
            segments: vec![chain_seg("n1", 0, 10), chain_seg("n2", 10, 30)],
            entries: Vec::new(),
            projections: Vec::new(),
            frame_rate: coord(100),
            frame_offset: BigInt::from(0),
            available: true,
        }
    }

    fn chain_stage_specs() -> Vec<OutputStageSpec<PacketValues, OutputPayload>> {
        vec![
            duration_stage_spec(),
            OutputStageSpec {
                channel: "tension".to_owned(),
                ..pitch_stage_spec()
            },
            pitch_stage_spec(),
        ]
    }

    fn chain_stages(tension_fails: bool) -> Vec<ModelStage> {
        vec![
            ModelStage {
                channel: output_channel::DURATION.to_owned(),
                run: Arc::new(|_| Ok(dur_pkt())),
                empty_values: PacketValues::Duration(Vec::new()),
            },
            ModelStage {
                channel: "tension".to_owned(),
                run: Arc::new(move |_| {
                    if tension_fails {
                        Err("tension-failed".to_owned())
                    } else {
                        Ok(OutputPacket {
                            channel: "tension".to_owned(),
                            values: PacketValues::Pitch(vec![coord(60), coord(62)]),
                            ..dur_pkt()
                        })
                    }
                }),
                empty_values: PacketValues::Pitch(Vec::new()),
            },
            ModelStage {
                channel: output_channel::PITCH.to_owned(),
                run: Arc::new(|_| {
                    Ok(OutputPacket {
                        channel: output_channel::PITCH.to_owned(),
                        values: PacketValues::Pitch(vec![coord(70), coord(72)]),
                        ..dur_pkt()
                    })
                }),
                empty_values: PacketValues::Pitch(Vec::new()),
            },
        ]
    }

    fn chain_run(tension_fails: bool) -> Result<OutputPacket, String> {
        run_model_stages(
            &|_| "chain-base".to_owned(),
            &chain_stages(tension_fails),
            &[],
            &RenderContext::default(),
            &chain_stage_specs(),
        )
    }

    #[test]
    fn three_stage_chain_accumulates_or_stops_at_middle_failure() {
        let ok = chain_run(false).unwrap();
        assert_eq!(
            ok.projections
                .iter()
                .map(|(k, _)| k.as_str())
                .collect::<Vec<_>>(),
            vec!["duration", "tension", "pitch"]
        );
        assert_eq!(ok.values, PacketValues::Pitch(vec![coord(70), coord(72)]));

        let failed = chain_run(true).unwrap();
        assert_eq!(
            failed
                .projections
                .iter()
                .map(|(k, _)| k.as_str())
                .collect::<Vec<_>>(),
            vec!["duration", "tension"]
        );
        assert!(!failed.available);
        assert_eq!(failed.values, PacketValues::Pitch(Vec::new()));
    }

    #[test]
    fn default_run_model_stages_matches_run_pipeline_in_all_outcomes() {
        struct FixtureProducer {
            fail_duration: bool,
            fail_pitch: bool,
        }
        impl OutputProducer for FixtureProducer {
            fn run_duration(&self) -> Result<OutputPacket, String> {
                if self.fail_duration {
                    Err("duration-failed".to_owned())
                } else {
                    Ok(dur_pkt())
                }
            }
            fn run_pitch(&self, _: &OutputPacket) -> Result<OutputPacket, String> {
                if self.fail_pitch {
                    Err("pitch-failed".to_owned())
                } else {
                    Ok(OutputPacket {
                        channel: output_channel::PITCH.to_owned(),
                        values: PacketValues::Pitch(vec![coord(70), coord(72)]),
                        ..dur_pkt()
                    })
                }
            }
        }
        let digest = |_: &OutputBase| "chain-base".to_owned();
        for (fail_duration, fail_pitch) in [(false, false), (true, false), (false, true)] {
            let producer: Arc<dyn OutputProducer> = Arc::new(FixtureProducer {
                fail_duration,
                fail_pitch,
            });
            let via_stages = run_model_stages(
                &digest,
                &default_model_stages(producer),
                &default_pins_by_channel(&[], &[]),
                &RenderContext::default(),
                &default_output_stages(),
            );
            let via_pipeline = run_pipeline(
                &digest,
                &FixtureProducer {
                    fail_duration,
                    fail_pitch,
                },
                &[],
                &[],
                &RenderContext::default(),
            );
            assert_eq!(via_stages, via_pipeline);
        }
    }
}
