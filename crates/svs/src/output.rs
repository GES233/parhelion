//! 模型输出投影、干预合并、固定级联与输出编辑器。
//!
//! 所有摘要、模型生产与逐渲染 Warp 都由调用方显式提供。

#![allow(clippy::too_many_arguments)]

use num_bigint::BigInt;
use num_traits::{ToPrimitive, Zero};

use crate::{
    editing::track::put_assoc,
    history::HistoryError,
    pin::PayloadSchema,
    pin_binding::{Evidence, inspect_aligned},
    pin_lifecycle::{
        AnchorError, OutputBase, OutputChannel, OutputPayload, OutputPin, PacketValues, PinPayload,
        SvsCommand, SvsHistory, SvsPatch, SvsTrack, SvsWorkspace, mk_svs_patch,
    },
    pin_transfer::replay,
    temporal::{coord::Coord, warp::Warp},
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
pub struct OutputProjection {
    pub base: OutputBase,
    pub values: PacketValues,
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

pub type ProjectionTable = Vec<(String, Result<OutputProjection, OutputConflictReason>)>;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutputPacket {
    pub channel: OutputChannel,
    pub values: PacketValues,
    pub segments: Vec<OutputSegment>,
    pub entries: Vec<OutputEntry>,
    pub projections: Vec<(OutputChannel, ProjectionTable)>,
    pub frame_rate: Coord,
    pub frame_offset: BigInt,
    pub available: bool,
}

pub struct RenderContext<'a> {
    pub frame_warp: &'a dyn Fn(&str, &OutputPin) -> Warp,
}

fn identity_frame_warp(_: &str, _: &OutputPin) -> Warp {
    Warp::Identity
}

impl Default for RenderContext<'_> {
    fn default() -> Self {
        Self {
            frame_warp: &identity_frame_warp,
        }
    }
}

fn project_values(
    packet: &OutputPacket,
    first: usize,
    last: usize,
    indices: &[u64],
) -> PacketValues {
    match (packet.channel, &packet.values) {
        (OutputChannel::Pitch, PacketValues::Pitch(frames)) => PacketValues::Pitch(
            frames
                .iter()
                .skip(first)
                .take(last.saturating_sub(first))
                .cloned()
                .collect(),
        ),
        (OutputChannel::Duration, PacketValues::Duration(frames)) => PacketValues::Duration(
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
        (OutputChannel::Pitch, _) => PacketValues::Pitch(Vec::new()),
        (OutputChannel::Duration, _) => PacketValues::Duration(Vec::new()),
    }
}

pub fn project(
    packet: &OutputPacket,
    note_id: &str,
) -> Result<OutputProjection, OutputConflictReason> {
    let mut matching = packet
        .segments
        .iter()
        .filter(|segment| segment.note_id.as_deref() == Some(note_id));
    let Some(first_segment) = matching.next() else {
        return Err(OutputConflictReason::OutputRegionUnavailable(
            note_id.to_owned(),
        ));
    };
    let mut first = first_segment.start_frame;
    let mut last = first_segment.end_frame;
    for segment in matching {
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
    let first_usize = usize::try_from(first).unwrap_or(usize::MAX);
    let last_usize = usize::try_from(last).unwrap_or(usize::MAX);
    let values = project_values(packet, first_usize, last_usize, &indices);
    let segments = packet
        .segments
        .iter()
        .filter(|segment| segment.note_id.as_deref() == Some(note_id))
        .map(|segment| crate::pin_lifecycle::SegmentShape {
            language: segment.language.clone(),
            phoneme: segment.symbol.clone(),
            start_offset: segment.start_frame - first,
            end_offset: segment.end_frame - first,
        })
        .collect();
    let base = OutputBase {
        channel: packet.channel,
        start_frame: BigInt::from(first) + &packet.frame_offset,
        end_frame: BigInt::from(last) + &packet.frame_offset,
        frame_rate: packet.frame_rate.clone(),
        segments,
        values: values.clone(),
    };
    Ok(OutputProjection {
        base: base.clone(),
        values,
        segments: base.segments.clone(),
        start_frame: first,
        end_frame: last,
        indices,
        frame_rate: packet.frame_rate.clone(),
    })
}

pub fn project_all(packet: &OutputPacket) -> ProjectionTable {
    let mut note_ids = Vec::new();
    for note_id in packet
        .segments
        .iter()
        .filter_map(|segment| segment.note_id.as_ref())
    {
        if !note_ids.contains(note_id) {
            note_ids.push(note_id.clone());
        }
    }
    note_ids
        .into_iter()
        .map(|note_id| {
            let projection = project(packet, &note_id);
            (note_id, projection)
        })
        .collect()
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

pub fn validate(
    channel: OutputChannel,
    payload: &OutputPayload,
    projection: &OutputProjection,
) -> Result<(), OutputConflictReason> {
    match (channel, payload) {
        (OutputChannel::Duration, OutputPayload::Duration(values)) => {
            let PacketValues::Duration(base_values) = &projection.values else {
                return Err(OutputConflictReason::InvalidOutputValues);
            };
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
        }
        (OutputChannel::Pitch, OutputPayload::Pitch(points)) => {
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
        }
        _ => Err(OutputConflictReason::InvalidOutputValues),
    }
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

fn replace_by_index<T: Clone>(replacements: &[(u64, T)], values: &[T]) -> Vec<T> {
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

pub fn apply_values(
    packet: &OutputPacket,
    projection: &OutputProjection,
    payload: &OutputPayload,
) -> OutputPacket {
    match (packet.channel, &packet.values, payload) {
        (
            OutputChannel::Duration,
            PacketValues::Duration(durations),
            OutputPayload::Duration(values),
        ) => {
            let replacements = projection
                .indices
                .iter()
                .copied()
                .zip(values.iter().map(|value| value.to_u64().unwrap_or(0)))
                .collect::<Vec<_>>();
            let next_durations = replace_by_index(&replacements, durations);
            let next_segments = rebuild_segments(0, &packet.segments, &next_durations);
            OutputPacket {
                values: PacketValues::Duration(next_durations),
                segments: next_segments,
                ..packet.clone()
            }
        }
        (OutputChannel::Pitch, PacketValues::Pitch(frames), OutputPayload::Pitch(points)) => {
            let replacements = pitch_replacements(projection.start_frame, points);
            OutputPacket {
                values: PacketValues::Pitch(replace_by_index(&replacements, frames)),
                ..packet.clone()
            }
        }
        _ => packet.clone(),
    }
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
    reference.channel == OutputChannel::Pitch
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

pub type OutputAnchorEvidence = Evidence<OutputChannel, String, OutputConflictReason>;

pub fn inspect_output(
    channel: OutputChannel,
    expected: &str,
    observed: &str,
    accepts: impl Fn(&String, &String) -> bool,
) -> OutputAnchorEvidence {
    inspect_aligned(
        channel,
        channel,
        expected.to_owned(),
        observed.to_owned(),
        accepts,
        || Ok(()),
    )
}

pub fn admit_output(
    evidence: &OutputAnchorEvidence,
    payload: &OutputPayload,
    projection: &OutputProjection,
) -> Result<(), OutputConflictReason> {
    match evidence {
        Evidence::Matched { position, .. } => validate(*position, payload, projection),
        Evidence::Rejected { reason, .. } => Err(reason.clone()),
        _ => Err(OutputConflictReason::BaseChanged),
    }
}

pub fn check_output(
    channel: OutputChannel,
    payload: &OutputPayload,
    projection: &OutputProjection,
    expected: &str,
    observed: &str,
) -> Result<(), OutputConflictReason> {
    admit_output(
        &inspect_output(channel, expected, observed, |expected, observed| {
            expected == observed
        }),
        payload,
        projection,
    )
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutputAnchorCapture {
    pub expected: String,
    pub feature: Option<Box<(OutputBase, Coord)>>,
}

pub fn validate_output_capture(capture: &OutputAnchorCapture) -> Result<(), String> {
    let Some(feature) = &capture.feature else {
        return Ok(());
    };
    let (reference, tolerance) = feature.as_ref();
    if tolerance < &Coord::zero() {
        return Err("negative tolerance".to_owned());
    }
    if reference.channel != OutputChannel::Pitch {
        return Err("unsupported feature channel".to_owned());
    }
    let PacketValues::Pitch(values) = &reference.values else {
        return Err("invalid feature values".to_owned());
    };
    if values.is_empty()
        || reference.end_frame.clone() - &reference.start_frame != BigInt::from(values.len())
    {
        return Err("invalid feature extent".to_owned());
    }
    Ok(())
}

pub fn evaluate_output_anchor(
    digest: &dyn Fn(&OutputBase) -> String,
    channel: OutputChannel,
    pin: &OutputPin,
    projection: &OutputProjection,
    warp: &Warp,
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
    validate_output_capture(&capture).map_err(|detail| {
        AnchorError::InvalidCapture(OUTPUT_ANCHOR_KEY.to_owned(), pin.anchor_version, detail)
    })?;
    let observed = digest(&projection.base);
    Ok(inspect_output(
        channel,
        &capture.expected,
        &observed,
        |expected, _| match &capture.feature {
            None => expected == &observed,
            Some(feature) => {
                let (reference, tolerance) = feature.as_ref();
                pin.channel == channel
                    && channel == OutputChannel::Pitch
                    && digest(reference).as_str() == expected.as_str()
                    && accepts_frames(reference, &projection.base, tolerance, warp)
            }
        },
    ))
}

pub fn check_pin_output(
    digest: &dyn Fn(&OutputBase) -> String,
    channel: OutputChannel,
    pin: &OutputPin,
    projection: &OutputProjection,
    warp: &Warp,
) -> Result<(), OutputConflictReason> {
    match evaluate_output_anchor(digest, channel, pin, projection, warp) {
        Err(reason) => Err(OutputConflictReason::AnchorResolutionFailed(reason)),
        Ok(evidence) => admit_output(&evidence, &pin.payload, projection),
    }
}

pub fn merge(
    digest: &dyn Fn(&OutputBase) -> String,
    packet: &OutputPacket,
    pins: &[(String, OutputPin)],
    context: &RenderContext<'_>,
) -> OutputPacket {
    let projections = if packet.available {
        project_all(packet)
    } else {
        Vec::new()
    };
    let upstream_clean = packet.entries.is_empty();
    let mut result = OutputPacket {
        projections: put_assoc(&packet.projections, packet.channel, projections.clone()),
        ..packet.clone()
    };
    for (note_id, pin) in pins {
        if !upstream_clean {
            result.entries.push(conflict_entry(
                result.channel,
                pin.patch_id.clone(),
                note_id,
                OutputConflictReason::UpstreamOutputConflict,
            ));
            continue;
        }
        match crate::editing::track::lookup_assoc(&projections, note_id) {
            None => result.entries.push(conflict_entry(
                result.channel,
                pin.patch_id.clone(),
                note_id,
                OutputConflictReason::OutputRegionUnavailable(note_id.clone()),
            )),
            Some(Err(reason)) => result.entries.push(conflict_entry(
                result.channel,
                pin.patch_id.clone(),
                note_id,
                reason.clone(),
            )),
            Some(Ok(projection)) => {
                let warp = (context.frame_warp)(note_id, pin);
                match check_pin_output(digest, result.channel, pin, projection, &warp) {
                    Ok(()) => result = apply_values(&result, projection, &pin.payload),
                    Err(reason) => result.entries.push(conflict_entry(
                        result.channel,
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

pub trait OutputProducer {
    fn run_duration(&self) -> Result<OutputPacket, String>;
    fn run_pitch(&self, after_duration: &OutputPacket) -> Result<OutputPacket, String>;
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
            channel: OutputChannel::Pitch,
            projections: after_duration.projections.clone(),
            ..packet
        },
        Err(reason) => OutputPacket {
            channel: OutputChannel::Pitch,
            values: PacketValues::Pitch(Vec::new()),
            entries: after_duration
                .entries
                .iter()
                .cloned()
                .chain([OutputEntry {
                    kind: OutputEntryKind::Model,
                    channel: OutputChannel::Pitch,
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

pub fn is_output_schema(schema: PayloadSchema) -> bool {
    schema == PayloadSchema::ModelOutputV1
}

pub fn split_pins(pins: &[ChannelPinRef]) -> (Vec<ChannelPinRef>, Vec<ChannelPinRef>) {
    (
        pins.iter()
            .filter(|pin| is_output_schema(pin.schema))
            .cloned()
            .collect(),
        pins.iter()
            .filter(|pin| !is_output_schema(pin.schema))
            .cloned()
            .collect(),
    )
}

pub fn has_output_pins(pins: &[ChannelPinRef]) -> bool {
    pins.iter().any(|pin| is_output_schema(pin.schema))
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
        if self.schema != PayloadSchema::ModelOutputV1 {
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
                channel: self.channel,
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
    let channel = match pin.channel {
        OutputChannel::Pitch => crate::pin_lifecycle::PinChannel::Pitch,
        OutputChannel::Duration => crate::pin_lifecycle::PinChannel::Duration,
    };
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

fn has_duration_entry(entries: &[OutputEntry]) -> bool {
    entries
        .iter()
        .any(|entry| entry.channel == OutputChannel::Duration)
}

pub fn extract_from_packets(packets: &[OutputPacket]) -> ExtractedOutput {
    let mut regions = Vec::new();
    let mut entries = Vec::new();
    for packet in packets {
        for (channel, table) in &packet.projections {
            for (note_id, result) in table {
                if let Ok(projection) = result {
                    let region = ExtractedRegion {
                        projection: projection.clone(),
                        blocked: *channel == OutputChannel::Pitch
                            && has_duration_entry(&packet.entries),
                    };
                    regions = put_assoc(&regions, (note_id.clone(), *channel), region);
                }
            }
        }
        entries.extend(packet.entries.clone());
    }
    ExtractedOutput { regions, entries }
}

pub fn fetch_region(
    extracted: &ExtractedOutput,
    note_id: &str,
    channel: OutputChannel,
) -> Result<OutputProjection, OutputEditorError> {
    let key = (note_id.to_owned(), channel);
    match crate::editing::track::lookup_assoc(&extracted.regions, &key) {
        Some(region) if region.blocked => Err(OutputEditorError::UpstreamOutputConflict),
        Some(region) => Ok(region.projection.clone()),
        None => Err(OutputEditorError::OutputRegionUnavailable(
            note_id.to_owned(),
            channel,
        )),
    }
}

fn same_slot(note_id: &str, channel: OutputChannel, patch: &SlotPatch) -> bool {
    patch.channel == channel && patch.note_id == note_id
}

pub fn put_projection(
    digest: &dyn Fn(&OutputBase) -> String,
    patches: &[SlotPatch],
    new_patch_id: &str,
    note_id: &str,
    channel: OutputChannel,
    payload: &OutputPayload,
    projection: &OutputProjection,
    expected: Option<&str>,
    tolerance: Option<&Coord>,
) -> Result<Vec<SlotPatch>, OutputEditorError> {
    let observed = digest(&projection.base);
    match check_output(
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
    if !existing.iter().all(|patch| is_output_schema(patch.schema)) {
        return Err(OutputEditorError::OrdinaryPinRequiresExplicitRemoval);
    }
    if tolerance.is_some_and(|value| {
        channel != OutputChannel::Pitch
            || !accepts_frames(&projection.base, &projection.base, value, &Warp::Identity)
    }) {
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
        channel,
        schema: PayloadSchema::ModelOutputV1,
        base_digest: observed,
        payload: Some(payload.clone()),
        feature: tolerance.map(|value| Box::new((projection.base.clone(), value.clone()))),
        anchor_version: OUTPUT_ANCHOR_VERSION,
    });
    Ok(kept)
}

pub fn output_put(
    digest: &dyn Fn(&OutputBase) -> String,
    extracted: &ExtractedOutput,
    patches: &[SlotPatch],
    new_patch_id: &str,
    note_id: &str,
    channel: OutputChannel,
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
    let (Some(payload), PayloadSchema::ModelOutputV1) = (&patch.payload, patch.schema) else {
        return Err(OutputEditorError::OutputPinNotFound(patch_id.to_owned()));
    };
    let projection = fetch_region(extracted, &patch.note_id, patch.channel)?;
    match put_projection(
        digest,
        patches,
        new_patch_id,
        &patch.note_id,
        patch.channel,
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

    fn projection(channel: OutputChannel, values: PacketValues, frames: u64) -> OutputProjection {
        let base = OutputBase {
            channel,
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
            channel: OutputChannel::Pitch,
            base_digest: "signed".to_owned(),
            payload: OutputPayload::Pitch(vec![(BigInt::from(0), coord(65))]),
            feature: None,
            anchor_version: OUTPUT_ANCHOR_VERSION,
        }
    }

    #[test]
    fn pitch_validation_accepts_256_and_rejects_257_points() {
        let projection = projection(
            OutputChannel::Pitch,
            PacketValues::Pitch(vec![coord(60); 256]),
            256,
        );
        let points = (0..256)
            .map(|frame| (BigInt::from(frame), coord(60)))
            .collect::<Vec<_>>();
        assert_eq!(
            validate(
                OutputChannel::Pitch,
                &OutputPayload::Pitch(points.clone()),
                &projection,
            ),
            Ok(())
        );
        let mut too_many = points;
        too_many.push((BigInt::from(256), coord(60)));
        assert_eq!(
            validate(
                OutputChannel::Pitch,
                &OutputPayload::Pitch(too_many),
                &projection,
            ),
            Err(OutputConflictReason::InvalidOutputValues)
        );
    }

    #[test]
    fn duration_zero_total_is_rejected_even_when_budget_matches() {
        let projection = projection(
            OutputChannel::Duration,
            PacketValues::Duration(vec![0, 0]),
            0,
        );
        assert_eq!(
            validate(
                OutputChannel::Duration,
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
            channel: OutputChannel::Duration,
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
        stale.channel = OutputChannel::Duration;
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
            OutputChannel::Pitch,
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
                    OutputChannel::Pitch,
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
                    channel: OutputChannel::Duration,
                    ..projection.base.clone()
                },
                coord(0),
            ))),
            ..pin.clone()
        };
        assert_eq!(
            check_pin_output(
                &|_| "observed".to_owned(),
                OutputChannel::Pitch,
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
                OutputChannel::Pitch,
                &invalid_values,
                &projection,
                &Warp::Identity,
            ),
            Err(OutputConflictReason::AnchorResolutionFailed(
                AnchorError::InvalidCapture(
                    OUTPUT_ANCHOR_KEY.to_owned(),
                    1,
                    "invalid feature values".to_owned(),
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
                OutputChannel::Pitch,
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
            OutputChannel::Pitch,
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
}
