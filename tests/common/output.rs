//! Output 向量专用编解码与 Lean `repr` 摘要。

use num_traits::One;
use parhelion::{
    output::*,
    pin_lifecycle::{AnchorError, OutputBase, OutputPin, PacketValues, SegmentShape},
    temporal::coord::Coord,
};
use serde_json::{Value, json};

use super::svs::*;
use super::{
    arguments, array, big_int, coord_json, coord_value, object, required, string, tag, tagged,
    tagged_arguments, version,
};

pub fn output_segment(value: &Value) -> Result<OutputSegment, String> {
    let fields = object(value)?;
    Ok(OutputSegment {
        note_id: optional_string(required(fields, "noteId")?)?,
        language: string(required(fields, "language")?)?,
        symbol: string(required(fields, "symbol")?)?,
        start_frame: version(required(fields, "startFrame")?)?,
        end_frame: version(required(fields, "endFrame")?)?,
    })
}

pub fn output_segment_json(segment: &OutputSegment) -> Value {
    json!({
        "noteId": segment.note_id,
        "language": segment.language,
        "symbol": segment.symbol,
        "startFrame": segment.start_frame,
        "endFrame": segment.end_frame,
    })
}

pub fn output_projection(value: &Value) -> Result<OutputProjection, String> {
    let fields = object(value)?;
    Ok(OutputProjection {
        base: output_base(required(fields, "base")?)?,
        values: packet_values(required(fields, "values")?)?,
        segments: array(required(fields, "segments")?)?
            .iter()
            .map(segment_shape)
            .collect::<Result<Vec<_>, _>>()?,
        start_frame: version(required(fields, "startFrame")?)?,
        end_frame: version(required(fields, "endFrame")?)?,
        indices: array(required(fields, "indices")?)?
            .iter()
            .map(version)
            .collect::<Result<Vec<_>, _>>()?,
        frame_rate: coord_value(required(fields, "frameRate")?)?,
    })
}

pub fn output_projection_json(projection: &OutputProjection) -> Value {
    json!({
        "base": output_base_json(&projection.base),
        "values": packet_values_json(&projection.values),
        "segments": projection.segments.iter().map(segment_shape_json).collect::<Vec<_>>(),
        "startFrame": projection.start_frame,
        "endFrame": projection.end_frame,
        "indices": projection.indices,
        "frameRate": coord_json(&projection.frame_rate),
    })
}

pub fn output_conflict_json(reason: &OutputConflictReason) -> Value {
    let prefix = "NeumeCore.Output.OutputConflictReason";
    match reason {
        OutputConflictReason::UpstreamOutputConflict => {
            tag(&format!("{prefix}.upstreamOutputConflict"), vec![])
        }
        OutputConflictReason::OutputRegionUnavailable(note) => tag(
            &format!("{prefix}.outputRegionUnavailable"),
            vec![json!(note)],
        ),
        OutputConflictReason::BaseChanged => tag(&format!("{prefix}.baseChanged"), vec![]),
        OutputConflictReason::InvalidDurationBudget => {
            tag(&format!("{prefix}.invalidDurationBudget"), vec![])
        }
        OutputConflictReason::InvalidOutputPitchPoints => {
            tag(&format!("{prefix}.invalidOutputPitchPoints"), vec![])
        }
        OutputConflictReason::InvalidOutputValues => {
            tag(&format!("{prefix}.invalidOutputValues"), vec![])
        }
        OutputConflictReason::UnknownChannel(channel) => tag(
            &format!("{prefix}.unknownChannel"),
            vec![output_channel_json(channel)],
        ),
        OutputConflictReason::ModelFailed(reason) => {
            tag(&format!("{prefix}.modelFailed"), vec![json!(reason)])
        }
        OutputConflictReason::AnchorResolutionFailed(reason) => tag(
            &format!("{prefix}.anchorResolutionFailed"),
            vec![anchor_error_json(reason)],
        ),
    }
}

pub fn output_entry_kind_json(kind: OutputEntryKind) -> Value {
    tag(
        match kind {
            OutputEntryKind::Conflict => "NeumeCore.Output.OutputEntryKind.conflict",
            OutputEntryKind::Model => "NeumeCore.Output.OutputEntryKind.model",
        },
        vec![],
    )
}

pub fn output_entry_json(entry: &OutputEntry) -> Value {
    json!({
        "kind": output_entry_kind_json(entry.kind),
        "channel": output_channel_json(&entry.channel),
        "patchId": entry.patch_id,
        "noteId": entry.note_id,
        "reason": output_conflict_json(&entry.reason),
    })
}

pub fn projection_table_json(table: &ProjectionTable) -> Value {
    Value::Array(
        table
            .iter()
            .map(|(note_id, result)| {
                let result = match result {
                    Ok(projection) => json!({"ok": output_projection_json(projection)}),
                    Err(reason) => json!({"error": output_conflict_json(reason)}),
                };
                json!([note_id, result])
            })
            .collect(),
    )
}

pub fn output_packet(value: &Value) -> Result<OutputPacket, String> {
    let fields = object(value)?;
    let projections = array(required(fields, "projections")?)?
        .iter()
        .map(|entry| {
            let [channel, table] = arguments(entry)?;
            let table = array(table)?
                .iter()
                .map(|entry| {
                    let [note_id, result] = arguments(entry)?;
                    let fields = object(result)?;
                    let result = if let Some(value) = fields.get("ok") {
                        Ok(output_projection(value)?)
                    } else if let Some(error) = fields.get("error") {
                        Err(output_conflict(error)?)
                    } else {
                        return Err("projection result must be ok/error".to_owned());
                    };
                    Ok((string(note_id)?, result))
                })
                .collect::<Result<Vec<_>, String>>()?;
            Ok((output_channel(channel)?, table))
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(OutputPacket {
        channel: output_channel(required(fields, "channel")?)?,
        values: packet_values(required(fields, "values")?)?,
        segments: array(required(fields, "segments")?)?
            .iter()
            .map(output_segment)
            .collect::<Result<Vec<_>, _>>()?,
        entries: array(required(fields, "entries")?)?
            .iter()
            .map(output_entry)
            .collect::<Result<Vec<_>, _>>()?,
        projections,
        frame_rate: coord_value(required(fields, "frameRate")?)?,
        frame_offset: big_int(required(fields, "frameOffset")?)?,
        available: bool_value(required(fields, "available")?)?,
    })
}

pub fn output_packet_json(packet: &OutputPacket) -> Value {
    json!({
        "channel": output_channel_json(&packet.channel),
        "values": packet_values_json(&packet.values),
        "segments": packet.segments.iter().map(output_segment_json).collect::<Vec<_>>(),
        "entries": packet.entries.iter().map(output_entry_json).collect::<Vec<_>>(),
        "projections": packet.projections.iter().map(|(channel, table)| {
            json!([output_channel_json(channel), projection_table_json(table)])
        }).collect::<Vec<_>>(),
        "frameRate": coord_json(&packet.frame_rate),
        "frameOffset": integer_json(&packet.frame_offset),
        "available": bool_json(packet.available),
    })
}

pub fn output_entry(value: &Value) -> Result<OutputEntry, String> {
    let fields = object(value)?;
    Ok(OutputEntry {
        kind: match tagged(required(fields, "kind")?)? {
            ("NeumeCore.Output.OutputEntryKind.conflict", []) => OutputEntryKind::Conflict,
            ("NeumeCore.Output.OutputEntryKind.model", []) => OutputEntryKind::Model,
            (name, _) => return Err(format!("unknown OutputEntryKind constructor: `{name}`")),
        },
        channel: output_channel(required(fields, "channel")?)?,
        patch_id: optional_string(required(fields, "patchId")?)?,
        note_id: optional_string(required(fields, "noteId")?)?,
        reason: output_conflict(required(fields, "reason")?)?,
    })
}

pub fn output_conflict(value: &Value) -> Result<OutputConflictReason, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.Output.OutputConflictReason.upstreamOutputConflict" => {
            let [] = tagged_arguments(value, name)?;
            Ok(OutputConflictReason::UpstreamOutputConflict)
        }
        "NeumeCore.Output.OutputConflictReason.outputRegionUnavailable" => {
            let [note] = tagged_arguments(value, name)?;
            Ok(OutputConflictReason::OutputRegionUnavailable(string(note)?))
        }
        "NeumeCore.Output.OutputConflictReason.baseChanged" => {
            let [] = tagged_arguments(value, name)?;
            Ok(OutputConflictReason::BaseChanged)
        }
        "NeumeCore.Output.OutputConflictReason.invalidDurationBudget" => {
            let [] = tagged_arguments(value, name)?;
            Ok(OutputConflictReason::InvalidDurationBudget)
        }
        "NeumeCore.Output.OutputConflictReason.invalidOutputPitchPoints" => {
            let [] = tagged_arguments(value, name)?;
            Ok(OutputConflictReason::InvalidOutputPitchPoints)
        }
        "NeumeCore.Output.OutputConflictReason.invalidOutputValues" => {
            let [] = tagged_arguments(value, name)?;
            Ok(OutputConflictReason::InvalidOutputValues)
        }
        "NeumeCore.Output.OutputConflictReason.unknownChannel" => {
            let [channel] = tagged_arguments(value, name)?;
            Ok(OutputConflictReason::UnknownChannel(output_channel(
                channel,
            )?))
        }
        "NeumeCore.Output.OutputConflictReason.modelFailed" => {
            let [reason] = tagged_arguments(value, name)?;
            Ok(OutputConflictReason::ModelFailed(string(reason)?))
        }
        "NeumeCore.Output.OutputConflictReason.anchorResolutionFailed" => {
            let [reason] = tagged_arguments(value, name)?;
            Ok(OutputConflictReason::AnchorResolutionFailed(anchor_error(
                reason,
            )?))
        }
        _ => Err(format!(
            "unknown OutputConflictReason constructor: `{name}`"
        )),
    }
}

fn anchor_error(value: &Value) -> Result<AnchorError, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.Generic.Anchor.Error.missingInterpreter" => {
            let [key] = tagged_arguments(value, name)?;
            Ok(AnchorError::MissingInterpreter(string(key)?))
        }
        "NeumeCore.Generic.Anchor.Error.duplicateInterpreter" => {
            let [key, version_value] = tagged_arguments(value, name)?;
            Ok(AnchorError::DuplicateInterpreter(
                string(key)?,
                version(version_value)?,
            ))
        }
        "NeumeCore.Generic.Anchor.Error.unsupportedVersion" => {
            let [key, version_value] = tagged_arguments(value, name)?;
            Ok(AnchorError::UnsupportedVersion(
                string(key)?,
                version(version_value)?,
            ))
        }
        "NeumeCore.Generic.Anchor.Error.invalidCapture" => {
            let [key, version_value, detail] = tagged_arguments(value, name)?;
            Ok(AnchorError::InvalidCapture(
                string(key)?,
                version(version_value)?,
                string(detail)?,
            ))
        }
        _ => Err(format!("unknown Anchor Error constructor: `{name}`")),
    }
}

pub fn output_pin(value: &Value) -> Result<OutputPin, String> {
    let fields = object(value)?;
    Ok(OutputPin {
        patch_id: optional_string(required(fields, "patchId")?)?,
        channel: output_channel(required(fields, "channel")?)?,
        base_digest: string(required(fields, "baseDigest")?)?,
        payload: output_payload(required(fields, "payload")?)?,
        feature: output_feature(required(fields, "feature")?)?,
        anchor_version: version(required(fields, "anchorVersion")?)?,
    })
}

pub fn output_pin_json(pin: &OutputPin) -> Value {
    json!({
        "patchId": pin.patch_id,
        "channel": output_channel_json(&pin.channel),
        "baseDigest": pin.base_digest,
        "payload": output_payload_json(&pin.payload),
        "feature": output_feature_json(&pin.feature),
        "anchorVersion": pin.anchor_version,
    })
}

pub fn output_pins(value: &Value) -> Result<Vec<(String, OutputPin)>, String> {
    array(value)?
        .iter()
        .map(|entry| {
            let [note, pin] = arguments(entry)?;
            Ok((string(note)?, output_pin(pin)?))
        })
        .collect()
}

pub fn channel_pin_ref(value: &Value) -> Result<ChannelPinRef, String> {
    let fields = object(value)?;
    Ok(ChannelPinRef {
        note_id: string(required(fields, "noteId")?)?,
        schema: payload_schema(required(fields, "schema")?)?,
    })
}

pub fn channel_pin_ref_json(pin: &ChannelPinRef) -> Value {
    json!({"noteId": pin.note_id, "schema": payload_schema_json(&pin.schema)})
}

pub fn channel_pin_refs(value: &Value) -> Result<Vec<ChannelPinRef>, String> {
    array(value)?.iter().map(channel_pin_ref).collect()
}

pub fn slot_patch(value: &Value) -> Result<SlotPatch, String> {
    let fields = object(value)?;
    Ok(SlotPatch {
        id: string(required(fields, "id")?)?,
        note_id: string(required(fields, "noteId")?)?,
        channel: output_channel(required(fields, "channel")?)?,
        schema: payload_schema(required(fields, "schema")?)?,
        base_digest: string(required(fields, "baseDigest")?)?,
        payload: match required(fields, "payload")? {
            Value::Null => None,
            value => Some(output_payload(value)?),
        },
        feature: output_feature(required(fields, "feature")?)?,
        anchor_version: version(required(fields, "anchorVersion")?)?,
    })
}

pub fn slot_patch_json(patch: &SlotPatch) -> Value {
    json!({
        "id": patch.id,
        "noteId": patch.note_id,
        "channel": output_channel_json(&patch.channel),
        "schema": payload_schema_json(&patch.schema),
        "baseDigest": patch.base_digest,
        "payload": patch.payload.as_ref().map(output_payload_json),
        "feature": output_feature_json(&patch.feature),
        "anchorVersion": patch.anchor_version,
    })
}

pub fn slot_patches(value: &Value) -> Result<Vec<SlotPatch>, String> {
    array(value)?.iter().map(slot_patch).collect()
}

pub fn slot_patches_json(patches: &[SlotPatch]) -> Value {
    Value::Array(patches.iter().map(slot_patch_json).collect())
}

pub fn extracted_output(value: &Value) -> Result<ExtractedOutput, String> {
    let fields = object(value)?;
    Ok(ExtractedOutput {
        regions: array(required(fields, "regions")?)?
            .iter()
            .map(|entry| {
                let [key, region] = arguments(entry)?;
                let [note, channel] = arguments(key)?;
                let fields = object(region)?;
                Ok((
                    (string(note)?, output_channel(channel)?),
                    ExtractedRegion {
                        projection: output_projection(required(fields, "projection")?)?,
                        blocked: bool_value(required(fields, "blocked")?)?,
                    },
                ))
            })
            .collect::<Result<Vec<_>, String>>()?,
        entries: array(required(fields, "entries")?)?
            .iter()
            .map(output_entry)
            .collect::<Result<Vec<_>, _>>()?,
    })
}

pub fn extracted_output_json(extracted: &ExtractedOutput) -> Value {
    json!({
        "regions": extracted.regions.iter().map(|((note, channel), region)| {
            json!([[note, output_channel_json(channel)], {
                "projection": output_projection_json(&region.projection),
                "blocked": bool_json(region.blocked),
            }])
        }).collect::<Vec<_>>(),
        "entries": extracted.entries.iter().map(output_entry_json).collect::<Vec<_>>(),
    })
}

pub fn output_editor_error_json(error: &OutputEditorError) -> Value {
    let prefix = "NeumeCore.Output.OutputEditorError";
    match error {
        OutputEditorError::UpstreamOutputConflict => {
            tag(&format!("{prefix}.upstreamOutputConflict"), vec![])
        }
        OutputEditorError::OutputRegionUnavailable(note, channel) => tag(
            &format!("{prefix}.outputRegionUnavailable"),
            vec![json!(note), output_channel_json(channel)],
        ),
        OutputEditorError::OutputContextChanged => {
            tag(&format!("{prefix}.outputContextChanged"), vec![])
        }
        OutputEditorError::OrdinaryPinRequiresExplicitRemoval => tag(
            &format!("{prefix}.ordinaryPinRequiresExplicitRemoval"),
            vec![],
        ),
        OutputEditorError::OutputPinNotFound(id) => {
            tag(&format!("{prefix}.outputPinNotFound"), vec![json!(id)])
        }
        OutputEditorError::InvalidPayload(reason) => tag(
            &format!("{prefix}.invalidPayload"),
            vec![output_conflict_json(reason)],
        ),
        OutputEditorError::InvalidFeature => tag(&format!("{prefix}.invalidFeature"), vec![]),
    }
}

pub fn output_repatch_status_json(status: &OutputRepatchStatus) -> Value {
    match status {
        OutputRepatchStatus::Repatched => {
            tag("NeumeCore.Output.OutputRepatchStatus.repatched", vec![])
        }
        OutputRepatchStatus::Degraded(reason) => tag(
            "NeumeCore.Output.OutputRepatchStatus.degraded",
            vec![output_editor_error_json(reason)],
        ),
    }
}

fn quoted(value: &str) -> String {
    format!("\"{}\"", value.escape_default())
}

fn coord_repr(value: &Coord) -> String {
    if value.denom().is_one() {
        value.numer().to_string()
    } else {
        format!("({} : Rat)/{}", value.numer(), value.denom())
    }
}

fn shape_repr(shape: &SegmentShape) -> String {
    format!(
        "{{ language := {}, phoneme := {}, startOffset := {}, endOffset := {} }}",
        quoted(&shape.language),
        quoted(&shape.phoneme),
        shape.start_offset,
        shape.end_offset,
    )
}

/// 与 Checks 的 `toString (repr base)` 布局逐字节一致。
pub fn test_digest(base: &OutputBase) -> String {
    let channel = quoted(&base.channel);
    let segments = base
        .segments
        .iter()
        .map(shape_repr)
        .collect::<Vec<_>>()
        .join(",\n               ");
    let values = match &base.values {
        PacketValues::Duration(values) => format!(
            "NeumeCore.Output.PacketValues.duration [{}]",
            values
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        PacketValues::Pitch(values) => {
            let rendered = values.iter().map(coord_repr).collect::<Vec<_>>();
            let inline = format!(
                "NeumeCore.Output.PacketValues.pitch [{}]",
                rendered.join(", ")
            );
            if values.iter().all(|value| value.denom().is_one()) {
                inline
            } else {
                format!(
                    "NeumeCore.Output.PacketValues.pitch\n              [{}]",
                    rendered.join(",\n               ")
                )
            }
        }
    };
    format!(
        "{{ channel := {channel},\n  startFrame := {},\n  endFrame := {},\n  frameRate := {},\n  segments := [{}],\n  values := {} }}",
        base.start_frame,
        base.end_frame,
        coord_repr(&base.frame_rate),
        segments,
        values,
    )
}
