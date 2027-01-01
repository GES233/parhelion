//! PinLifecycle 向量使用的 SVS 专用编解码；生产 crate 不依赖 serde。

use std::str::FromStr;

use num_bigint::BigInt;
use parhelion::{
    editing::{
        track::{DeadReason, Delta, SideChanges, TrackElement, TrackError, TrackKind},
        warp_provider::{CoordDomain, TrackSpans, WarpConstructionError, WarpProviderError},
        workspace::{TimeSigEvent, TrackBatch, WorkspaceError},
    },
    history::{HistoryError, HistorySnapshot, TreeNode},
    phonology::phonology_ref::SegmentRef,
    pin::{BaseSchema, Carrier, Descriptor, PayloadSchema, PinNote},
    pin_binding::Evidence,
    pin_lifecycle::*,
    pitch::{Pitch, PitchProjection},
    seam::{
        BaseError as SeamBaseError, ChannelDecl, ResolvedRoute, SeamError, SeamInputSlot,
        SeamIssue, SeamSchema, TrackSeam,
    },
    temporal::{
        anchor::{Anchor, Metric, Ordinal, Relative},
        coord::Coord,
        space::SpaceError,
        transport::{Error as TransportError, TransportResult, UndefinedReason},
        warp::{AssemblyError, Coverage, Interval},
    },
};
use serde_json::{Map, Number, Value, json};

use super::{
    arguments, array, big_int, coord_json, coord_value, id_list, object, op_json, op_value,
    required, space, space_json, string, tag, tagged, tagged_arguments, version,
};

pub fn integer_json(value: &BigInt) -> Value {
    Value::Number(Number::from_str(&value.to_string()).expect("BigInt must be a JSON integer"))
}

pub fn bool_value(value: &Value) -> Result<bool, String> {
    if let Some(value) = value.as_bool() {
        return Ok(value);
    }
    match tagged(value)? {
        ("true", []) => Ok(true),
        ("false", []) => Ok(false),
        (name, _) => Err(format!("expected Bool, got tag `{name}`")),
    }
}

pub fn bool_json(value: bool) -> Value {
    tag(if value { "true" } else { "false" }, vec![])
}

pub fn optional_string(value: &Value) -> Result<Option<String>, String> {
    if value.is_null() {
        Ok(None)
    } else {
        string(value).map(Some)
    }
}

pub fn unit(value: &Value) -> Result<(), String> {
    if value.is_null() {
        Ok(())
    } else {
        Err(format!("expected null unit value, got {value}"))
    }
}

pub fn pitch(value: &Value) -> Result<Pitch, String> {
    match tagged(value)? {
        ("NeumeCore.Pitch.midi", [value]) => Ok(Pitch::Midi(coord_value(value)?)),
        ("NeumeCore.Pitch.ratio", [value]) => Ok(Pitch::Ratio(coord_value(value)?)),
        (name, _) => Err(format!("unknown Pitch constructor: `{name}`")),
    }
}

pub fn pitch_json(value: &Pitch) -> Value {
    match value {
        Pitch::Midi(semitones) => tag("NeumeCore.Pitch.midi", vec![coord_json(semitones)]),
        Pitch::Ratio(ratio) => tag("NeumeCore.Pitch.ratio", vec![coord_json(ratio)]),
    }
}

pub fn pitch_projection(value: &Value) -> Result<PitchProjection, String> {
    match tagged(value)? {
        ("NeumeCore.PitchProjection.midi", [value]) => {
            Ok(PitchProjection::Midi(coord_value(value)?))
        }
        ("NeumeCore.PitchProjection.frequencyRatio", [value]) => {
            Ok(PitchProjection::FrequencyRatio(coord_value(value)?))
        }
        (name, _) => Err(format!("unknown PitchProjection constructor: `{name}`")),
    }
}

pub fn pitch_projection_json(value: &PitchProjection) -> Value {
    match value {
        PitchProjection::Midi(semitones) => tag(
            "NeumeCore.PitchProjection.midi",
            vec![coord_json(semitones)],
        ),
        PitchProjection::FrequencyRatio(ratio) => tag(
            "NeumeCore.PitchProjection.frequencyRatio",
            vec![coord_json(ratio)],
        ),
    }
}

pub fn pitch_value(value: &Value) -> Result<PitchValue, String> {
    match tagged(value)? {
        ("NeumeCore.PinLifecycle.PitchValue.absolute", [value]) => {
            Ok(PitchValue::Absolute(pitch(value)?))
        }
        ("NeumeCore.PinLifecycle.PitchValue.offset", [value]) => {
            Ok(PitchValue::Offset(coord_value(value)?))
        }
        (name, _) => Err(format!("unknown PitchValue constructor: `{name}`")),
    }
}

pub fn pitch_value_json(value: &PitchValue) -> Value {
    match value {
        PitchValue::Absolute(value) => tag(
            "NeumeCore.PinLifecycle.PitchValue.absolute",
            vec![pitch_json(value)],
        ),
        PitchValue::Offset(value) => tag(
            "NeumeCore.PinLifecycle.PitchValue.offset",
            vec![coord_json(value)],
        ),
    }
}

pub fn pin_note(value: &Value) -> Result<PinNote, String> {
    let fields = object(value)?;
    let explicit_phonemes = match required(fields, "explicitPhonemes")? {
        Value::Null => None,
        value => Some(
            array(value)?
                .iter()
                .map(|entry| {
                    let [syllable, phoneme] = arguments(entry)?;
                    Ok((string(syllable)?, string(phoneme)?))
                })
                .collect::<Result<Vec<_>, String>>()?,
        ),
    };
    Ok(PinNote {
        id: string(required(fields, "id")?)?,
        start_tick: version(required(fields, "startTick")?)?,
        end_tick: version(required(fields, "endTick")?)?,
        pitch: pitch(required(fields, "pitch")?)?,
        lyric: optional_string(required(fields, "lyric")?)?,
        explicit_phonemes,
        melisma_flag: bool_value(required(fields, "melismaFlag")?)?,
    })
}

pub fn pin_notes(value: &Value) -> Result<Vec<PinNote>, String> {
    array(value)?.iter().map(pin_note).collect()
}

pub fn pin_note_json(note: &PinNote) -> Value {
    json!({
        "id": note.id,
        "startTick": note.start_tick,
        "endTick": note.end_tick,
        "pitch": pitch_json(&note.pitch),
        "lyric": note.lyric,
        "explicitPhonemes": note.explicit_phonemes,
        "melismaFlag": bool_json(note.melisma_flag),
    })
}

pub fn pin_channel(value: &Value) -> Result<PinChannel, String> {
    string(value)
}

pub fn pin_channel_json(channel: impl AsRef<str>) -> Value {
    Value::String(channel.as_ref().to_owned())
}

pub fn payload_schema(value: &Value) -> Result<PayloadSchema, String> {
    string(value)
}

pub fn payload_schema_json(schema: impl AsRef<str>) -> Value {
    Value::String(schema.as_ref().to_owned())
}

pub fn base_schema(value: &Value) -> Result<BaseSchema, String> {
    string(value)
}

pub fn base_schema_json(schema: impl AsRef<str>) -> Value {
    Value::String(schema.as_ref().to_owned())
}

pub fn carrier(value: &Value) -> Result<Carrier, String> {
    string(value)
}

pub fn carrier_json(carrier: impl AsRef<str>) -> Value {
    Value::String(carrier.as_ref().to_owned())
}

pub fn descriptor(value: &Value) -> Result<Descriptor, String> {
    let fields = object(value)?;
    Ok(Descriptor {
        payload_schema: payload_schema(required(fields, "payloadSchema")?)?,
        base_schema: base_schema(required(fields, "baseSchema")?)?,
        carrier: carrier(required(fields, "carrier")?)?,
    })
}

pub fn descriptor_json(descriptor: &Descriptor) -> Value {
    json!({
        "payloadSchema": payload_schema_json(&descriptor.payload_schema),
        "baseSchema": base_schema_json(&descriptor.base_schema),
        "carrier": carrier_json(&descriptor.carrier),
    })
}

pub fn output_channel(value: &Value) -> Result<OutputChannel, String> {
    string(value)
}

pub fn output_channel_json(channel: impl AsRef<str>) -> Value {
    Value::String(channel.as_ref().to_owned())
}

fn pitch_points(value: &Value) -> Result<Vec<(BigInt, Coord)>, String> {
    array(value)?
        .iter()
        .map(|entry| {
            let [offset, value] = arguments(entry)?;
            Ok((big_int(offset)?, coord_value(value)?))
        })
        .collect()
}

fn pitch_points_json(points: &[(BigInt, Coord)]) -> Value {
    Value::Array(
        points
            .iter()
            .map(|(offset, value)| json!([integer_json(offset), coord_json(value)]))
            .collect(),
    )
}

fn absolute_pitch_points(value: &Value) -> Result<Vec<(BigInt, Pitch)>, String> {
    array(value)?
        .iter()
        .map(|entry| {
            let [offset, value] = arguments(entry)?;
            Ok((big_int(offset)?, pitch(value)?))
        })
        .collect()
}

fn absolute_pitch_points_json(points: &[(BigInt, Pitch)]) -> Value {
    Value::Array(
        points
            .iter()
            .map(|(offset, value)| json!([integer_json(offset), pitch_json(value)]))
            .collect(),
    )
}

pub fn output_payload(value: &Value) -> Result<OutputPayload, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.Output.OutputPayload.duration" => {
            let [frames] = tagged_arguments(value, name)?;
            Ok(OutputPayload::Duration(
                array(frames)?
                    .iter()
                    .map(big_int)
                    .collect::<Result<Vec<_>, _>>()?,
            ))
        }
        "NeumeCore.Output.OutputPayload.pitch" => {
            let [points] = tagged_arguments(value, name)?;
            Ok(OutputPayload::Pitch(pitch_points(points)?))
        }
        _ => Err(format!("unknown OutputPayload constructor: `{name}`")),
    }
}

pub fn output_payload_json(payload: &OutputPayload) -> Value {
    match payload {
        OutputPayload::Duration(frames) => tag(
            "NeumeCore.Output.OutputPayload.duration",
            vec![Value::Array(frames.iter().map(integer_json).collect())],
        ),
        OutputPayload::Pitch(points) => tag(
            "NeumeCore.Output.OutputPayload.pitch",
            vec![pitch_points_json(points)],
        ),
    }
}

pub fn segment_shape(value: &Value) -> Result<SegmentShape, String> {
    let fields = object(value)?;
    Ok(SegmentShape {
        language: string(required(fields, "language")?)?,
        phoneme: string(required(fields, "phoneme")?)?,
        start_offset: version(required(fields, "startOffset")?)?,
        end_offset: version(required(fields, "endOffset")?)?,
    })
}

pub fn segment_shape_json(shape: &SegmentShape) -> Value {
    json!({
        "language": shape.language,
        "phoneme": shape.phoneme,
        "startOffset": shape.start_offset,
        "endOffset": shape.end_offset,
    })
}

pub fn packet_values(value: &Value) -> Result<PacketValues, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.Output.PacketValues.duration" => {
            let [frames] = tagged_arguments(value, name)?;
            Ok(PacketValues::Duration(
                array(frames)?
                    .iter()
                    .map(version)
                    .collect::<Result<Vec<_>, _>>()?,
            ))
        }
        "NeumeCore.Output.PacketValues.pitch" => {
            let [frames] = tagged_arguments(value, name)?;
            Ok(PacketValues::Pitch(
                array(frames)?
                    .iter()
                    .map(coord_value)
                    .collect::<Result<Vec<_>, _>>()?,
            ))
        }
        _ => Err(format!("unknown PacketValues constructor: `{name}`")),
    }
}

pub fn packet_values_json(values: &PacketValues) -> Value {
    match values {
        PacketValues::Duration(frames) => tag(
            "NeumeCore.Output.PacketValues.duration",
            vec![json!(frames)],
        ),
        PacketValues::Pitch(frames) => tag(
            "NeumeCore.Output.PacketValues.pitch",
            vec![Value::Array(frames.iter().map(coord_json).collect())],
        ),
    }
}

pub fn output_base(value: &Value) -> Result<OutputBase, String> {
    let fields = object(value)?;
    Ok(OutputBase {
        channel: output_channel(required(fields, "channel")?)?,
        start_frame: big_int(required(fields, "startFrame")?)?,
        end_frame: big_int(required(fields, "endFrame")?)?,
        frame_rate: coord_value(required(fields, "frameRate")?)?,
        segments: array(required(fields, "segments")?)?
            .iter()
            .map(segment_shape)
            .collect::<Result<Vec<_>, _>>()?,
        values: packet_values(required(fields, "values")?)?,
    })
}

pub fn output_base_json(base: &OutputBase) -> Value {
    json!({
        "channel": output_channel_json(&base.channel),
        "startFrame": integer_json(&base.start_frame),
        "endFrame": integer_json(&base.end_frame),
        "frameRate": coord_json(&base.frame_rate),
        "segments": base.segments.iter().map(segment_shape_json).collect::<Vec<_>>(),
        "values": packet_values_json(&base.values),
    })
}

pub fn output_feature(value: &Value) -> Result<Option<Box<(OutputBase, Coord)>>, String> {
    if value.is_null() {
        return Ok(None);
    }
    let [base, tolerance] = arguments(value)?;
    Ok(Some(Box::new((
        output_base(base)?,
        coord_value(tolerance)?,
    ))))
}

pub fn output_feature_json(feature: &Option<Box<(OutputBase, Coord)>>) -> Value {
    feature.as_ref().map_or(Value::Null, |feature| {
        let (base, tolerance) = feature.as_ref();
        json!([output_base_json(base), coord_json(tolerance)])
    })
}

pub fn segment_ref(value: &Value) -> Result<SegmentRef, String> {
    let fields = object(value)?;
    Ok(SegmentRef {
        unit: string(required(fields, "unit")?)?,
        member: version(required(fields, "member")?)?,
        index: version(required(fields, "index")?)?,
    })
}

pub fn segment_ref_json(reference: &SegmentRef) -> Value {
    json!({
        "unit": reference.unit,
        "member": reference.member,
        "index": reference.index,
    })
}

fn segment_duration(value: &Value) -> Result<SegmentDuration, String> {
    let fields = object(value)?;
    Ok(SegmentDuration {
        segment: segment_ref(required(fields, "segment")?)?,
        duration_tick: big_int(required(fields, "durationTick")?)?,
    })
}

fn segment_duration_json(value: &SegmentDuration) -> Value {
    json!({
        "segment": segment_ref_json(&value.segment),
        "durationTick": integer_json(&value.duration_tick),
    })
}

fn offset_coord(value: &Value) -> Result<(BigInt, Coord), String> {
    let [offset, value] = arguments(value)?;
    Ok((big_int(offset)?, coord_value(value)?))
}

fn offset_coord_json(value: &(BigInt, Coord)) -> Value {
    json!([integer_json(&value.0), coord_json(&value.1)])
}

fn optional_offset_coord(value: &Value) -> Result<Option<(BigInt, Coord)>, String> {
    if value.is_null() {
        Ok(None)
    } else {
        offset_coord(value).map(Some)
    }
}

fn optional_offset_coord_json(value: &Option<(BigInt, Coord)>) -> Value {
    value.as_ref().map_or(Value::Null, offset_coord_json)
}

fn curve_point(value: &Value) -> Result<CurvePointV2, String> {
    let fields = object(value)?;
    Ok(CurvePointV2 {
        offset_tick: big_int(required(fields, "offsetTick")?)?,
        value: pitch(required(fields, "value")?)?,
        handle_left: optional_offset_coord(required(fields, "handleLeft")?)?,
        handle_right: optional_offset_coord(required(fields, "handleRight")?)?,
    })
}

fn curve_point_json(point: &CurvePointV2) -> Value {
    json!({
        "offsetTick": integer_json(&point.offset_tick),
        "value": pitch_json(&point.value),
        "handleLeft": optional_offset_coord_json(&point.handle_left),
        "handleRight": optional_offset_coord_json(&point.handle_right),
    })
}

pub fn pin_payload(value: &Value) -> Result<PinPayload, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.PinLifecycle.PinPayload.scorePitchV2" => {
            let [points] = tagged_arguments(value, name)?;
            Ok(PinPayload::ScorePitchV2(absolute_pitch_points(points)?))
        }
        "NeumeCore.PinLifecycle.PinPayload.pitchOffsetV2" => {
            let [points] = tagged_arguments(value, name)?;
            Ok(PinPayload::PitchOffsetV2(pitch_points(points)?))
        }
        "NeumeCore.PinLifecycle.PinPayload.pitchCurveV2" => {
            let [points] = tagged_arguments(value, name)?;
            Ok(PinPayload::PitchCurveV2(
                array(points)?
                    .iter()
                    .map(curve_point)
                    .collect::<Result<Vec<_>, _>>()?,
            ))
        }
        "NeumeCore.PinLifecycle.PinPayload.phonemeDurationV2" => {
            let [values] = tagged_arguments(value, name)?;
            Ok(PinPayload::PhonemeDurationV2(
                array(values)?
                    .iter()
                    .map(segment_duration)
                    .collect::<Result<Vec<_>, _>>()?,
            ))
        }
        "NeumeCore.PinLifecycle.PinPayload.modelOutputV1" => {
            let [channel, payload, feature] = tagged_arguments(value, name)?;
            Ok(PinPayload::ModelOutputV1 {
                channel: output_channel(channel)?,
                payload: output_payload(payload)?,
                feature: output_feature(feature)?,
            })
        }
        _ => Err(format!("unknown PinPayload constructor: `{name}`")),
    }
}

pub fn pin_payload_json(payload: &PinPayload) -> Value {
    let prefix = "NeumeCore.PinLifecycle.PinPayload";
    match payload {
        PinPayload::ScorePitchV2(points) => tag(
            &format!("{prefix}.scorePitchV2"),
            vec![absolute_pitch_points_json(points)],
        ),
        PinPayload::PitchOffsetV2(points) => tag(
            &format!("{prefix}.pitchOffsetV2"),
            vec![pitch_points_json(points)],
        ),
        PinPayload::PitchCurveV2(points) => tag(
            &format!("{prefix}.pitchCurveV2"),
            vec![Value::Array(points.iter().map(curve_point_json).collect())],
        ),
        PinPayload::PhonemeDurationV2(values) => tag(
            &format!("{prefix}.phonemeDurationV2"),
            vec![Value::Array(
                values.iter().map(segment_duration_json).collect(),
            )],
        ),
        PinPayload::ModelOutputV1 {
            channel,
            payload,
            feature,
        } => tag(
            &format!("{prefix}.modelOutputV1"),
            vec![
                output_channel_json(channel),
                output_payload_json(payload),
                output_feature_json(feature),
            ],
        ),
    }
}

pub fn pin_base(value: &Value) -> Result<PinBase, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.PinLifecycle.PinBase.scoreRegionV1" => {
            let [base] = tagged_arguments(value, name)?;
            let fields = object(base)?;
            Ok(PinBase::ScoreRegionV1(parhelion::pin::ScoreRegionV1 {
                track_id: string(required(fields, "trackId")?)?,
                note_id: string(required(fields, "noteId")?)?,
                coordinates: string(required(fields, "coordinates")?)?,
            }))
        }
        "NeumeCore.PinLifecycle.PinBase.phonemeCorrespondenceV1" => {
            let [base] = tagged_arguments(value, name)?;
            let fields = object(base)?;
            let members = array(required(fields, "members")?)?
                .iter()
                .map(|member| {
                    let fields = object(member)?;
                    let phonemes = match required(fields, "phonemes")? {
                        Value::Null => None,
                        value => Some(
                            array(value)?
                                .iter()
                                .map(|entry| {
                                    let [syllable, phoneme] = arguments(entry)?;
                                    Ok((string(syllable)?, string(phoneme)?))
                                })
                                .collect::<Result<Vec<_>, String>>()?,
                        ),
                    };
                    Ok(parhelion::pin::GroupFact {
                        note_id: string(required(fields, "noteId")?)?,
                        lyric: optional_string(required(fields, "lyric")?)?,
                        phonemes,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            Ok(PinBase::PhonemeCorrespondenceV1(
                parhelion::pin::PhonemeCorrespondenceV1 {
                    track_id: string(required(fields, "trackId")?)?,
                    note_id: string(required(fields, "noteId")?)?,
                    unit_head: string(required(fields, "unitHead")?)?,
                    members,
                    phonology_digest: optional_string(required(fields, "phonologyDigest")?)?,
                },
            ))
        }
        _ => Err(format!("unknown PinBase constructor: `{name}`")),
    }
}

pub fn pin_base_json(base: &PinBase) -> Value {
    match base {
        PinBase::ScoreRegionV1(base) => tag(
            "NeumeCore.PinLifecycle.PinBase.scoreRegionV1",
            vec![json!({
                "trackId": base.track_id,
                "noteId": base.note_id,
                "coordinates": base.coordinates,
            })],
        ),
        PinBase::PhonemeCorrespondenceV1(base) => tag(
            "NeumeCore.PinLifecycle.PinBase.phonemeCorrespondenceV1",
            vec![json!({
                "trackId": base.track_id,
                "noteId": base.note_id,
                "unitHead": base.unit_head,
                "members": base.members.iter().map(|member| json!({
                    "noteId": member.note_id,
                    "lyric": member.lyric,
                    "phonemes": member.phonemes,
                })).collect::<Vec<_>>(),
                "phonologyDigest": base.phonology_digest,
            })],
        ),
    }
}

pub fn optional_pin_base(value: &Value) -> Result<Option<PinBase>, String> {
    if value.is_null() {
        Ok(None)
    } else {
        pin_base(value).map(Some)
    }
}

pub fn resolved_pin(value: &Value) -> Result<ResolvedPin, String> {
    let fields = object(value)?;
    Ok(ResolvedPin {
        patch_id: string(required(fields, "patchId")?)?,
        channel: pin_channel(required(fields, "channel")?)?,
        note_id: string(required(fields, "noteId")?)?,
        descriptor: descriptor(required(fields, "descriptor")?)?,
        base_digest: string(required(fields, "baseDigest")?)?,
        anchor_version: version(required(fields, "anchorVersion")?)?,
        payload: pin_payload(required(fields, "payload")?)?,
    })
}

fn lowered_curve_point(value: &Value) -> Result<LoweredCurvePoint, String> {
    let fields = object(value)?;
    Ok(LoweredCurvePoint {
        tick: big_int(required(fields, "tick")?)?,
        value: pitch(required(fields, "value")?)?,
        handle_left: optional_offset_coord(required(fields, "handleLeft")?)?,
        handle_right: optional_offset_coord(required(fields, "handleRight")?)?,
    })
}

fn lowered_curve_point_json(point: &LoweredCurvePoint) -> Value {
    json!({
        "tick": integer_json(&point.tick),
        "value": pitch_json(&point.value),
        "handleLeft": optional_offset_coord_json(&point.handle_left),
        "handleRight": optional_offset_coord_json(&point.handle_right),
    })
}

pub fn lowered_payload(value: &Value) -> Result<LoweredPayload, String> {
    let (name, _) = tagged(value)?;
    let prefix = "NeumeCore.PinLifecycle.LoweredPayload";
    match name {
        "NeumeCore.PinLifecycle.LoweredPayload.pitchPoints" => {
            let [points] = tagged_arguments(value, name)?;
            Ok(LoweredPayload::PitchPoints(absolute_pitch_points(points)?))
        }
        "NeumeCore.PinLifecycle.LoweredPayload.pitchOffsets" => {
            let [points] = tagged_arguments(value, name)?;
            Ok(LoweredPayload::PitchOffsets(pitch_points(points)?))
        }
        "NeumeCore.PinLifecycle.LoweredPayload.pitchCurve" => {
            let [points] = tagged_arguments(value, name)?;
            Ok(LoweredPayload::PitchCurve(
                array(points)?
                    .iter()
                    .map(lowered_curve_point)
                    .collect::<Result<Vec<_>, _>>()?,
            ))
        }
        "NeumeCore.PinLifecycle.LoweredPayload.phonemeDuration" => {
            let [values] = tagged_arguments(value, name)?;
            Ok(LoweredPayload::PhonemeDuration(
                array(values)?
                    .iter()
                    .map(|entry| {
                        let [index, duration] = arguments(entry)?;
                        Ok((big_int(index)?, big_int(duration)?))
                    })
                    .collect::<Result<Vec<_>, String>>()?,
            ))
        }
        "NeumeCore.PinLifecycle.LoweredPayload.modelOutput" => {
            let [pin] = tagged_arguments(value, name)?;
            let fields = object(pin)?;
            Ok(LoweredPayload::ModelOutput(Box::new(OutputPin {
                patch_id: optional_string(required(fields, "patchId")?)?,
                channel: output_channel(required(fields, "channel")?)?,
                base_digest: string(required(fields, "baseDigest")?)?,
                payload: output_payload(required(fields, "payload")?)?,
                feature: output_feature(required(fields, "feature")?)?,
                anchor_version: version(required(fields, "anchorVersion")?)?,
            })))
        }
        "NeumeCore.PinLifecycle.LoweredPayload.valuePoints" => {
            let [channel, points] = tagged_arguments(value, name)?;
            Ok(LoweredPayload::ValuePoints(
                pin_channel(channel)?,
                pitch_points(points)?,
            ))
        }
        _ => Err(format!(
            "unknown LoweredPayload constructor: `{name}` (expected `{prefix}.*`)"
        )),
    }
}

pub fn lowered_payload_json(payload: &LoweredPayload) -> Value {
    let prefix = "NeumeCore.PinLifecycle.LoweredPayload";
    match payload {
        LoweredPayload::PitchPoints(points) => tag(
            &format!("{prefix}.pitchPoints"),
            vec![absolute_pitch_points_json(points)],
        ),
        LoweredPayload::PitchOffsets(points) => tag(
            &format!("{prefix}.pitchOffsets"),
            vec![pitch_points_json(points)],
        ),
        LoweredPayload::PitchCurve(points) => tag(
            &format!("{prefix}.pitchCurve"),
            vec![Value::Array(
                points.iter().map(lowered_curve_point_json).collect(),
            )],
        ),
        LoweredPayload::PhonemeDuration(values) => tag(
            &format!("{prefix}.phonemeDuration"),
            vec![Value::Array(
                values
                    .iter()
                    .map(|(index, duration)| json!([integer_json(index), integer_json(duration)]))
                    .collect(),
            )],
        ),
        LoweredPayload::ModelOutput(pin) => tag(
            &format!("{prefix}.modelOutput"),
            vec![json!({
                "patchId": pin.patch_id,
                "channel": output_channel_json(&pin.channel),
                "baseDigest": pin.base_digest,
                "payload": output_payload_json(&pin.payload),
                "feature": output_feature_json(&pin.feature),
                "anchorVersion": pin.anchor_version,
            })],
        ),
        LoweredPayload::ValuePoints(channel, points) => tag(
            &format!("{prefix}.valuePoints"),
            vec![pin_channel_json(channel), pitch_points_json(points)],
        ),
    }
}

pub fn lowered_pins(value: &Value) -> Result<LoweredPins, String> {
    let fields = object(value)?;
    Ok(LoweredPins {
        buckets: array(required(fields, "buckets")?)?
            .iter()
            .map(|bucket| {
                let [channel, entries] = arguments(bucket)?;
                Ok((
                    pin_channel(channel)?,
                    array(entries)?
                        .iter()
                        .map(|entry| {
                            let [id, payload] = arguments(entry)?;
                            Ok((string(id)?, lowered_payload(payload)?))
                        })
                        .collect::<Result<Vec<_>, String>>()?,
                ))
            })
            .collect::<Result<Vec<_>, String>>()?,
    })
}

pub fn lowered_pins_json(pins: &LoweredPins) -> Value {
    json!({
        "buckets": pins.buckets.iter().map(|(channel, entries)| {
            json!([channel, entries.iter().map(|(id, payload)| {
                json!([id, lowered_payload_json(payload)])
            }).collect::<Vec<_>>()])
        }).collect::<Vec<_>>(),
    })
}

pub fn frame_intent_json(intent: &FrameIntent) -> Value {
    match intent {
        FrameIntent::Point {
            channel,
            frame,
            value,
        } => tag(
            "NeumeCore.PinLifecycle.FrameIntent.point",
            vec![
                pin_channel_json(channel),
                coord_json(frame),
                pitch_value_json(value),
            ],
        ),
        FrameIntent::Duration {
            segment,
            start,
            length,
        } => tag(
            "NeumeCore.PinLifecycle.FrameIntent.duration",
            vec![
                segment_ref_json(segment),
                coord_json(start),
                coord_json(length),
            ],
        ),
    }
}

pub fn frame_intents_json(intents: &[FrameIntent]) -> Value {
    Value::Array(intents.iter().map(frame_intent_json).collect())
}

fn coord_domain(value: &Value) -> Result<CoordDomain, String> {
    match tagged(value)? {
        ("NeumeCore.CoordDomain.tick", []) => Ok(CoordDomain::Tick),
        ("NeumeCore.CoordDomain.frame", []) => Ok(CoordDomain::Frame),
        (name, _) => Err(format!("unknown CoordDomain constructor: `{name}`")),
    }
}

fn coord_domain_json(domain: CoordDomain) -> Value {
    tag(
        match domain {
            CoordDomain::Tick => "NeumeCore.CoordDomain.tick",
            CoordDomain::Frame => "NeumeCore.CoordDomain.frame",
        },
        vec![],
    )
}

fn ordinal(value: &Value) -> Result<Ordinal<String>, String> {
    let fields = object(value)?;
    Ok(Ordinal {
        refs: id_list(required(fields, "refs")?)?,
        adjacent: bool_value(required(fields, "adjacent")?)?,
        at_version: version(required(fields, "atVersion")?)?,
    })
}

fn ordinal_json(ordinal: &Ordinal<String>) -> Value {
    json!({
        "refs": ordinal.refs,
        "adjacent": bool_json(ordinal.adjacent),
        "atVersion": ordinal.at_version,
    })
}

fn metric(value: &Value) -> Result<Metric<CoordDomain>, String> {
    let fields = object(value)?;
    Ok(Metric {
        coord: coord_domain(required(fields, "coord")?)?,
        start: coord_value(required(fields, "start")?)?,
        stop: coord_value(required(fields, "stop")?)?,
        at_version: version(required(fields, "atVersion")?)?,
    })
}

fn metric_json(metric: &Metric<CoordDomain>) -> Value {
    json!({
        "coord": coord_domain_json(metric.coord),
        "start": coord_json(&metric.start),
        "stop": coord_json(&metric.stop),
        "atVersion": metric.at_version,
    })
}

fn relative(value: &Value) -> Result<Relative<String>, String> {
    let fields = object(value)?;
    Ok(Relative {
        reference: string(required(fields, "ref")?)?,
        from_offset: coord_value(required(fields, "fromOffset")?)?,
        to_offset: coord_value(required(fields, "toOffset")?)?,
        at_version: version(required(fields, "atVersion")?)?,
    })
}

fn relative_json(relative: &Relative<String>) -> Value {
    json!({
        "ref": relative.reference,
        "fromOffset": coord_json(&relative.from_offset),
        "toOffset": coord_json(&relative.to_offset),
        "atVersion": relative.at_version,
    })
}

fn anchor(value: &Value) -> Result<Anchor<String, CoordDomain>, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.Anchor.ordinal" => {
            let [value] = tagged_arguments(value, name)?;
            Ok(Anchor::Ordinal(ordinal(value)?))
        }
        "NeumeCore.Anchor.metric" => {
            let [value] = tagged_arguments(value, name)?;
            Ok(Anchor::Metric(metric(value)?))
        }
        "NeumeCore.Anchor.relative" => {
            let [value] = tagged_arguments(value, name)?;
            Ok(Anchor::Relative(relative(value)?))
        }
        _ => Err(format!("unknown Anchor constructor: `{name}`")),
    }
}

fn anchor_json(anchor: &Anchor<String, CoordDomain>) -> Value {
    match anchor {
        Anchor::Ordinal(ordinal) => tag("NeumeCore.Anchor.ordinal", vec![ordinal_json(ordinal)]),
        Anchor::Metric(metric) => tag("NeumeCore.Anchor.metric", vec![metric_json(metric)]),
        Anchor::Relative(relative) => {
            tag("NeumeCore.Anchor.relative", vec![relative_json(relative)])
        }
    }
}

pub fn patch(value: &Value) -> Result<SvsPatch, String> {
    let fields = object(value)?;
    Ok(SvsPatch {
        id: optional_string(required(fields, "id")?)?,
        track_id: string(required(fields, "trackId")?)?,
        anchor: anchor(required(fields, "anchor")?)?,
        channel: string(required(fields, "channel")?)?,
        base_digest: string(required(fields, "baseDigest")?)?,
        anchor_version: version(required(fields, "anchorVersion")?)?,
        payload: pin_payload(required(fields, "payload")?)?,
    })
}

pub fn patch_json(patch: &SvsPatch) -> Value {
    json!({
        "id": patch.id,
        "trackId": patch.track_id,
        "anchor": anchor_json(&patch.anchor),
        "channel": patch.channel,
        "baseDigest": patch.base_digest,
        "anchorVersion": patch.anchor_version,
        "payload": pin_payload_json(&patch.payload),
    })
}

fn assembly_error(value: &Value) -> Result<AssemblyError, String> {
    match tagged(value)? {
        ("NeumeCore.AssemblyError.invalidSegment", []) => Ok(AssemblyError::InvalidSegment),
        ("NeumeCore.AssemblyError.segmentsOverlap", []) => Ok(AssemblyError::SegmentsOverlap),
        ("NeumeCore.AssemblyError.nonMonotone", []) => Ok(AssemblyError::NonMonotone),
        (name, _) => Err(format!("unknown AssemblyError constructor: `{name}`")),
    }
}

fn construction_error(value: &Value) -> Result<WarpConstructionError, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.WarpConstructionError.assembly" => {
            let [error] = tagged_arguments(value, name)?;
            Ok(WarpConstructionError::Assembly(assembly_error(error)?))
        }
        "NeumeCore.WarpConstructionError.missingTempoEvents" => {
            let [] = tagged_arguments(value, name)?;
            Ok(WarpConstructionError::MissingTempoEvents)
        }
        "NeumeCore.WarpConstructionError.invalidTempoSteps" => {
            let [] = tagged_arguments(value, name)?;
            Ok(WarpConstructionError::InvalidTempoSteps)
        }
        "NeumeCore.WarpConstructionError.invalidFrameRate" => {
            let [] = tagged_arguments(value, name)?;
            Ok(WarpConstructionError::InvalidFrameRate)
        }
        _ => Err(format!(
            "unknown WarpConstructionError constructor: `{name}`"
        )),
    }
}

fn construction_error_json(error: &WarpConstructionError) -> Value {
    let (name, args) = match error {
        WarpConstructionError::Assembly(error) => {
            ("assembly", vec![super::assembly_error_json(*error)])
        }
        WarpConstructionError::MissingTempoEvents => ("missingTempoEvents", vec![]),
        WarpConstructionError::InvalidTempoSteps => ("invalidTempoSteps", vec![]),
        WarpConstructionError::InvalidFrameRate => ("invalidFrameRate", vec![]),
    };
    tag(&format!("NeumeCore.WarpConstructionError.{name}"), args)
}

fn provider_error(value: &Value) -> Result<WarpProviderError, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.WarpProviderError.constructionFailed" => {
            let [error] = tagged_arguments(value, name)?;
            Ok(WarpProviderError::ConstructionFailed(construction_error(
                error,
            )?))
        }
        "NeumeCore.WarpProviderError.warpProviderRequired" => {
            let [] = tagged_arguments(value, name)?;
            Ok(WarpProviderError::WarpProviderRequired)
        }
        _ => Err(format!("unknown WarpProviderError constructor: `{name}`")),
    }
}

fn provider_error_json(error: &WarpProviderError) -> Value {
    match error {
        WarpProviderError::ConstructionFailed(error) => tag(
            "NeumeCore.WarpProviderError.constructionFailed",
            vec![construction_error_json(error)],
        ),
        WarpProviderError::WarpProviderRequired => {
            tag("NeumeCore.WarpProviderError.warpProviderRequired", vec![])
        }
    }
}

fn coverage(value: &Value) -> Result<Coverage, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.Coverage.ok" => {
            let [interval] = tagged_arguments(value, name)?;
            let [start, stop] = arguments(interval)?;
            Ok(Coverage::Ok((coord_value(start)?, coord_value(stop)?)))
        }
        "NeumeCore.Coverage.clip" => {
            let [covered, lost] = tagged_arguments(value, name)?;
            Ok(Coverage::Clip {
                covered: array(covered)?
                    .iter()
                    .map(super::interval)
                    .collect::<Result<Vec<_>, _>>()?,
                lost: array(lost)?
                    .iter()
                    .map(super::interval)
                    .collect::<Result<Vec<_>, _>>()?,
            })
        }
        "NeumeCore.Coverage.undefined" => {
            let [] = tagged_arguments(value, name)?;
            Ok(Coverage::Undefined)
        }
        _ => Err(format!("unknown Coverage constructor: `{name}`")),
    }
}

fn undefined_reason(value: &Value) -> Result<UndefinedReason<String>, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.Transport.UndefinedReason.deleted" => {
            let [id] = tagged_arguments(value, name)?;
            Ok(UndefinedReason::Deleted(string(id)?))
        }
        "NeumeCore.Transport.UndefinedReason.boundaryMerged" => {
            let [] = tagged_arguments(value, name)?;
            Ok(UndefinedReason::BoundaryMerged)
        }
        "NeumeCore.Transport.UndefinedReason.adjacencyBroken" => {
            let [] = tagged_arguments(value, name)?;
            Ok(UndefinedReason::AdjacencyBroken)
        }
        "NeumeCore.Transport.UndefinedReason.outsideWarp" => {
            let [] = tagged_arguments(value, name)?;
            Ok(UndefinedReason::OutsideWarp)
        }
        _ => Err(format!(
            "unknown Transport.UndefinedReason constructor: `{name}`"
        )),
    }
}

fn undefined_reason_json(reason: &UndefinedReason<String>) -> Value {
    match reason {
        UndefinedReason::Deleted(id) => tag(
            "NeumeCore.Transport.UndefinedReason.deleted",
            vec![json!(id)],
        ),
        UndefinedReason::BoundaryMerged => {
            tag("NeumeCore.Transport.UndefinedReason.boundaryMerged", vec![])
        }
        UndefinedReason::AdjacencyBroken => tag(
            "NeumeCore.Transport.UndefinedReason.adjacencyBroken",
            vec![],
        ),
        UndefinedReason::OutsideWarp => {
            tag("NeumeCore.Transport.UndefinedReason.outsideWarp", vec![])
        }
    }
}

fn transport_result(value: &Value) -> Result<TransportResult<String, CoordDomain>, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.Transport.Result.ok" => {
            let [value] = tagged_arguments(value, name)?;
            Ok(TransportResult::Ok(anchor(value)?))
        }
        "NeumeCore.Transport.Result.clip" => {
            let [covered, lost] = tagged_arguments(value, name)?;
            Ok(TransportResult::Clip {
                covered: array(covered)?
                    .iter()
                    .map(metric)
                    .collect::<Result<Vec<_>, _>>()?,
                lost: array(lost)?
                    .iter()
                    .map(super::interval)
                    .collect::<Result<Vec<_>, _>>()?,
            })
        }
        "NeumeCore.Transport.Result.ambiguous" => {
            let [candidates] = tagged_arguments(value, name)?;
            Ok(TransportResult::Ambiguous(
                array(candidates)?
                    .iter()
                    .map(anchor)
                    .collect::<Result<Vec<_>, _>>()?,
            ))
        }
        "NeumeCore.Transport.Result.undefined" => {
            let [reason] = tagged_arguments(value, name)?;
            Ok(TransportResult::Undefined(undefined_reason(reason)?))
        }
        _ => Err(format!("unknown Transport.Result constructor: `{name}`")),
    }
}

fn transport_result_json(result: &TransportResult<String, CoordDomain>) -> Value {
    match result {
        TransportResult::Ok(anchor) => {
            tag("NeumeCore.Transport.Result.ok", vec![anchor_json(anchor)])
        }
        TransportResult::Clip { covered, lost } => tag(
            "NeumeCore.Transport.Result.clip",
            vec![
                Value::Array(covered.iter().map(metric_json).collect()),
                Value::Array(lost.iter().map(super::interval_json).collect()),
            ],
        ),
        TransportResult::Ambiguous(candidates) => tag(
            "NeumeCore.Transport.Result.ambiguous",
            vec![Value::Array(candidates.iter().map(anchor_json).collect())],
        ),
        TransportResult::Undefined(reason) => tag(
            "NeumeCore.Transport.Result.undefined",
            vec![undefined_reason_json(reason)],
        ),
    }
}

fn transport_error(value: &Value) -> Result<TransportError<String, WarpProviderError>, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.Transport.Error.futureVersion" => {
            let [version] = tagged_arguments(value, name)?;
            Ok(TransportError::FutureVersion(self::version(version)?))
        }
        "NeumeCore.Transport.Error.logTruncated" => {
            let [] = tagged_arguments(value, name)?;
            Ok(TransportError::LogTruncated)
        }
        "NeumeCore.Transport.Error.unknownRef" => {
            let [id] = tagged_arguments(value, name)?;
            Ok(TransportError::UnknownRef(string(id)?))
        }
        "NeumeCore.Transport.Error.provider" => {
            let [error] = tagged_arguments(value, name)?;
            Ok(TransportError::Provider(provider_error(error)?))
        }
        "NeumeCore.Transport.Error.warpProviderRequired" => {
            let [] = tagged_arguments(value, name)?;
            Ok(TransportError::WarpProviderRequired)
        }
        "NeumeCore.Transport.Error.invalidInterval" => {
            let [] = tagged_arguments(value, name)?;
            Ok(TransportError::InvalidInterval)
        }
        "NeumeCore.Transport.Error.invalidLog" => {
            let [] = tagged_arguments(value, name)?;
            Ok(TransportError::InvalidLog)
        }
        _ => Err(format!("unknown Transport.Error constructor: `{name}`")),
    }
}

fn transport_error_json(error: &TransportError<String, WarpProviderError>) -> Value {
    let (name, args) = match error {
        TransportError::FutureVersion(version) => ("futureVersion", vec![json!(version)]),
        TransportError::LogTruncated => ("logTruncated", vec![]),
        TransportError::UnknownRef(id) => ("unknownRef", vec![json!(id)]),
        TransportError::Provider(error) => ("provider", vec![provider_error_json(error)]),
        TransportError::WarpProviderRequired => ("warpProviderRequired", vec![]),
        TransportError::InvalidInterval => ("invalidInterval", vec![]),
        TransportError::InvalidLog => ("invalidLog", vec![]),
    };
    tag(&format!("NeumeCore.Transport.Error.{name}"), args)
}

fn dead_reason(value: &Value) -> Result<DeadReason, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.DeadReason.transportResult" => {
            let [result] = tagged_arguments(value, name)?;
            Ok(DeadReason::TransportResult(Box::new(transport_result(
                result,
            )?)))
        }
        "NeumeCore.DeadReason.transportError" => {
            let [error] = tagged_arguments(value, name)?;
            Ok(DeadReason::TransportError(transport_error(error)?))
        }
        "NeumeCore.DeadReason.echoMapResult" => {
            let [result] = tagged_arguments(value, name)?;
            Ok(DeadReason::EchoMapResult(Box::new(coverage(result)?)))
        }
        "NeumeCore.DeadReason.echoWarpFailed" => {
            let [error] = tagged_arguments(value, name)?;
            Ok(DeadReason::EchoWarpFailed(construction_error(error)?))
        }
        "NeumeCore.DeadReason.discarded" => {
            let [reason] = tagged_arguments(value, name)?;
            Ok(DeadReason::Discarded(string(reason)?))
        }
        _ => Err(format!("unknown DeadReason constructor: `{name}`")),
    }
}

pub fn dead_reason_json(reason: &DeadReason) -> Value {
    match reason {
        DeadReason::TransportResult(result) => tag(
            "NeumeCore.DeadReason.transportResult",
            vec![transport_result_json(result)],
        ),
        DeadReason::TransportError(error) => tag(
            "NeumeCore.DeadReason.transportError",
            vec![transport_error_json(error)],
        ),
        DeadReason::EchoMapResult(result) => tag(
            "NeumeCore.DeadReason.echoMapResult",
            vec![super::coverage_json(result)],
        ),
        DeadReason::EchoWarpFailed(error) => tag(
            "NeumeCore.DeadReason.echoWarpFailed",
            vec![construction_error_json(error)],
        ),
        DeadReason::Discarded(reason) => tag("NeumeCore.DeadReason.discarded", vec![json!(reason)]),
    }
}

fn dead_patch(value: &Value) -> Result<(SvsPatch, DeadReason), String> {
    let [patch, reason] = arguments(value)?;
    Ok((self::patch(patch)?, dead_reason(reason)?))
}

fn dead_patch_json((patch, reason): &(SvsPatch, DeadReason)) -> Value {
    json!([patch_json(patch), dead_reason_json(reason)])
}

pub fn graph_ref(value: &Value) -> Result<Option<GenerationGraphRef>, String> {
    if value.is_null() {
        return Ok(None);
    }
    let fields = object(value)?;
    Ok(Some(GenerationGraphRef {
        graph_id: version(required(fields, "graphId")?)?,
        revision: version(required(fields, "revision")?)?,
    }))
}

fn check_exact_fields(fields: &Map<String, Value>, expected: &[&str]) -> Result<(), String> {
    for key in fields.keys() {
        if !expected.contains(&key.as_str()) {
            return Err(format!("unexpected field `{key}` in object"));
        }
    }
    for key in expected {
        if !fields.contains_key(*key) {
            return Err(format!("object is missing `{key}`"));
        }
    }
    Ok(())
}

pub fn channel_decl(value: &Value) -> Result<ChannelDecl, String> {
    let fields = object(value)?;
    check_exact_fields(fields, &["id", "valueSchema"])?;
    Ok(ChannelDecl {
        id: string(required(fields, "id")?)?,
        value_schema: string(required(fields, "valueSchema")?)?,
    })
}

pub fn channel_decl_json(value: &ChannelDecl) -> Value {
    json!({"id": value.id, "valueSchema": value.value_schema})
}

pub fn seam_input_slot(value: &Value) -> Result<SeamInputSlot, String> {
    let fields = object(value)?;
    check_exact_fields(fields, &["name", "valueSchema", "required", "source"])?;
    Ok(SeamInputSlot {
        name: string(required(fields, "name")?)?,
        value_schema: string(required(fields, "valueSchema")?)?,
        required: bool_value(required(fields, "required")?)?,
        source: optional_string(required(fields, "source")?)?,
    })
}

pub fn seam_input_slot_json(value: &SeamInputSlot) -> Value {
    json!({
        "name": value.name,
        "valueSchema": value.value_schema,
        "required": bool_json(value.required),
        "source": value.source,
    })
}

pub fn seam_schema(value: &Value) -> Result<SeamSchema, String> {
    let fields = object(value)?;
    check_exact_fields(fields, &["id", "version", "inputs"])?;
    Ok(SeamSchema {
        id: string(required(fields, "id")?)?,
        version: version(required(fields, "version")?)?,
        inputs: array(required(fields, "inputs")?)?
            .iter()
            .map(seam_input_slot)
            .collect::<Result<Vec<_>, _>>()?,
    })
}

pub fn seam_schema_json(value: &SeamSchema) -> Value {
    json!({
        "id": value.id,
        "version": value.version,
        "inputs": value.inputs.iter().map(seam_input_slot_json).collect::<Vec<_>>(),
    })
}

pub fn track_seam(value: &Value) -> Result<TrackSeam, String> {
    let fields = object(value)?;
    check_exact_fields(fields, &["schemaId", "schemaVersion", "channels", "routes"])?;
    Ok(TrackSeam {
        schema_id: string(required(fields, "schemaId")?)?,
        schema_version: version(required(fields, "schemaVersion")?)?,
        channels: array(required(fields, "channels")?)?
            .iter()
            .map(channel_decl)
            .collect::<Result<Vec<_>, _>>()?,
        routes: array(required(fields, "routes")?)?
            .iter()
            .map(|entry| -> Result<(String, String), String> {
                let [channel, target] = arguments(entry)?;
                Ok((string(channel)?, string(target)?))
            })
            .collect::<Result<Vec<_>, _>>()?,
    })
}

pub fn optional_track_seam(value: &Value) -> Result<Option<TrackSeam>, String> {
    if value.is_null() {
        Ok(None)
    } else {
        track_seam(value).map(Some)
    }
}

pub fn track_seam_json(value: &TrackSeam) -> Value {
    json!({
        "schemaId": value.schema_id,
        "schemaVersion": value.schema_version,
        "channels": value.channels.iter().map(channel_decl_json).collect::<Vec<_>>(),
        "routes": value.routes.iter().map(|(channel, target)| json!([channel, target])).collect::<Vec<_>>(),
    })
}

pub fn optional_track_seam_json(value: &Option<TrackSeam>) -> Value {
    value.as_ref().map_or(Value::Null, track_seam_json)
}

pub fn resolved_route_json(value: &ResolvedRoute) -> Value {
    json!({"channel": value.channel, "slot": value.slot, "source": value.source})
}

pub fn seam_issue(value: &Value) -> Result<SeamIssue, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.SeamIssue.emptyTrackSchemaId" => {
            let [] = tagged_arguments(value, name)?;
            Ok(SeamIssue::EmptyTrackSchemaId)
        }
        "NeumeCore.SeamIssue.emptySchemaId" => {
            let [] = tagged_arguments(value, name)?;
            Ok(SeamIssue::EmptySchemaId)
        }
        "NeumeCore.SeamIssue.schemaIdMismatch" => {
            let [expected, actual] = tagged_arguments(value, name)?;
            Ok(SeamIssue::SchemaIdMismatch {
                expected: string(expected)?,
                actual: string(actual)?,
            })
        }
        "NeumeCore.SeamIssue.schemaVersionMismatch" => {
            let [expected, actual] = tagged_arguments(value, name)?;
            Ok(SeamIssue::SchemaVersionMismatch {
                expected: version(expected)?,
                actual: version(actual)?,
            })
        }
        "NeumeCore.SeamIssue.emptySlotName" => {
            let [] = tagged_arguments(value, name)?;
            Ok(SeamIssue::EmptySlotName)
        }
        "NeumeCore.SeamIssue.duplicateSlot" => {
            let [name] = tagged_arguments(value, name)?;
            Ok(SeamIssue::DuplicateSlot(string(name)?))
        }
        "NeumeCore.SeamIssue.slotValueSchemaEmpty" => {
            let [slot] = tagged_arguments(value, name)?;
            Ok(SeamIssue::SlotValueSchemaEmpty(string(slot)?))
        }
        "NeumeCore.SeamIssue.emptyChannelId" => {
            let [] = tagged_arguments(value, name)?;
            Ok(SeamIssue::EmptyChannelId)
        }
        "NeumeCore.SeamIssue.duplicateChannel" => {
            let [channel] = tagged_arguments(value, name)?;
            Ok(SeamIssue::DuplicateChannel(string(channel)?))
        }
        "NeumeCore.SeamIssue.channelValueSchemaEmpty" => {
            let [channel] = tagged_arguments(value, name)?;
            Ok(SeamIssue::ChannelValueSchemaEmpty(string(channel)?))
        }
        "NeumeCore.SeamIssue.unknownRouteChannel" => {
            let [channel] = tagged_arguments(value, name)?;
            Ok(SeamIssue::UnknownRouteChannel(string(channel)?))
        }
        "NeumeCore.SeamIssue.duplicateRouteChannel" => {
            let [channel] = tagged_arguments(value, name)?;
            Ok(SeamIssue::DuplicateRouteChannel(string(channel)?))
        }
        "NeumeCore.SeamIssue.duplicateRouteTarget" => {
            let [slot] = tagged_arguments(value, name)?;
            Ok(SeamIssue::DuplicateRouteTarget(string(slot)?))
        }
        "NeumeCore.SeamIssue.unknownTargetSlot" => {
            let [slot] = tagged_arguments(value, name)?;
            Ok(SeamIssue::UnknownTargetSlot(string(slot)?))
        }
        "NeumeCore.SeamIssue.valueSchemaMismatch" => {
            let [channel, slot, expected, actual] = tagged_arguments(value, name)?;
            Ok(SeamIssue::ValueSchemaMismatch {
                channel: string(channel)?,
                slot: string(slot)?,
                expected: string(expected)?,
                actual: string(actual)?,
            })
        }
        "NeumeCore.SeamIssue.missingRequiredSlot" => {
            let [slot] = tagged_arguments(value, name)?;
            Ok(SeamIssue::MissingRequiredSlot(string(slot)?))
        }
        _ => Err(format!("unknown SeamIssue constructor: `{name}`")),
    }
}

pub fn seam_issue_json(value: &SeamIssue) -> Value {
    let prefix = "NeumeCore.SeamIssue";
    match value {
        SeamIssue::EmptyTrackSchemaId => tag(&format!("{prefix}.emptyTrackSchemaId"), vec![]),
        SeamIssue::EmptySchemaId => tag(&format!("{prefix}.emptySchemaId"), vec![]),
        SeamIssue::SchemaIdMismatch { expected, actual } => tag(
            &format!("{prefix}.schemaIdMismatch"),
            vec![json!(expected), json!(actual)],
        ),
        SeamIssue::SchemaVersionMismatch { expected, actual } => tag(
            &format!("{prefix}.schemaVersionMismatch"),
            vec![json!(expected), json!(actual)],
        ),
        SeamIssue::EmptySlotName => tag(&format!("{prefix}.emptySlotName"), vec![]),
        SeamIssue::DuplicateSlot(name) => {
            tag(&format!("{prefix}.duplicateSlot"), vec![json!(name)])
        }
        SeamIssue::SlotValueSchemaEmpty(slot) => {
            tag(&format!("{prefix}.slotValueSchemaEmpty"), vec![json!(slot)])
        }
        SeamIssue::EmptyChannelId => tag(&format!("{prefix}.emptyChannelId"), vec![]),
        SeamIssue::DuplicateChannel(channel) => {
            tag(&format!("{prefix}.duplicateChannel"), vec![json!(channel)])
        }
        SeamIssue::ChannelValueSchemaEmpty(channel) => tag(
            &format!("{prefix}.channelValueSchemaEmpty"),
            vec![json!(channel)],
        ),
        SeamIssue::UnknownRouteChannel(channel) => tag(
            &format!("{prefix}.unknownRouteChannel"),
            vec![json!(channel)],
        ),
        SeamIssue::DuplicateRouteChannel(channel) => tag(
            &format!("{prefix}.duplicateRouteChannel"),
            vec![json!(channel)],
        ),
        SeamIssue::DuplicateRouteTarget(slot) => {
            tag(&format!("{prefix}.duplicateRouteTarget"), vec![json!(slot)])
        }
        SeamIssue::UnknownTargetSlot(slot) => {
            tag(&format!("{prefix}.unknownTargetSlot"), vec![json!(slot)])
        }
        SeamIssue::ValueSchemaMismatch {
            channel,
            slot,
            expected,
            actual,
        } => tag(
            &format!("{prefix}.valueSchemaMismatch"),
            vec![json!(channel), json!(slot), json!(expected), json!(actual)],
        ),
        SeamIssue::MissingRequiredSlot(slot) => {
            tag(&format!("{prefix}.missingRequiredSlot"), vec![json!(slot)])
        }
    }
}

pub fn seam_issues(value: &Value) -> Result<Vec<SeamIssue>, String> {
    array(value)?.iter().map(seam_issue).collect()
}

pub fn seam_issues_json(values: &[SeamIssue]) -> Value {
    Value::Array(values.iter().map(seam_issue_json).collect())
}

pub fn seam_error(value: &Value) -> Result<SeamError, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.SeamError.unknownChannel" => {
            let [channel] = tagged_arguments(value, name)?;
            Ok(SeamError::UnknownChannel(string(channel)?))
        }
        "NeumeCore.SeamError.unroutedChannel" => {
            let [channel] = tagged_arguments(value, name)?;
            Ok(SeamError::UnroutedChannel(string(channel)?))
        }
        "NeumeCore.SeamError.unknownSlot" => {
            let [slot] = tagged_arguments(value, name)?;
            Ok(SeamError::UnknownSlot(string(slot)?))
        }
        "NeumeCore.SeamError.unknownSource" => {
            let [source] = tagged_arguments(value, name)?;
            Ok(SeamError::UnknownSource(string(source)?))
        }
        _ => Err(format!("unknown SeamError constructor: `{name}`")),
    }
}

pub fn seam_error_json(value: &SeamError) -> Value {
    let prefix = "NeumeCore.SeamError";
    match value {
        SeamError::UnknownChannel(channel) => {
            tag(&format!("{prefix}.unknownChannel"), vec![json!(channel)])
        }
        SeamError::UnroutedChannel(channel) => {
            tag(&format!("{prefix}.unroutedChannel"), vec![json!(channel)])
        }
        SeamError::UnknownSlot(slot) => tag(&format!("{prefix}.unknownSlot"), vec![json!(slot)]),
        SeamError::UnknownSource(source) => {
            tag(&format!("{prefix}.unknownSource"), vec![json!(source)])
        }
    }
}

pub fn seam_history_error_json(error: &parhelion::seam::Error) -> Value {
    let prefix = "NeumeCore.Seam.Error";
    match error {
        parhelion::seam::Error::History(reason) => tag(
            &format!("{prefix}.history"),
            vec![history_error_json(reason)],
        ),
        parhelion::seam::Error::NotVocal(track_id) => {
            tag(&format!("{prefix}.notVocal"), vec![json!(track_id)])
        }
        parhelion::seam::Error::InvalidSeam(issues) => tag(
            &format!("{prefix}.invalidSeam"),
            vec![seam_issues_json(issues)],
        ),
    }
}

pub fn seam_base_error_json(error: &SeamBaseError) -> Value {
    let prefix = "NeumeCore.Seam.BaseError";
    match error {
        SeamBaseError::Resolution(reason) => tag(
            &format!("{prefix}.resolution"),
            vec![seam_error_json(reason)],
        ),
        SeamBaseError::Lifecycle(reason) => tag(
            &format!("{prefix}.lifecycle"),
            vec![lifecycle_error_json(reason)],
        ),
    }
}

pub fn extras(value: &Value) -> Result<SvsExtras, String> {
    let fields = object(value)?;
    check_exact_fields(fields, &["unimplemented", "generationGraph", "seam"])?;
    Ok(SvsExtras {
        unimplemented: id_list(required(fields, "unimplemented")?)?,
        generation_graph: graph_ref(required(fields, "generationGraph")?)?,
        seam: optional_track_seam(required(fields, "seam")?)?,
    })
}

pub fn extras_json(extras: &SvsExtras) -> Value {
    json!({
        "unimplemented": extras.unimplemented,
        "generationGraph": extras.generation_graph.map(|graph| json!({"graphId":graph.graph_id,"revision":graph.revision})),
        "seam": optional_track_seam_json(&extras.seam),
    })
}

fn track_kind(value: &Value) -> Result<TrackKind, String> {
    match tagged(value)? {
        ("NeumeCore.TrackKind.vocal", []) => Ok(TrackKind::Vocal),
        ("NeumeCore.TrackKind.tempo", []) => Ok(TrackKind::Tempo),
        ("NeumeCore.TrackKind.audio", []) => Ok(TrackKind::Audio),
        (name, _) => Err(format!("unknown TrackKind constructor: `{name}`")),
    }
}

fn track_kind_json(kind: TrackKind) -> Value {
    tag(
        match kind {
            TrackKind::Vocal => "NeumeCore.TrackKind.vocal",
            TrackKind::Tempo => "NeumeCore.TrackKind.tempo",
            TrackKind::Audio => "NeumeCore.TrackKind.audio",
        },
        vec![],
    )
}

fn track_element(value: &Value) -> Result<TrackElement<PinNote>, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.TrackElement.content" => {
            let [content] = tagged_arguments(value, name)?;
            Ok(TrackElement::Content(pin_note(content)?))
        }
        "NeumeCore.TrackElement.tempo" => {
            let [milli] = tagged_arguments(value, name)?;
            Ok(TrackElement::Tempo(version(milli)?))
        }
        _ => Err(format!("unknown TrackElement constructor: `{name}`")),
    }
}

fn track_element_json(element: &TrackElement<PinNote>) -> Value {
    match element {
        TrackElement::Content(content) => tag(
            "NeumeCore.TrackElement.content",
            vec![pin_note_json(content)],
        ),
        TrackElement::Tempo(milli) => tag("NeumeCore.TrackElement.tempo", vec![json!(milli)]),
    }
}

fn track_spans(value: &Value) -> Result<TrackSpans<String>, String> {
    array(value)?
        .iter()
        .map(|snapshot| {
            let [version_value, spans] = arguments(snapshot)?;
            let spans = array(spans)?
                .iter()
                .map(|span| {
                    let [id, start, stop] = arguments(span)?;
                    Ok((string(id)?, (coord_value(start)?, coord_value(stop)?)))
                })
                .collect::<Result<Vec<_>, String>>()?;
            Ok((version(version_value)?, spans))
        })
        .collect()
}

fn track_spans_json(spans: &TrackSpans<String>) -> Value {
    Value::Array(
        spans
            .iter()
            .map(|(version, spans)| {
                json!([
                    version,
                    spans
                        .iter()
                        .map(|(id, (start, stop))| {
                            json!([id, coord_json(start), coord_json(stop)])
                        })
                        .collect::<Vec<_>>()
                ])
            })
            .collect(),
    )
}

pub fn track(value: &Value) -> Result<SvsTrack, String> {
    let fields = object(value)?;
    unit(required(fields, "metadata")?)?;
    Ok(SvsTrack {
        id: string(required(fields, "id")?)?,
        kind: track_kind(required(fields, "kind")?)?,
        name: optional_string(required(fields, "name")?)?,
        metadata: (),
        extras: extras(required(fields, "extras")?)?,
        space: space(required(fields, "space")?)?,
        spans_by_version: track_spans(required(fields, "spansByVersion")?)?,
        version_clock: array(required(fields, "versionClock")?)?
            .iter()
            .map(|entry| {
                let [space, edit] = arguments(entry)?;
                Ok((version(space)?, version(edit)?))
            })
            .collect::<Result<Vec<_>, String>>()?,
        elements_by_id: array(required(fields, "elementsById")?)?
            .iter()
            .map(|entry| {
                let [id, element] = arguments(entry)?;
                Ok((string(id)?, track_element(element)?))
            })
            .collect::<Result<Vec<_>, String>>()?,
        patches: array(required(fields, "patches")?)?
            .iter()
            .map(patch)
            .collect::<Result<Vec<_>, _>>()?,
        dead_patches: array(required(fields, "deadPatches")?)?
            .iter()
            .map(dead_patch)
            .collect::<Result<Vec<_>, _>>()?,
        seen_patch_ids: id_list(required(fields, "seenPatchIds")?)?,
    })
}

pub fn track_json(track: &SvsTrack) -> Value {
    json!({
        "id": track.id,
        "kind": track_kind_json(track.kind),
        "name": track.name,
        "metadata": null,
        "extras": extras_json(&track.extras),
        "space": space_json(&track.space),
        "spansByVersion": track_spans_json(&track.spans_by_version),
        "versionClock": track.version_clock,
        "elementsById": track.elements_by_id.iter().map(|(id, element)| {
            json!([id, track_element_json(element)])
        }).collect::<Vec<_>>(),
        "patches": track.patches.iter().map(patch_json).collect::<Vec<_>>(),
        "deadPatches": track.dead_patches.iter().map(dead_patch_json).collect::<Vec<_>>(),
        "seenPatchIds": track.seen_patch_ids,
    })
}

fn track_entry(value: &Value) -> Result<(String, SvsTrack), String> {
    let [id, track] = arguments(value)?;
    Ok((string(id)?, self::track(track)?))
}

fn track_entry_json((id, track): &(String, SvsTrack)) -> Value {
    json!([id, track_json(track)])
}

fn tempo_steps(value: &Value) -> Result<Vec<(u64, u64)>, String> {
    array(value)?
        .iter()
        .map(|step| {
            let [tick, milli] = arguments(step)?;
            Ok((version(tick)?, version(milli)?))
        })
        .collect()
}

fn time_sigs(value: &Value) -> Result<Vec<TimeSigEvent>, String> {
    array(value)?
        .iter()
        .map(|event| {
            let [bar, numerator, denominator] = arguments(event)?;
            Ok((version(bar)?, (version(numerator)?, version(denominator)?)))
        })
        .collect()
}

fn time_sigs_json(events: &[TimeSigEvent]) -> Value {
    Value::Array(
        events
            .iter()
            .map(|(bar, (numerator, denominator))| json!([bar, numerator, denominator]))
            .collect(),
    )
}

pub fn workspace(value: &Value) -> Result<SvsWorkspace, String> {
    let fields = object(value)?;
    Ok(SvsWorkspace {
        id: string(required(fields, "id")?)?,
        edit_version: version(required(fields, "editVersion")?)?,
        tracks: array(required(fields, "tracks")?)?
            .iter()
            .map(track_entry)
            .collect::<Result<Vec<_>, _>>()?,
        globals: array(required(fields, "globals")?)?
            .iter()
            .map(track_entry)
            .collect::<Result<Vec<_>, _>>()?,
        seen_track_ids: id_list(required(fields, "seenTrackIds")?)?,
        next_patch_seq: version(required(fields, "nextPatchSeq")?)?,
        tempo_steps_by_edit_version: array(required(fields, "tempoStepsByEditVersion")?)?
            .iter()
            .map(|entry| {
                let [version_value, steps] = arguments(entry)?;
                Ok((version(version_value)?, tempo_steps(steps)?))
            })
            .collect::<Result<Vec<_>, String>>()?,
        tpqn: version(required(fields, "tpqn")?)?,
        frame_rate: match required(fields, "frameRate")? {
            Value::Null => None,
            value => Some(coord_value(value)?),
        },
        time_sigs: time_sigs(required(fields, "timeSigs")?)?,
    })
}

pub fn workspace_json(workspace: &SvsWorkspace) -> Value {
    json!({
        "id": workspace.id,
        "editVersion": workspace.edit_version,
        "tracks": workspace.tracks.iter().map(track_entry_json).collect::<Vec<_>>(),
        "globals": workspace.globals.iter().map(track_entry_json).collect::<Vec<_>>(),
        "seenTrackIds": workspace.seen_track_ids,
        "nextPatchSeq": workspace.next_patch_seq,
        "tempoStepsByEditVersion": workspace.tempo_steps_by_edit_version.iter().map(|(version, steps)| {
            json!([version, steps])
        }).collect::<Vec<_>>(),
        "tpqn": workspace.tpqn,
        "frameRate": workspace.frame_rate.as_ref().map_or(Value::Null, coord_json),
        "timeSigs": time_sigs_json(&workspace.time_sigs),
    })
}

fn delta_element(value: &Value) -> Result<Delta<TrackElement<PinNote>>, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.Delta.upsert" => {
            let [element] = tagged_arguments(value, name)?;
            Ok(Delta::Upsert(track_element(element)?))
        }
        "NeumeCore.Delta.delete" => {
            let [] = tagged_arguments(value, name)?;
            Ok(Delta::Delete)
        }
        _ => Err(format!("unknown Delta constructor: `{name}`")),
    }
}

fn delta_element_json(delta: &Delta<TrackElement<PinNote>>) -> Value {
    match delta {
        Delta::Upsert(element) => tag("NeumeCore.Delta.upsert", vec![track_element_json(element)]),
        Delta::Delete => tag("NeumeCore.Delta.delete", vec![]),
    }
}

fn delta_interval(value: &Value) -> Result<Delta<Interval>, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.Delta.upsert" => {
            let [span] = tagged_arguments(value, name)?;
            Ok(Delta::Upsert(super::interval(span)?))
        }
        "NeumeCore.Delta.delete" => {
            let [] = tagged_arguments(value, name)?;
            Ok(Delta::Delete)
        }
        _ => Err(format!("unknown Delta constructor: `{name}`")),
    }
}

fn delta_interval_json(delta: &Delta<Interval>) -> Value {
    match delta {
        Delta::Upsert(span) => tag("NeumeCore.Delta.upsert", vec![super::interval_json(span)]),
        Delta::Delete => tag("NeumeCore.Delta.delete", vec![]),
    }
}

fn side_changes(value: &Value) -> Result<SideChanges<PinNote, PinPayload>, String> {
    let fields = object(value)?;
    Ok(SideChanges {
        elements: array(required(fields, "elements")?)?
            .iter()
            .map(|entry| {
                let [id, delta] = arguments(entry)?;
                Ok((string(id)?, delta_element(delta)?))
            })
            .collect::<Result<Vec<_>, String>>()?,
        span_snapshot: array(required(fields, "spanSnapshot")?)?
            .iter()
            .map(|entry| {
                let [id, delta] = arguments(entry)?;
                Ok((string(id)?, delta_interval(delta)?))
            })
            .collect::<Result<Vec<_>, String>>()?,
        patches_remove: id_list(required(fields, "patchesRemove")?)?,
        patches_add: array(required(fields, "patchesAdd")?)?
            .iter()
            .map(patch)
            .collect::<Result<Vec<_>, _>>()?,
    })
}

fn side_changes_json(changes: &SideChanges<PinNote, PinPayload>) -> Value {
    json!({
        "elements": changes.elements.iter().map(|(id, delta)| {
            json!([id, delta_element_json(delta)])
        }).collect::<Vec<_>>(),
        "spanSnapshot": changes.span_snapshot.iter().map(|(id, delta)| {
            json!([id, delta_interval_json(delta)])
        }).collect::<Vec<_>>(),
        "patchesRemove": changes.patches_remove,
        "patchesAdd": changes.patches_add.iter().map(patch_json).collect::<Vec<_>>(),
    })
}

fn batches(value: &Value) -> Result<Vec<TrackBatch<PinNote, PinPayload>>, String> {
    array(value)?
        .iter()
        .map(|batch| {
            let [track_id, ops, changes] = arguments(batch)?;
            Ok((
                string(track_id)?,
                array(ops)?
                    .iter()
                    .map(op_value)
                    .collect::<Result<Vec<_>, _>>()?,
                side_changes(changes)?,
            ))
        })
        .collect()
}

fn batches_json(batches: &[TrackBatch<PinNote, PinPayload>]) -> Value {
    Value::Array(
        batches
            .iter()
            .map(|(track_id, ops, changes)| {
                json!([
                    track_id,
                    ops.iter().map(op_json).collect::<Vec<_>>(),
                    side_changes_json(changes)
                ])
            })
            .collect(),
    )
}

fn discard_entries(value: &Value) -> Result<Vec<(String, String, String)>, String> {
    array(value)?
        .iter()
        .map(|entry| {
            let [track_id, patch_id, reason] = arguments(entry)?;
            Ok((string(track_id)?, string(patch_id)?, string(reason)?))
        })
        .collect()
}

pub fn command(value: &Value) -> Result<SvsCommand, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.Command.batch" => {
            let [batches, label] = tagged_arguments(value, name)?;
            Ok(SvsCommand::Batch {
                batches: self::batches(batches)?,
                label: string(label)?,
            })
        }
        "NeumeCore.Command.attachPatches" => {
            let [patches, label] = tagged_arguments(value, name)?;
            Ok(SvsCommand::AttachPatches {
                patches: array(patches)?
                    .iter()
                    .map(patch)
                    .collect::<Result<Vec<_>, _>>()?,
                label: string(label)?,
            })
        }
        "NeumeCore.Command.discardPatches" => {
            let [entries, label] = tagged_arguments(value, name)?;
            Ok(SvsCommand::DiscardPatches {
                entries: discard_entries(entries)?,
                label: string(label)?,
            })
        }
        "NeumeCore.Command.repatchPatches" => {
            let [discards, patches, label] = tagged_arguments(value, name)?;
            Ok(SvsCommand::RepatchPatches {
                discards: discard_entries(discards)?,
                patches: array(patches)?
                    .iter()
                    .map(patch)
                    .collect::<Result<Vec<_>, _>>()?,
                label: string(label)?,
            })
        }
        "NeumeCore.Command.addTrack" => {
            let [track, label] = tagged_arguments(value, name)?;
            Ok(SvsCommand::AddTrack {
                track: Box::new(self::track(track)?),
                label: string(label)?,
            })
        }
        "NeumeCore.Command.removeTrack" => {
            let [track_id, label] = tagged_arguments(value, name)?;
            Ok(SvsCommand::RemoveTrack {
                track_id: string(track_id)?,
                label: string(label)?,
            })
        }
        "NeumeCore.Command.renameTrack" => {
            let [track_id, name, label] = tagged_arguments(value, name)?;
            Ok(SvsCommand::RenameTrack {
                track_id: string(track_id)?,
                name: optional_string(name)?,
                label: string(label)?,
            })
        }
        "NeumeCore.Command.putTrackMetadata" => {
            let [track_id, metadata, label] = tagged_arguments(value, name)?;
            unit(metadata)?;
            Ok(SvsCommand::PutTrackMetadata {
                track_id: string(track_id)?,
                metadata: (),
                label: string(label)?,
            })
        }
        "NeumeCore.Command.putTrackExtras" => {
            let [track_id, extras, label] = tagged_arguments(value, name)?;
            Ok(SvsCommand::PutTrackExtras {
                track_id: string(track_id)?,
                extras: self::extras(extras)?,
                label: string(label)?,
            })
        }
        "NeumeCore.Command.setTimeSigs" => {
            let [events, label] = tagged_arguments(value, name)?;
            Ok(SvsCommand::SetTimeSigs {
                events: time_sigs(events)?,
                label: string(label)?,
            })
        }
        "NeumeCore.Command.consumeDead" => {
            let [drained, label] = tagged_arguments(value, name)?;
            Ok(SvsCommand::ConsumeDead {
                drained: array(drained)?
                    .iter()
                    .map(dead_patch)
                    .collect::<Result<Vec<_>, _>>()?,
                label: string(label)?,
            })
        }
        _ => Err(format!("unknown Command constructor: `{name}`")),
    }
}

pub fn command_json(command: &SvsCommand) -> Value {
    match command {
        SvsCommand::Batch { batches, label } => tag(
            "NeumeCore.Command.batch",
            vec![batches_json(batches), json!(label)],
        ),
        SvsCommand::AttachPatches { patches, label } => tag(
            "NeumeCore.Command.attachPatches",
            vec![
                Value::Array(patches.iter().map(patch_json).collect()),
                json!(label),
            ],
        ),
        SvsCommand::DiscardPatches { entries, label } => tag(
            "NeumeCore.Command.discardPatches",
            vec![json!(entries), json!(label)],
        ),
        SvsCommand::RepatchPatches {
            discards,
            patches,
            label,
        } => tag(
            "NeumeCore.Command.repatchPatches",
            vec![
                json!(discards),
                Value::Array(patches.iter().map(patch_json).collect()),
                json!(label),
            ],
        ),
        SvsCommand::AddTrack { track, label } => tag(
            "NeumeCore.Command.addTrack",
            vec![track_json(track), json!(label)],
        ),
        SvsCommand::RemoveTrack { track_id, label } => tag(
            "NeumeCore.Command.removeTrack",
            vec![json!(track_id), json!(label)],
        ),
        SvsCommand::RenameTrack {
            track_id,
            name,
            label,
        } => tag(
            "NeumeCore.Command.renameTrack",
            vec![json!(track_id), json!(name), json!(label)],
        ),
        SvsCommand::PutTrackMetadata {
            track_id, label, ..
        } => tag(
            "NeumeCore.Command.putTrackMetadata",
            vec![json!(track_id), Value::Null, json!(label)],
        ),
        SvsCommand::PutTrackExtras {
            track_id,
            extras,
            label,
        } => tag(
            "NeumeCore.Command.putTrackExtras",
            vec![json!(track_id), extras_json(extras), json!(label)],
        ),
        SvsCommand::SetTimeSigs { events, label } => tag(
            "NeumeCore.Command.setTimeSigs",
            vec![time_sigs_json(events), json!(label)],
        ),
        SvsCommand::ConsumeDead { drained, label } => tag(
            "NeumeCore.Command.consumeDead",
            vec![
                Value::Array(drained.iter().map(dead_patch_json).collect()),
                json!(label),
            ],
        ),
    }
}

pub fn history(value: &Value) -> Result<SvsHistory, String> {
    let fields = object(value)?;
    let nodes = array(required(fields, "nodes")?)?
        .iter()
        .map(|entry| {
            let [id, node] = arguments(entry)?;
            let fields = object(node)?;
            let parent = required(fields, "parent")?;
            let record = required(fields, "record")?;
            let checkpoint = required(fields, "checkpoint")?;
            Ok((
                version(id)?,
                TreeNode {
                    parent: if parent.is_null() {
                        None
                    } else {
                        Some(version(parent)?)
                    },
                    record: if record.is_null() {
                        None
                    } else {
                        Some(command(record)?)
                    },
                    checkpoint: if checkpoint.is_null() {
                        None
                    } else {
                        Some(workspace(checkpoint)?)
                    },
                    label: optional_string(required(fields, "label")?)?,
                },
            ))
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(SvsHistory {
        nodes,
        cursor: version(required(fields, "cursor")?)?,
        seq: version(required(fields, "seq")?)?,
        root_seq: version(required(fields, "rootSeq")?)?,
        present: workspace(required(fields, "present")?)?,
        checkpoint_interval: version(required(fields, "checkpointInterval")?)?,
        max_edges: version(required(fields, "maxEdges")?)?,
    })
}

pub fn history_snapshot(
    value: &Value,
) -> Result<HistorySnapshot<SvsWorkspace, SvsCommand>, String> {
    let fields = object(value)?;
    let nodes = array(required(fields, "nodes")?)?
        .iter()
        .map(|entry| {
            let [id, node] = arguments(entry)?;
            let fields = object(node)?;
            let parent = required(fields, "parent")?;
            let record = required(fields, "record")?;
            let checkpoint = required(fields, "checkpoint")?;
            Ok((
                version(id)?,
                TreeNode {
                    parent: if parent.is_null() {
                        None
                    } else {
                        Some(version(parent)?)
                    },
                    record: if record.is_null() {
                        None
                    } else {
                        Some(command(record)?)
                    },
                    checkpoint: if checkpoint.is_null() {
                        None
                    } else {
                        Some(workspace(checkpoint)?)
                    },
                    label: optional_string(required(fields, "label")?)?,
                },
            ))
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(HistorySnapshot {
        nodes,
        cursor: version(required(fields, "cursor")?)?,
        seq: version(required(fields, "seq")?)?,
        root_seq: version(required(fields, "rootSeq")?)?,
        checkpoint_interval: version(required(fields, "checkpointInterval")?)?,
        max_edges: version(required(fields, "maxEdges")?)?,
    })
}

pub fn history_snapshot_json(snapshot: &HistorySnapshot<SvsWorkspace, SvsCommand>) -> Value {
    json!({
        "nodes": snapshot.nodes.iter().map(|(id, node)| json!([
            id,
            {
                "parent": node.parent,
                "record": node.record.as_ref().map(command_json),
                "checkpoint": node.checkpoint.as_ref().map(workspace_json),
                "label": node.label,
            }
        ])).collect::<Vec<_>>(),
        "cursor": snapshot.cursor,
        "seq": snapshot.seq,
        "rootSeq": snapshot.root_seq,
        "checkpointInterval": snapshot.checkpoint_interval,
        "maxEdges": snapshot.max_edges,
    })
}

pub fn history_json(history: &SvsHistory) -> Value {
    json!({
        "nodes": history.nodes.iter().map(|(id, node)| json!([
            id,
            {
                "parent": node.parent,
                "record": node.record.as_ref().map(command_json),
                "checkpoint": node.checkpoint.as_ref().map(workspace_json),
                "label": node.label,
            }
        ])).collect::<Vec<_>>(),
        "cursor": history.cursor,
        "seq": history.seq,
        "rootSeq": history.root_seq,
        "present": workspace_json(&history.present),
        "checkpointInterval": history.checkpoint_interval,
        "maxEdges": history.max_edges,
    })
}

pub fn id_pairs(value: &Value) -> Result<Vec<(String, String)>, String> {
    array(value)?
        .iter()
        .map(|entry| {
            let [old, new] = arguments(entry)?;
            Ok((string(old)?, string(new)?))
        })
        .collect()
}

pub fn patch_id_pairs(value: &Value) -> Result<Vec<(SvsPatch, String)>, String> {
    array(value)?
        .iter()
        .map(|entry| {
            let [patch, fresh] = arguments(entry)?;
            Ok((self::patch(patch)?, string(fresh)?))
        })
        .collect()
}

fn space_error_json(error: &SpaceError<String>) -> Value {
    let prefix = "NeumeCore.SpaceError";
    match error {
        SpaceError::DuplicateIds => tag(&format!("{prefix}.duplicateIds"), vec![]),
        SpaceError::DuplicateId(id) => tag(&format!("{prefix}.duplicateId"), vec![json!(id)]),
        SpaceError::IdReused(id) => tag(&format!("{prefix}.idReused"), vec![json!(id)]),
        SpaceError::UnknownId(id) => tag(&format!("{prefix}.unknownId"), vec![json!(id)]),
        SpaceError::SplitTrivial => tag(&format!("{prefix}.splitTrivial"), vec![]),
        SpaceError::SplitIdentity => tag(&format!("{prefix}.splitIdentity"), vec![]),
        SpaceError::SplitDuplicateChildren => {
            tag(&format!("{prefix}.splitDuplicateChildren"), vec![])
        }
        SpaceError::MergeTrivial => tag(&format!("{prefix}.mergeTrivial"), vec![]),
        SpaceError::MergeInto => tag(&format!("{prefix}.mergeInto"), vec![]),
        SpaceError::MergeDuplicateIds => tag(&format!("{prefix}.mergeDuplicateIds"), vec![]),
        SpaceError::MergeNotAdjacent => tag(&format!("{prefix}.mergeNotAdjacent"), vec![]),
        SpaceError::MoveSelf => tag(&format!("{prefix}.moveSelf"), vec![]),
        SpaceError::InvalidSpan => tag(&format!("{prefix}.invalidSpan"), vec![]),
    }
}

fn track_error_json(error: &TrackError) -> Value {
    let prefix = "NeumeCore.TrackError";
    match error {
        TrackError::DuplicateTrackIds => tag(&format!("{prefix}.duplicateTrackIds"), vec![]),
        TrackError::ElementsTableMismatch => {
            tag(&format!("{prefix}.elementsTableMismatch"), vec![])
        }
        TrackError::SpansTableMismatch => tag(&format!("{prefix}.spansTableMismatch"), vec![]),
        TrackError::InvalidTrackSpan { id, span } => tag(
            &format!("{prefix}.invalidTrackSpan"),
            vec![json!(id), super::interval_json(span)],
        ),
        TrackError::MissingPatchId => tag(&format!("{prefix}.missingPatchId"), vec![]),
        TrackError::DuplicatePatchId(id) => {
            tag(&format!("{prefix}.duplicatePatchId"), vec![json!(id)])
        }
        TrackError::PatchTrackMismatch { expected, actual } => tag(
            &format!("{prefix}.patchTrackMismatch"),
            vec![json!(expected), json!(actual)],
        ),
        TrackError::UnregisteredPatchId(id) => {
            tag(&format!("{prefix}.unregisteredPatchId"), vec![json!(id)])
        }
    }
}

pub fn workspace_error_json(error: &WorkspaceError) -> Value {
    let prefix = "NeumeCore.WorkspaceError";
    match error {
        WorkspaceError::InvalidTpqn(tpqn) => {
            tag(&format!("{prefix}.invalidTpqn"), vec![json!(tpqn)])
        }
        WorkspaceError::InvalidFrameRate(rate) => tag(
            &format!("{prefix}.invalidFrameRate"),
            vec![coord_json(rate)],
        ),
        WorkspaceError::InvalidTimeSigs => tag(&format!("{prefix}.invalidTimeSigs"), vec![]),
        WorkspaceError::GlobalIdReserved(id) => {
            tag(&format!("{prefix}.globalIdReserved"), vec![json!(id)])
        }
        WorkspaceError::TrackIdTaken(id) => tag(&format!("{prefix}.trackIdTaken"), vec![json!(id)]),
        WorkspaceError::TrackIdRetired(id) => {
            tag(&format!("{prefix}.trackIdRetired"), vec![json!(id)])
        }
        WorkspaceError::UnregisteredTrackId(id) => {
            tag(&format!("{prefix}.unregisteredTrackId"), vec![json!(id)])
        }
        WorkspaceError::TempoTrackInTracks(id) => {
            tag(&format!("{prefix}.tempoTrackInTracks"), vec![json!(id)])
        }
        WorkspaceError::InvalidGlobalTrack(expected, actual) => tag(
            &format!("{prefix}.invalidGlobalTrack"),
            vec![json!(expected), json!(actual)],
        ),
        WorkspaceError::InvalidTempoTrack(kind) => tag(
            &format!("{prefix}.invalidTempoTrack"),
            vec![track_kind_json(*kind)],
        ),
        WorkspaceError::DuplicateTrackKey(id) => {
            tag(&format!("{prefix}.duplicateTrackKey"), vec![json!(id)])
        }
        WorkspaceError::GlobalTrackImmutable(id) => {
            tag(&format!("{prefix}.globalTrackImmutable"), vec![json!(id)])
        }
        WorkspaceError::UnknownTrack(id) => tag(&format!("{prefix}.unknownTrack"), vec![json!(id)]),
        WorkspaceError::EmptyBatches => tag(&format!("{prefix}.emptyBatches"), vec![]),
        WorkspaceError::VersionConflict(expected, actual) => tag(
            &format!("{prefix}.versionConflict"),
            vec![json!(expected), json!(actual)],
        ),
        WorkspaceError::SpaceError(track_id, error) => tag(
            &format!("{prefix}.spaceError"),
            vec![json!(track_id), space_error_json(error)],
        ),
        WorkspaceError::TrackInvalid(track_id, error) => tag(
            &format!("{prefix}.trackInvalid"),
            vec![json!(track_id), track_error_json(error)],
        ),
        WorkspaceError::MissingFrameRate => tag(&format!("{prefix}.missingFrameRate"), vec![]),
        WorkspaceError::AnchorCoordMismatch(expected, actual) => tag(
            &format!("{prefix}.anchorCoordMismatch"),
            vec![coord_domain_json(*expected), coord_domain_json(*actual)],
        ),
        WorkspaceError::DuplicatePatchDiscard => {
            tag(&format!("{prefix}.duplicatePatchDiscard"), vec![])
        }
        WorkspaceError::UnknownPatch(track_id, patch_id) => tag(
            &format!("{prefix}.unknownPatch"),
            vec![json!(track_id), json!(patch_id)],
        ),
        WorkspaceError::AmbiguousPatch(track_id, patch_id) => tag(
            &format!("{prefix}.ambiguousPatch"),
            vec![json!(track_id), json!(patch_id)],
        ),
    }
}

pub fn history_error_json(error: &HistoryError<WorkspaceError>) -> Value {
    let prefix = "NeumeCore.HistoryError";
    match error {
        HistoryError::InvalidCheckpointInterval(value) => tag(
            &format!("{prefix}.invalidCheckpointInterval"),
            vec![json!(value)],
        ),
        HistoryError::InvalidMaxEdges(value) => {
            tag(&format!("{prefix}.invalidMaxEdges"), vec![json!(value)])
        }
        HistoryError::UnknownNode(node) => tag(&format!("{prefix}.unknownNode"), vec![json!(node)]),
        HistoryError::NothingToUndo => tag(&format!("{prefix}.nothingToUndo"), vec![]),
        HistoryError::NothingToRedo => tag(&format!("{prefix}.nothingToRedo"), vec![]),
        HistoryError::StalePin { pin, current } => tag(
            &format!("{prefix}.stalePin"),
            vec![json!(pin), json!(current)],
        ),
        HistoryError::ExecFailed(error) => tag(
            &format!("{prefix}.execFailed"),
            vec![workspace_error_json(error)],
        ),
        HistoryError::InvalidWindow {
            root_seq,
            cursor,
            seq,
        } => tag(
            &format!("{prefix}.invalidWindow"),
            vec![json!(root_seq), json!(cursor), json!(seq)],
        ),
        HistoryError::NonDenseWindow { root_seq, seq } => tag(
            &format!("{prefix}.nonDenseWindow"),
            vec![json!(root_seq), json!(seq)],
        ),
        HistoryError::DuplicateNodeId(node) => {
            tag(&format!("{prefix}.duplicateNodeId"), vec![json!(node)])
        }
        HistoryError::MissingRootCheckpoint(node) => tag(
            &format!("{prefix}.missingRootCheckpoint"),
            vec![json!(node)],
        ),
        HistoryError::InvalidRootRecord(node) => {
            tag(&format!("{prefix}.invalidRootRecord"), vec![json!(node)])
        }
        HistoryError::InvalidParent { node, parent } => tag(
            &format!("{prefix}.invalidParent"),
            vec![json!(node), json!(parent)],
        ),
        HistoryError::MissingEdgeRecord(node) => {
            tag(&format!("{prefix}.missingEdgeRecord"), vec![json!(node)])
        }
        HistoryError::MaterializeFailed(node) => {
            tag(&format!("{prefix}.materializeFailed"), vec![json!(node)])
        }
    }
}

pub fn anchor_error_json(error: &AnchorError) -> Value {
    let prefix = "NeumeCore.Generic.Anchor.Error";
    match error {
        AnchorError::MissingInterpreter(key) => {
            tag(&format!("{prefix}.missingInterpreter"), vec![json!(key)])
        }
        AnchorError::DuplicateInterpreter(key, version) => tag(
            &format!("{prefix}.duplicateInterpreter"),
            vec![json!(key), json!(version)],
        ),
        AnchorError::UnsupportedVersion(key, version) => tag(
            &format!("{prefix}.unsupportedVersion"),
            vec![json!(key), json!(version)],
        ),
        AnchorError::InvalidCapture(key, version, detail) => tag(
            &format!("{prefix}.invalidCapture"),
            vec![json!(key), json!(version), json!(detail)],
        ),
    }
}

pub fn lifecycle_error_json(error: &LifecycleError) -> Value {
    let prefix = "NeumeCore.PinLifecycle.LifecycleError";
    match error {
        LifecycleError::UnknownChannel(channel) => tag(
            &format!("{prefix}.unknownChannel"),
            vec![pin_channel_json(channel)],
        ),
        LifecycleError::DuplicateChannel(channel) => tag(
            &format!("{prefix}.duplicateChannel"),
            vec![pin_channel_json(channel)],
        ),
        LifecycleError::UnsupportedPayload => tag(&format!("{prefix}.unsupportedPayload"), vec![]),
        LifecycleError::UnknownBaseSchema(schema) => tag(
            &format!("{prefix}.unknownBaseSchema"),
            vec![base_schema_json(schema)],
        ),
        LifecycleError::DescriptorMismatch(schema) => tag(
            &format!("{prefix}.descriptorMismatch"),
            vec![payload_schema_json(schema)],
        ),
        LifecycleError::UnknownNote(id) => tag(&format!("{prefix}.unknownNote"), vec![json!(id)]),
        LifecycleError::UnknownTrack(id) => tag(&format!("{prefix}.unknownTrack"), vec![json!(id)]),
        LifecycleError::ChannelPayloadMismatch(channel, schema) => tag(
            &format!("{prefix}.channelPayloadMismatch"),
            vec![pin_channel_json(channel), payload_schema_json(schema)],
        ),
        LifecycleError::OutputExtractionRequired => {
            tag(&format!("{prefix}.outputExtractionRequired"), vec![])
        }
        LifecycleError::MissingPhonologyDigest(track_id) => tag(
            &format!("{prefix}.missingPhonologyDigest"),
            vec![json!(track_id)],
        ),
        LifecycleError::PitchOffsetOutOfRange {
            note_id,
            offset,
            span,
        } => tag(
            &format!("{prefix}.pitchOffsetOutOfRange"),
            vec![json!(note_id), integer_json(offset), integer_json(span)],
        ),
        LifecycleError::SegmentRefMismatch { note_id, reference } => tag(
            &format!("{prefix}.segmentRefMismatch"),
            vec![json!(note_id), segment_ref_json(reference)],
        ),
        LifecycleError::PhonemeIndexOutOfRange { index, len } => tag(
            &format!("{prefix}.phonemeIndexOutOfRange"),
            vec![json!(index), json!(len)],
        ),
        LifecycleError::InvalidDurationValue(duration) => tag(
            &format!("{prefix}.invalidDurationValue"),
            vec![integer_json(duration)],
        ),
        LifecycleError::BaseChanged => tag(&format!("{prefix}.baseChanged"), vec![]),
        LifecycleError::IdentityUnavailable => {
            tag(&format!("{prefix}.identityUnavailable"), vec![])
        }
        LifecycleError::OutputBoundaryViolation(old, new) => tag(
            &format!("{prefix}.outputBoundaryViolation"),
            vec![payload_schema_json(old), payload_schema_json(new)],
        ),
        LifecycleError::PatchNotAlive(id) => {
            tag(&format!("{prefix}.patchNotAlive"), vec![json!(id)])
        }
        LifecycleError::AmbiguousOutputPins(channel, note_id) => tag(
            &format!("{prefix}.ambiguousOutputPins"),
            vec![pin_channel_json(channel), json!(note_id)],
        ),
        LifecycleError::MissingPinSemantics => {
            tag(&format!("{prefix}.missingPinSemantics"), vec![])
        }
        LifecycleError::PinBaseSchemaMismatch(expected, actual) => tag(
            &format!("{prefix}.pinBaseSchemaMismatch"),
            vec![base_schema_json(expected), base_schema_json(actual)],
        ),
        LifecycleError::StalePin { expected, current } => tag(
            &format!("{prefix}.stalePin"),
            vec![json!(expected), json!(current)],
        ),
        LifecycleError::CommitFailed(error) => tag(
            &format!("{prefix}.commitFailed"),
            vec![history_error_json(error)],
        ),
        LifecycleError::WrongTrack { expected, actual } => tag(
            &format!("{prefix}.wrongTrack"),
            vec![json!(expected), json!(actual)],
        ),
        LifecycleError::StaticTransportFailed(reason) => tag(
            &format!("{prefix}.staticTransportFailed"),
            vec![dead_reason_json(reason)],
        ),
        LifecycleError::ModelProbeFailed(reason) => {
            tag(&format!("{prefix}.modelProbeFailed"), vec![json!(reason)])
        }
        LifecycleError::AnchorFailed(error) => tag(
            &format!("{prefix}.anchorFailed"),
            vec![anchor_error_json(error)],
        ),
    }
}

pub fn projection_failure_json(error: &ProjectionFailure) -> Value {
    let prefix = "NeumeCore.PinLifecycle.ProjectionFailure";
    match error {
        ProjectionFailure::Invalid(reason) => tag(
            &format!("{prefix}.invalid"),
            vec![lifecycle_error_json(reason)],
        ),
        ProjectionFailure::Unsupported(schema) => tag(
            &format!("{prefix}.unsupported"),
            vec![payload_schema_json(schema)],
        ),
        ProjectionFailure::MissingStart(segment) => tag(
            &format!("{prefix}.missingStart"),
            vec![segment_ref_json(segment)],
        ),
        ProjectionFailure::Uncovered(tick) => {
            tag(&format!("{prefix}.uncovered"), vec![coord_json(tick)])
        }
        ProjectionFailure::Collapsed(segment) => tag(
            &format!("{prefix}.collapsed"),
            vec![segment_ref_json(segment)],
        ),
    }
}

pub fn support_evidence_json(evidence: &SupportEvidence) -> Value {
    let prefix = "NeumeCore.Generic.PinBinding.Evidence";
    match evidence {
        Evidence::Missing { original } => tag(&format!("{prefix}.missing"), vec![json!(original)]),
        Evidence::Ambiguous {
            first,
            second,
            rest,
        } => tag(
            &format!("{prefix}.ambiguous"),
            vec![json!(first), json!(second), json!(rest)],
        ),
        Evidence::Changed {
            position,
            expected,
            observed,
        } => tag(
            &format!("{prefix}.changed"),
            vec![json!(position), json!(expected), json!(observed)],
        ),
        Evidence::Rejected { position, reason } => tag(
            &format!("{prefix}.rejected"),
            vec![json!(position), lifecycle_error_json(reason)],
        ),
        Evidence::Matched {
            original,
            position,
            expected,
            observed,
        } => tag(
            &format!("{prefix}.matched"),
            vec![
                json!(original),
                json!(position),
                json!(expected),
                json!(observed),
            ],
        ),
    }
}

fn check_stage_json(stage: CheckStage) -> Value {
    let name = match stage {
        CheckStage::Static => "static",
        CheckStage::Pin => "pin",
        CheckStage::Model => "model",
        CheckStage::Probe => "probe",
    };
    tag(&format!("NeumeCore.PinLifecycle.CheckStage.{name}"), vec![])
}

pub fn check_issue_json(issue: &CheckIssue) -> Value {
    json!({
        "stage": check_stage_json(issue.stage),
        "trackId": issue.track_id,
        "patchId": issue.patch_id,
        "noteId": issue.note_id,
        "channel": issue.channel.as_ref().map(pin_channel_json),
        "reason": lifecycle_error_json(&issue.reason),
    })
}

pub fn check_issues_json(issues: &[CheckIssue]) -> Value {
    Value::Array(issues.iter().map(check_issue_json).collect())
}

pub fn check_outcome_json(outcome: &CheckOutcome) -> Value {
    match outcome {
        CheckOutcome::Passed(pins) => tag(
            "NeumeCore.PinLifecycle.CheckOutcome.passed",
            vec![lowered_pins_json(pins)],
        ),
        CheckOutcome::Failed(issues) => tag(
            "NeumeCore.PinLifecycle.CheckOutcome.failed",
            vec![check_issues_json(issues)],
        ),
    }
}

pub fn probe_input(value: &Value) -> Result<ProbeInput, String> {
    let fields = object(value)?;
    Ok(ProbeInput {
        model_errors: id_list(required(fields, "modelErrors")?)?,
    })
}

pub fn repatch_plan_json(plan: &RepatchPlan) -> Value {
    json!({
        "discards": plan.discards,
        "attaches": plan.attaches.iter().map(patch_json).collect::<Vec<_>>(),
        "results": plan.results.iter().map(|result| {
            let status = match &result.status {
                RepatchItemStatus::Repatched(redirected) => tag(
                    "NeumeCore.PinLifecycle.RepatchItemStatus.repatched",
                    vec![bool_json(*redirected)],
                ),
                RepatchItemStatus::Degraded(reason) => tag(
                    "NeumeCore.PinLifecycle.RepatchItemStatus.degraded",
                    vec![lifecycle_error_json(reason)],
                ),
            };
            json!({"patchId": result.patch_id, "status": status})
        }).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lowered_pins_buckets_and_new_error_variants_round_trip() {
        let pins_json = json!({
            "buckets": [["detune_curve", [["n1", tag(
                "NeumeCore.PinLifecycle.LoweredPayload.valuePoints",
                vec![json!("detune_curve"), json!([[10, 2]])],
            )]]]]
        });
        let pins = lowered_pins(&pins_json).expect("decode LoweredPins");
        assert_eq!(lowered_pins_json(&pins), pins_json);
        assert_eq!(pins.for_channel("detune_curve").len(), 1);

        let error_json = tag(
            "NeumeCore.PinLifecycle.LifecycleError.unknownChannel",
            vec![json!("unknown_curve")],
        );
        assert_eq!(
            lifecycle_error_json(&LifecycleError::UnknownChannel("unknown_curve".to_owned())),
            error_json
        );
        assert_eq!(
            lifecycle_error_json(&LifecycleError::UnsupportedPayload),
            tag(
                "NeumeCore.PinLifecycle.LifecycleError.unsupportedPayload",
                vec![]
            )
        );
        assert_eq!(
            payload_schema_json("custom_schema"),
            Value::String("custom_schema".to_owned())
        );
        assert_eq!(
            pin_channel(&json!("unknown_curve")),
            Ok("unknown_curve".to_owned())
        );
    }
}
