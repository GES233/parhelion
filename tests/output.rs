mod common;
#[path = "output/final_checks.rs"]
mod final_checks;

use std::{cell::RefCell, collections::BTreeSet};

use common::{
    arguments, array, big_int, coord_json, coord_value, load_suite, output::*,
    replay_suite_with_id, string, svs::*, tag, transfer::coord_points,
};
use num_bigint::BigInt;
use parhelion::{
    editing::workspace::WorkspaceError,
    history::HistoryError,
    output::*,
    pin_lifecycle::{PacketValues, SvsHistory},
    temporal::{
        coord::Coord,
        warp::{Piece, Warp},
    },
};
use serde_json::{Value, json};

fn validate_fixtures(vector: &Value) -> Result<(), String> {
    let fixtures = vector
        .get("fixtures")
        .and_then(Value::as_array)
        .ok_or_else(|| "Output vector must declare fixtures".to_owned())?;
    if fixtures.len() == 1 && fixtures[0].as_str() == Some("testDigest") {
        Ok(())
    } else {
        Err(format!("unknown Output fixture set: {fixtures:?}"))
    }
}

fn coord(value: i64) -> Coord {
    Coord::from_integer(BigInt::from(value))
}

fn segment(note: &str, symbol: &str, start_frame: u64, end_frame: u64) -> OutputSegment {
    OutputSegment {
        note_id: Some(note.to_owned()),
        language: "zh".to_owned(),
        symbol: symbol.to_owned(),
        start_frame,
        end_frame,
    }
}

fn duration_packet() -> OutputPacket {
    OutputPacket {
        channel: output_channel::DURATION.to_owned(),
        values: PacketValues::Duration(vec![20, 28, 10, 22]),
        segments: vec![
            segment("n1", "l", 0, 20),
            segment("n1", "a", 20, 48),
            segment("n2", "m", 48, 58),
            segment("n2", "i", 58, 80),
        ],
        entries: Vec::new(),
        projections: Vec::new(),
        frame_rate: coord(100),
        frame_offset: BigInt::from(0),
        available: true,
    }
}

fn regenerated_packet(frame_offset: i64) -> OutputPacket {
    OutputPacket {
        channel: output_channel::PITCH.to_owned(),
        values: PacketValues::Pitch(vec![
            parhelion::temporal::coord::div_int(
                BigInt::from(121),
                BigInt::from(2)
            );
            16
        ]),
        segments: vec![
            segment("n1", "l", 0, 4),
            segment("n1", "a", 4, 12),
            segment("n2", "i", 12, 16),
        ],
        entries: Vec::new(),
        projections: Vec::new(),
        frame_rate: coord(100),
        frame_offset: BigInt::from(frame_offset),
        available: true,
    }
}

struct ProducerFixture<'a> {
    name: &'a str,
}

impl OutputProducer for ProducerFixture<'_> {
    fn run_duration(&self) -> Result<OutputPacket, String> {
        Ok(duration_packet())
    }

    fn run_pitch(&self, after_duration: &OutputPacket) -> Result<OutputPacket, String> {
        match self.name {
            "good" => {
                let total = match &after_duration.values {
                    PacketValues::Duration(values) => values.iter().sum::<u64>(),
                    PacketValues::Pitch(_) => 0,
                };
                Ok(OutputPacket {
                    channel: output_channel::PITCH.to_owned(),
                    values: PacketValues::Pitch(vec![coord(60); total as usize]),
                    ..after_duration.clone()
                })
            }
            "failing" => Err("pitch_model_unavailable".to_owned()),
            "transported" => Ok(regenerated_packet(22)),
            _ => Err(format!("unknown producer fixture `{}`", self.name)),
        }
    }
}

fn validate_producer(name: &str) -> Result<(), String> {
    if matches!(name, "good" | "failing" | "transported") {
        Ok(())
    } else {
        Err(format!("unknown producer fixture `{name}`"))
    }
}

fn warp_fixture(name: &str) -> Result<Warp, String> {
    let piece = |old_start, old_stop, new_start, new_stop| Piece {
        old_start: coord(old_start),
        old_stop: coord(old_stop),
        new_start: coord(new_start),
        new_stop: coord(new_stop),
    };
    match name {
        "default" => Ok(Warp::Identity),
        "translated" => Ok(Warp::Pieces(vec![
            piece(10, 14, 22, 26),
            piece(14, 22, 26, 34),
        ])),
        "resample" => Ok(Warp::Pieces(vec![
            piece(10, 14, 22, 27),
            piece(14, 22, 27, 34),
        ])),
        "gap" => Ok(Warp::Pieces(vec![
            piece(10, 14, 22, 26),
            piece(15, 22, 27, 34),
        ])),
        "shrink" => Ok(Warp::Pieces(vec![
            piece(10, 15, 22, 27),
            piece(14, 22, 26, 34),
        ])),
        _ => Err(format!("unknown render context `{name}`")),
    }
}

fn conflict_result<T>(
    result: Result<T, OutputConflictReason>,
    encode: impl FnOnce(T) -> Value,
) -> Value {
    match result {
        Ok(value) => json!({"ok": encode(value)}),
        Err(error) => json!({"error": output_conflict_json(&error)}),
    }
}

fn editor_result<T>(
    result: Result<T, OutputEditorError>,
    encode: impl FnOnce(T) -> Value,
) -> Value {
    match result {
        Ok(value) => json!({"ok": encode(value)}),
        Err(error) => json!({"error": output_editor_error_json(&error)}),
    }
}

fn history_result(result: Result<SvsHistory, HistoryError<WorkspaceError>>) -> Value {
    match result {
        Ok(history) => json!({"ok": history_json(&history)}),
        Err(error) => json!({"error": history_error_json(&error)}),
    }
}

fn optional_coord(value: &Value) -> Result<Option<Coord>, String> {
    if value.is_null() {
        Ok(None)
    } else {
        coord_value(value).map(Some)
    }
}

fn packets(value: &Value) -> Result<Vec<OutputPacket>, String> {
    array(value)?.iter().map(output_packet).collect()
}

fn call(op: &str, value: &Value) -> Result<Value, String> {
    match op {
        "NeumeCore.Output.project" => {
            let [packet, note] = arguments(value)?;
            Ok(conflict_result(
                project(&output_packet(packet)?, &string(note)?),
                |projection| output_projection_json(&projection),
            ))
        }
        "NeumeCore.Output.validate" => {
            let [channel, payload, projection] = arguments(value)?;
            Ok(conflict_result(
                validate(
                    &output_channel(channel)?,
                    &output_payload(payload)?,
                    &output_projection(projection)?,
                ),
                |()| Value::Null,
            ))
        }
        "NeumeCore.Output.interpolate" => {
            let [points_value, frame] = arguments(value)?;
            Ok(coord_json(&interpolate(
                &coord_points(points_value)?,
                &big_int(frame)?,
            )))
        }
        "NeumeCore.Output.applyValues" => {
            let [packet, projection, payload] = arguments(value)?;
            Ok(output_packet_json(&apply_values(
                &output_packet(packet)?,
                &output_projection(projection)?,
                &output_payload(payload)?,
            )))
        }
        "NeumeCore.Output.merge" => {
            let [context_name, packet, pins] = arguments(value)?;
            let context_name = string(context_name)?;
            let frame_warp = warp_fixture(&context_name)?;
            Ok(output_packet_json(&merge(
                &test_digest,
                &output_packet(packet)?,
                &output_pins(pins)?,
                &RenderContext {
                    frame_warp: &|_, _| frame_warp.clone(),
                },
            )))
        }
        "NeumeCore.Output.runPipeline" => {
            let [producer_name, context_name, duration_pins, pitch_pins] = arguments(value)?;
            let producer_name = string(producer_name)?;
            validate_producer(&producer_name)?;
            let frame_warp = warp_fixture(&string(context_name)?)?;
            let result = run_pipeline(
                &test_digest,
                &ProducerFixture {
                    name: &producer_name,
                },
                &output_pins(duration_pins)?,
                &output_pins(pitch_pins)?,
                &RenderContext {
                    frame_warp: &|_, _| frame_warp.clone(),
                },
            );
            Ok(match result {
                Ok(packet) => json!({"ok": output_packet_json(&packet)}),
                Err(error) => json!({"error": error}),
            })
        }
        "NeumeCore.Output.extractFromPackets" => Ok(extracted_output_json(&extract_from_packets(
            &packets(value)?,
        ))),
        "NeumeCore.Output.fetchRegion" => {
            let [extracted, note, channel] = arguments(value)?;
            Ok(editor_result(
                fetch_region(
                    &extracted_output(extracted)?,
                    &string(note)?,
                    &output_channel(channel)?,
                ),
                |projection| output_projection_json(&projection),
            ))
        }
        "NeumeCore.Output.outputPut" => {
            let [
                extracted,
                patches,
                fresh,
                note,
                channel,
                payload,
                expected,
                tolerance,
            ] = arguments(value)?;
            let tolerance = optional_coord(tolerance)?;
            Ok(editor_result(
                output_put(
                    &test_digest,
                    &extracted_output(extracted)?,
                    &slot_patches(patches)?,
                    &string(fresh)?,
                    &string(note)?,
                    &output_channel(channel)?,
                    &output_payload(payload)?,
                    &string(expected)?,
                    tolerance.as_ref(),
                ),
                |patches| slot_patches_json(&patches),
            ))
        }
        "NeumeCore.Output.outputRepatch" => {
            let [extracted, patches, old, fresh] = arguments(value)?;
            Ok(editor_result(
                output_repatch(
                    &test_digest,
                    &extracted_output(extracted)?,
                    &slot_patches(patches)?,
                    &string(old)?,
                    &string(fresh)?,
                ),
                |(patches, status)| {
                    json!([
                        slot_patches_json(&patches),
                        output_repatch_status_json(&status)
                    ])
                },
            ))
        }
        "NeumeCore.Output.splitPins" => {
            let (output, ordinary) = split_pins(&channel_pin_refs(value)?);
            Ok(json!([
                output.iter().map(channel_pin_ref_json).collect::<Vec<_>>(),
                ordinary
                    .iter()
                    .map(channel_pin_ref_json)
                    .collect::<Vec<_>>(),
            ]))
        }
        "NeumeCore.Output.hasOutputPins" => {
            Ok(bool_json(has_output_pins(&channel_pin_refs(value)?)))
        }
        "NeumeCore.Output.acceptsFrames" => {
            let [reference, observed, tolerance] = arguments(value)?;
            Ok(bool_json(accepts_frames(
                &output_base(reference)?,
                &output_base(observed)?,
                &coord_value(tolerance)?,
                &Warp::Identity,
            )))
        }
        "NeumeCore.Output.evaluateOutputAnchor" => {
            let [channel, pin, projection] = arguments(value)?;
            let result = evaluate_output_anchor(
                &test_digest,
                &output_channel(channel)?,
                &output_pin(pin)?,
                &output_projection(projection)?,
                &Warp::Identity,
            );
            Ok(match result {
                Ok(evidence) => json!({"ok": output_anchor_evidence_json(&evidence)}),
                Err(error) => json!({"error": anchor_error_json(&error)}),
            })
        }
        "NeumeCore.Output.checkPinOutput" => {
            let [channel, pin, projection] = arguments(value)?;
            Ok(conflict_result(
                check_pin_output(
                    &test_digest,
                    &output_channel(channel)?,
                    &output_pin(pin)?,
                    &output_projection(projection)?,
                    &Warp::Identity,
                ),
                |()| Value::Null,
            ))
        }
        "NeumeCore.History.run" => {
            let [history_value, command_value] = arguments(value)?;
            let history = history(history_value)?;
            let command = command(command_value)?;
            Ok(history_result(history.run(
                parhelion::pin_transfer::replay,
                &command,
                None,
                None,
            )))
        }
        "NeumeCore.History.restore" => Ok(history_result(
            history_snapshot(value)?.restore(parhelion::pin_transfer::replay),
        )),
        "NeumeCore.History.undo" => Ok(history_result(
            history(value)?.undo(parhelion::pin_transfer::replay),
        )),
        "NeumeCore.History.redo" => Ok(history_result(
            history(value)?.redo(parhelion::pin_transfer::replay),
        )),
        "NeumeCore.Workspace.fetchTrack" => {
            let [workspace_value, track_id] = arguments(value)?;
            match workspace(workspace_value)?.fetch_track(&string(track_id)?) {
                Ok(track) => Ok(json!({"ok": track_json(track)})),
                Err(error) => Ok(json!({"error": workspace_error_json(&error)})),
            }
        }
        _ => Err(format!("unsupported op `{op}`")),
    }
}

fn output_anchor_evidence_json(evidence: &parhelion::output::OutputAnchorEvidence) -> Value {
    let prefix = "NeumeCore.Generic.PinBinding.Evidence";
    match evidence {
        parhelion::pin_binding::Evidence::Missing { original } => tag(
            &format!("{prefix}.missing"),
            vec![output_channel_json(original)],
        ),
        parhelion::pin_binding::Evidence::Ambiguous {
            first,
            second,
            rest,
        } => tag(
            &format!("{prefix}.ambiguous"),
            vec![
                output_channel_json(first),
                output_channel_json(second),
                Value::Array(rest.iter().map(output_channel_json).collect()),
            ],
        ),
        parhelion::pin_binding::Evidence::Changed {
            position,
            expected,
            observed,
        } => tag(
            &format!("{prefix}.changed"),
            vec![
                output_channel_json(position),
                json!(expected),
                json!(observed),
            ],
        ),
        parhelion::pin_binding::Evidence::Rejected { position, reason } => tag(
            &format!("{prefix}.rejected"),
            vec![output_channel_json(position), output_conflict_json(reason)],
        ),
        parhelion::pin_binding::Evidence::Matched {
            original,
            position,
            expected,
            observed,
        } => tag(
            &format!("{prefix}.matched"),
            vec![
                output_channel_json(original),
                output_channel_json(position),
                json!(expected),
                json!(observed),
            ],
        ),
    }
}

fn actual_steps(vector: &Value) -> Result<Vec<Value>, String> {
    vector
        .get("steps")
        .and_then(Value::as_array)
        .ok_or_else(|| "trace is missing steps".to_owned())?
        .iter()
        .map(|step| {
            let op = step
                .get("op")
                .and_then(Value::as_str)
                .ok_or_else(|| "trace step is missing op".to_owned())?;
            let args = step
                .get("args")
                .ok_or_else(|| "trace step is missing args".to_owned())?;
            call(op, args)
        })
        .collect()
}

#[test]
fn output_steps_pass() {
    let vectors = load_suite("Output");
    for vector in &vectors {
        validate_fixtures(vector).unwrap();
    }
    let consumed_ops = RefCell::new(BTreeSet::new());
    let (op_count, trace_count) = replay_suite_with_id("Output", 36, |_, op, args| {
        consumed_ops.borrow_mut().insert(op.to_owned());
        call(op, args)
    });
    assert_eq!((op_count, trace_count), (0, 36));
    assert_eq!(
        vectors
            .iter()
            .map(|vector| vector["steps"].as_array().map_or(0, Vec::len))
            .sum::<usize>(),
        83
    );
    assert_eq!(consumed_ops.borrow().len(), 20);
    eprintln!("Output steps: 36/36 vectors, 83/83 steps, 20/20 ops");
}

#[test]
fn output_final_expectations_pass() {
    for vector in load_suite("Output") {
        let id = vector.get("id").and_then(Value::as_str).unwrap_or("?");
        let steps = actual_steps(&vector)
            .unwrap_or_else(|error| panic!("Output {id} actual steps failed: {error}"));
        let actual = final_checks::evaluate(&vector, &steps)
            .unwrap_or_else(|error| panic!("Output {id} final assertion failed: {error}"));
        assert_eq!(
            vector.get("expect"),
            Some(&actual),
            "Output {id} final value"
        );
    }
    eprintln!("Output final assertions: 36/36 computed from actual steps");
}

#[test]
fn malformed_output_inputs_fail_loudly() {
    assert!(call("unknown", &json!([])).is_err());
    assert!(call("NeumeCore.Output.project", &json!([])).is_err());
    assert!(validate_fixtures(&json!({"fixtures": ["unknown"]})).is_err());
    assert!(
        call(
            "NeumeCore.Output.runPipeline",
            &json!(["unknown", "default", [], []])
        )
        .is_err()
    );
    assert!(call("NeumeCore.Output.merge", &json!(["unknown", {}, []])).is_err());
}
