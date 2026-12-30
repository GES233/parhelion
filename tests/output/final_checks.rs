//! Output 最终断言：返回 Checks 表达式的实际值，不读取录制 result/expect。

use num_bigint::BigInt;
use parhelion::{
    output::*,
    pin_lifecycle::{
        AnchorError, OutputPayload, OutputPin, PacketValues, PinPayload, SvsExtras, lower,
        resolve_pins, track_notes,
    },
    temporal::coord::Coord,
};
use serde_json::{Value, json};

use crate::common::{
    output::*,
    svs::{bool_json, command, history, integer_json, packet_values_json, payload_schema_json},
};

fn ok(value: &Value) -> Result<&Value, String> {
    value
        .get("ok")
        .ok_or_else(|| format!("expected successful actual result, got {value}"))
}

fn conflict_failed(value: &Value, expected: OutputConflictReason) -> bool {
    value.get("error") == Some(&output_conflict_json(&expected))
}

fn editor_failed(value: &Value, expected: OutputEditorError) -> bool {
    value.get("error") == Some(&output_editor_error_json(&expected))
}

fn projection_ok(value: &Value) -> Result<OutputProjection, String> {
    output_projection(ok(value)?)
}

fn packet_ok(value: &Value) -> Result<OutputPacket, String> {
    output_packet(ok(value)?)
}

fn coord(value: i64) -> Coord {
    Coord::from_integer(BigInt::from(value))
}

fn pitch_packet() -> OutputPacket {
    OutputPacket {
        channel: output_channel::PITCH.to_owned(),
        values: PacketValues::Pitch(vec![coord(60); 16]),
        segments: vec![
            crate::segment("n1", "l", 0, 4),
            crate::segment("n1", "a", 4, 12),
            crate::segment("n2", "i", 12, 16),
        ],
        entries: Vec::new(),
        projections: Vec::new(),
        frame_rate: coord(100),
        frame_offset: BigInt::from(10),
        available: true,
    }
}

fn pitch_projection() -> Result<OutputProjection, String> {
    project(&pitch_packet(), "n1").map_err(|error| format!("pitch projection failed: {error:?}"))
}

fn duration_projection() -> Result<OutputProjection, String> {
    project(&crate::duration_packet(), "n1")
        .map_err(|error| format!("duration projection failed: {error:?}"))
}

fn has_projection(packet: &OutputPacket, channel: &str) -> bool {
    packet
        .projections
        .iter()
        .any(|(candidate, _)| candidate == channel)
}

fn projection_len(packet: &OutputPacket, channel: &str) -> Option<usize> {
    packet
        .projections
        .iter()
        .find(|(candidate, _)| candidate == channel)
        .map(|(_, table)| table.len())
}

fn merge_default(packet: &OutputPacket, pins: &[(String, OutputPin)]) -> OutputPacket {
    merge(&test_digest, packet, pins, &RenderContext::default())
}

fn model_pin_from_patch(patch: &parhelion::pin_lifecycle::SvsPatch) -> Result<OutputPin, String> {
    let PinPayload::ModelOutputV1 {
        channel,
        payload,
        feature,
    } = &patch.payload
    else {
        return Err("expected modelOutput patch".to_owned());
    };
    Ok(OutputPin {
        patch_id: patch.id.clone(),
        channel: channel.clone(),
        base_digest: patch.base_digest.clone(),
        payload: payload.clone(),
        feature: feature.clone(),
        anchor_version: patch.anchor_version,
    })
}

fn lowered_output(track: &parhelion::pin_lifecycle::SvsTrack) -> Result<OutputPin, String> {
    let resolved = resolve_pins("lead", &track.patches, &SvsExtras::default())
        .map_err(|issue| format!("resolve failed: {issue:?}"))?;
    let lowered = lower(&resolved, &track_notes(track))
        .map_err(|error| format!("lower failed: {error:?}"))?;
    let pitch_bucket = lowered.pitch();
    let Some((_, parhelion::pin_lifecycle::LoweredPayload::ModelOutput(pin))) =
        pitch_bucket.iter().find(|(note, _)| note == "n1")
    else {
        return Err("missing lowered model output".to_owned());
    };
    Ok((**pin).clone())
}

fn input_packet(vector: &Value, step: usize, argument: usize) -> Result<OutputPacket, String> {
    output_packet(&vector["steps"][step]["args"][argument])
}

fn output_values_json(values: &PacketValues) -> Value {
    packet_values_json(values)
}

fn output_entries_json(entries: &[OutputEntry]) -> Value {
    Value::Array(entries.iter().map(output_entry_json).collect())
}

pub fn evaluate(vector: &Value, steps: &[Value]) -> Result<Value, String> {
    let id = vector
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| "trace is missing id".to_owned())?;
    match id {
        "D05a" => Ok(steps[0].clone()),
        "D05b" => {
            let projection = projection_ok(&steps[0])?;
            Ok(json!([
                projection.start_frame,
                projection.end_frame,
                projection.indices,
                output_values_json(&projection.values),
            ]))
        }
        "D05c" => {
            let projection = projection_ok(&steps[0])?;
            Ok(json!([
                integer_json(&projection.base.start_frame),
                integer_json(&projection.base.end_frame),
                projection.start_frame,
                projection.end_frame,
                output_values_json(&projection.values),
            ]))
        }
        "D05d" => {
            let shifted = projection_ok(&steps[0])?.base;
            let neighbor = projection_ok(&steps[1])?.base;
            Ok(json!([
                bool_json(shifted != pitch_projection()?.base),
                bool_json(neighbor == duration_projection()?.base),
            ]))
        }
        "D05e" | "D05f" | "D05g" => Ok(Value::Array(steps.to_vec())),
        "D05h" => {
            let packet = output_packet(&steps[0])?;
            let boundaries = packet
                .segments
                .iter()
                .map(|segment| [segment.start_frame, segment.end_frame])
                .collect::<Vec<_>>();
            Ok(json!([output_values_json(&packet.values), boundaries]))
        }
        "D05i" => {
            let packet = output_packet(&steps[0])?;
            let input = input_packet(vector, 0, 0)?;
            let PacketValues::Pitch(frames) = &packet.values else {
                return Ok(json!([[], bool_json(false)]));
            };
            Ok(json!([
                frames
                    .iter()
                    .take(4)
                    .map(crate::common::coord_json)
                    .collect::<Vec<_>>(),
                bool_json(packet.segments == input.segments),
            ]))
        }
        "D05j" => {
            let packet = output_packet(&steps[1])?;
            Ok(json!([
                output_entries_json(&packet.entries),
                output_values_json(&packet.values),
            ]))
        }
        "D05k" => {
            let stale = output_packet(&steps[0])?;
            let dirty = output_packet(&steps[1])?;
            let input = input_packet(vector, 1, 1)?;
            let reasons = |packet: &OutputPacket| {
                packet
                    .entries
                    .iter()
                    .map(|entry| output_conflict_json(&entry.reason))
                    .collect::<Vec<_>>()
            };
            Ok(json!([
                reasons(&stale),
                reasons(&dirty),
                bool_json(dirty.values == input.values),
            ]))
        }
        "D05l" => {
            let packet = packet_ok(&steps[0])?;
            Ok(json!([
                output_entries_json(&packet.entries),
                packet
                    .segments
                    .iter()
                    .take(2)
                    .map(|segment| [segment.start_frame, segment.end_frame])
                    .collect::<Vec<_>>(),
                bool_json(has_projection(&packet, output_channel::DURATION)),
                bool_json(has_projection(&packet, output_channel::PITCH)),
            ]))
        }
        "D05m" => {
            let packet = packet_ok(&steps[0])?;
            Ok(json!([
                bool_json(packet.available),
                projection_len(&packet, output_channel::PITCH)
                    .map_or(Value::Null, |value| json!(value)),
                bool_json(has_projection(&packet, output_channel::DURATION)),
                packet
                    .entries
                    .iter()
                    .map(|entry| json!([
                        output_entry_kind_json(entry.kind),
                        output_conflict_json(&entry.reason),
                    ]))
                    .collect::<Vec<_>>(),
            ]))
        }
        "D05n" => {
            let extracted = extracted_output(&steps[0])?;
            Ok(json!([steps[2].clone(), extracted.entries.len()]))
        }
        "D05o" => match ok(&steps[3]) {
            Ok(value) => {
                let patches = slot_patches(value)?;
                Ok(json!({
                    "ok": patches.iter().map(|patch| {
                        json!([patch.id, payload_schema_json(&patch.schema)])
                    }).collect::<Vec<_>>()
                }))
            }
            Err(_) => Ok(steps[3].clone()),
        },
        "D05p" | "D05q" => Ok(steps[0].clone()),
        "D05r" => match ok(&steps[0]) {
            Ok(value) => {
                let [patches, status] = crate::common::arguments(value)?;
                let patches = slot_patches(patches)?;
                let expected_digest = test_digest(&duration_projection()?.base);
                Ok(json!({
                    "ok": [
                        patches.iter().map(|patch| json!([
                            patch.id,
                            bool_json(patch.base_digest == expected_digest),
                        ])).collect::<Vec<_>>(),
                        status,
                    ]
                }))
            }
            Err(_) => Ok(steps[0].clone()),
        },
        "D05s" => Ok(steps[0].clone()),
        "D05t" => {
            let [output, ordinary] = crate::common::arguments(&steps[0])?;
            let output = crate::common::array(output)?
                .iter()
                .map(channel_pin_ref)
                .collect::<Result<Vec<_>, _>>()?;
            let ordinary = crate::common::array(ordinary)?
                .iter()
                .map(channel_pin_ref)
                .collect::<Result<Vec<_>, _>>()?;
            Ok(json!([
                steps[1].clone(),
                steps[2].clone(),
                output.iter().map(|pin| &pin.note_id).collect::<Vec<_>>(),
                ordinary.iter().map(|pin| &pin.note_id).collect::<Vec<_>>(),
            ]))
        }
        "D05aj" => {
            let matched = |value: &Value| {
                ok(value)
                    .map(|value| {
                        value.get("$tag").and_then(Value::as_str)
                            == Some("NeumeCore.Generic.PinBinding.Evidence.matched")
                    })
                    .unwrap_or(false)
            };
            Ok(bool_json(
                matched(&steps[0])
                    && matched(&steps[1])
                    && steps[2].get("error").is_some()
                    && !conflict_failed(&steps[2], OutputConflictReason::BaseChanged)
                    && conflict_failed(&steps[3], OutputConflictReason::BaseChanged),
            ))
        }
        "D05ac" => {
            let accepted = output_packet(&steps[0])?;
            let moved = output_packet(&steps[1])?;
            let shifted = input_packet(vector, 1, 1)?;
            Ok(bool_json(
                moved.entries.is_empty()
                    && moved.values == accepted.values
                    && moved.values != shifted.values,
            ))
        }
        "D05ad" | "D05ae" => {
            Ok(bool_json(steps.iter().all(|step| {
                output_packet(step).is_ok_and(|packet| !packet.entries.is_empty())
            })))
        }
        "D05u" => {
            let packet = output_packet(&steps[0])?;
            Ok(bool_json(
                packet.entries.is_empty() && packet.values != input_packet(vector, 0, 1)?.values,
            ))
        }
        "D05v" | "D05w" => Ok(Value::Array(
            steps
                .iter()
                .map(|step| Ok(bool_json(output_packet(step)?.entries.is_empty())))
                .collect::<Result<Vec<_>, String>>()?,
        )),
        "D05x" => Ok(Value::Array(steps.to_vec())),
        "D05y" => {
            let saved = slot_patches(ok(&steps[2])?)?;
            if saved.len() != 1 {
                return Ok(bool_json(false));
            }
            let saved = &saved[0];
            let replayed = saved
                .to_output_pin()
                .map_err(|error| format!("feature replay failed: {error:?}"))?;
            let pitch_projection = pitch_projection()?;
            let half = parhelion::temporal::coord::div_int(BigInt::from(1), BigInt::from(2));
            let anchored = OutputPin {
                patch_id: Some("pp1".to_owned()),
                channel: output_channel::PITCH.to_owned(),
                base_digest: test_digest(&pitch_projection.base),
                payload: OutputPayload::Pitch(vec![(BigInt::from(0), coord(65))]),
                feature: Some(Box::new((pitch_projection.base.clone(), half.clone()))),
                anchor_version: OUTPUT_ANCHOR_VERSION,
            };
            let accepted = merge_default(
                &crate::regenerated_packet(10),
                &[("n1".to_owned(), anchored)],
            );
            let actual = output_packet(&steps[3])?;
            Ok(bool_json(
                saved.feature == Some(Box::new((pitch_projection.base.clone(), half)))
                    && replayed.1.payload == saved.payload.clone().unwrap()
                    && actual == accepted,
            ))
        }
        "D05z" => {
            let farther = output_packet(&steps[0])?;
            Ok(bool_json(
                !farther.entries.is_empty()
                    && editor_failed(&steps[1], OutputEditorError::InvalidFeature),
            ))
        }
        "D05aa" => {
            let [patches, status] = crate::common::arguments(ok(&steps[2])?)?;
            let patches = slot_patches(patches)?;
            if status != &output_repatch_status_json(&OutputRepatchStatus::Repatched)
                || patches.len() != 1
            {
                return Ok(bool_json(false));
            }
            let fresh = &patches[0];
            let updated = fresh
                .to_output_pin()
                .map_err(|error| format!("updated pin failed: {error:?}"))?;
            let merged_farther = output_packet(&steps[3])?;
            Ok(bool_json(
                fresh.feature.as_ref().map(|feature| feature.1.clone())
                    == Some(parhelion::temporal::coord::div_int(
                        BigInt::from(1),
                        BigInt::from(2),
                    ))
                    && updated.0 == "n1"
                    && merged_farther.entries.is_empty(),
            ))
        }
        "D05ab" => {
            let score = history(&vector["steps"][1]["args"][0])?.present;
            let written = history(ok(&steps[1])?)?;
            let restored = history(ok(&steps[2])?)?;
            let undone = history(ok(&steps[3])?)?;
            let redone = history(ok(&steps[4])?)?;
            let live = crate::common::svs::track(ok(&steps[5])?)?;
            let recovered = lowered_output(&live)?;
            let parhelion::pin_lifecycle::SvsCommand::AttachPatches { patches, .. } =
                command(&vector["steps"][1]["args"][1])?
            else {
                return Ok(bool_json(false));
            };
            let replayed = model_pin_from_patch(&patches[0])?;
            let accepted = output_packet(&steps[6])?;
            let farther = output_packet(&steps[7])?;
            let regenerated = crate::regenerated_packet(10);
            let expected_accepted =
                merge_default(&regenerated, &[("n1".to_owned(), recovered.clone())]);
            Ok(bool_json(
                written.seq == 1
                    && undone.present == score
                    && restored.present == written.present
                    && redone.present == written.present
                    && recovered == replayed
                    && accepted == expected_accepted
                    && !farther.entries.is_empty(),
            ))
        }
        "D05af" => {
            let transported = packet_ok(&steps[0])?;
            let unaligned = packet_ok(&steps[1])?;
            let recovered = output_pin(&vector["steps"][0]["args"][3][0][1])?;
            let shifted = crate::regenerated_packet(22);
            let moved = merge(
                &test_digest,
                &shifted,
                &[("n1".to_owned(), recovered)],
                &RenderContext {
                    frame_warp: &|_, _| crate::warp_fixture("translated").unwrap(),
                },
            );
            Ok(bool_json(
                transported.entries.is_empty()
                    && transported.values == moved.values
                    && !unaligned.entries.is_empty()
                    && unaligned.values == shifted.values,
            ))
        }
        "D05ag" => {
            let loaded = crate::common::svs::track(ok(&steps[2])?)?;
            let old = lowered_output(&loaded)?;
            Ok(bool_json(
                old.anchor_version == 99
                    && conflict_failed(
                        &steps[3],
                        OutputConflictReason::AnchorResolutionFailed(
                            AnchorError::UnsupportedVersion(OUTPUT_ANCHOR_KEY.to_owned(), 99),
                        ),
                    ),
            ))
        }
        "D05ah" => Ok(bool_json(conflict_failed(
            &steps[0],
            OutputConflictReason::AnchorResolutionFailed(AnchorError::InvalidCapture(
                OUTPUT_ANCHOR_KEY.to_owned(),
                1,
                "negative tolerance".to_owned(),
            )),
        ))),
        "D05ai" => Ok(bool_json(conflict_failed(
            &steps[0],
            OutputConflictReason::AnchorResolutionFailed(AnchorError::InvalidCapture(
                OUTPUT_ANCHOR_KEY.to_owned(),
                1,
                "invalid feature extent".to_owned(),
            )),
        ))),
        _ => Err(format!("unsupported Output trace `{id}`")),
    }
}
