mod common;

use std::collections::BTreeSet;

use common::{arguments, array, load_suite, string, svs::*, tag, version};
use parhelion::{
    editing::{command::execute_replay_default, workspace::WorkspaceError},
    generation_graph,
    history::HistoryError,
    pin_lifecycle::SvsHistory,
    seam,
};
use serde_json::{Value, json};

fn ok_value(value: Value) -> Value {
    json!({"ok": value})
}

fn err_value(value: Value) -> Value {
    json!({"error": value})
}

fn history_except(result: Result<SvsHistory, HistoryError<WorkspaceError>>) -> Value {
    match result {
        Ok(next) => ok_value(history_json(&next)),
        Err(reason) => err_value(history_error_json(&reason)),
    }
}

fn source_phonology(value: &Value) -> Result<Vec<(String, Option<String>)>, String> {
    array(value)?
        .iter()
        .map(|entry| {
            let [key, digest] = arguments(entry)?;
            Ok((string(key)?, optional_string(digest)?))
        })
        .collect()
}

fn call(op: &str, args: &Value) -> Result<Value, String> {
    match op {
        "NeumeCore.Seam.validateSchema" => Ok(seam_issues_json(&seam::validate_schema(
            &seam_schema(args)?,
        ))),
        "NeumeCore.Seam.validateTrackSeam" => Ok(seam_issues_json(&seam::validate_track_seam(
            &track_seam(args)?,
        ))),
        "NeumeCore.Seam.checkCompatibility" => {
            let [track_seam_value, schema] = arguments(args)?;
            Ok(seam_issues_json(&seam::check_compatibility(
                &track_seam(track_seam_value)?,
                &seam_schema(schema)?,
            )))
        }
        "NeumeCore.Seam.resolveRoutes" => {
            let [track_seam_value, schema] = arguments(args)?;
            Ok(
                match seam::resolve_routes(&track_seam(track_seam_value)?, &seam_schema(schema)?) {
                    Ok(routes) => ok_value(Value::Array(
                        routes.iter().map(resolved_route_json).collect(),
                    )),
                    Err(issues) => err_value(seam_issues_json(&issues)),
                },
            )
        }
        "NeumeCore.Seam.resolveProbeSource" => {
            let [track_seam_value, schema, channel] = arguments(args)?;
            Ok(
                match seam::resolve_probe_source(
                    &track_seam(track_seam_value)?,
                    &seam_schema(schema)?,
                    &string(channel)?,
                ) {
                    Ok(source) => ok_value(json!(source)),
                    Err(reason) => err_value(seam_error_json(&reason)),
                },
            )
        }
        "NeumeCore.Seam.resolvePhonologyDigest" => {
            let [track_seam_value, schema, channel, default_ph, source_ph] = arguments(args)?;
            let default_ph = optional_string(default_ph)?;
            let sources = source_phonology(source_ph)?;
            Ok(
                match seam::resolve_phonology_digest(
                    &track_seam(track_seam_value)?,
                    &seam_schema(schema)?,
                    &string(channel)?,
                    default_ph.as_deref(),
                    &sources,
                ) {
                    Ok(digest) => ok_value(json!(digest)),
                    Err(reason) => err_value(seam_error_json(&reason)),
                },
            )
        }
        "NeumeCore.Seam.deriveChannelBase" => {
            let [
                track_seam_value,
                schema,
                channel,
                track_id,
                notes,
                voicebank,
                default_ph,
                source_ph,
                note_id,
                desc,
            ] = arguments(args)?;
            let voicebank = optional_string(voicebank)?;
            let default_ph = optional_string(default_ph)?;
            let sources = source_phonology(source_ph)?;
            Ok(
                match seam::derive_channel_base(
                    &track_seam(track_seam_value)?,
                    &seam_schema(schema)?,
                    &string(channel)?,
                    &string(track_id)?,
                    &pin_notes(notes)?,
                    voicebank.as_deref(),
                    default_ph.as_deref(),
                    &sources,
                    &string(note_id)?,
                    &descriptor(desc)?,
                ) {
                    Ok(base) => ok_value(pin_base_json(&base)),
                    Err(reason) => err_value(seam_base_error_json(&reason)),
                },
            )
        }
        "NeumeCore.Seam.set" => {
            let [state, expected, track, target] = arguments(args)?;
            Ok(
                match seam::set(
                    &history(state)?,
                    version(expected)?,
                    &string(track)?,
                    optional_track_seam(target)?,
                ) {
                    Ok(next) => ok_value(history_json(&next)),
                    Err(reason) => err_value(seam_history_error_json(&reason)),
                },
            )
        }
        "NeumeCore.Seam.bind" => {
            let [state, expected, track, target_seam, target_graph] = arguments(args)?;
            Ok(
                match seam::bind(
                    &history(state)?,
                    version(expected)?,
                    &string(track)?,
                    optional_track_seam(target_seam)?,
                    graph_ref(target_graph)?,
                ) {
                    Ok(next) => ok_value(history_json(&next)),
                    Err(reason) => err_value(seam_history_error_json(&reason)),
                },
            )
        }
        "NeumeCore.Seam.read" => {
            let [state, track] = arguments(args)?;
            Ok(match seam::read(&workspace(state)?, &string(track)?) {
                Ok(seam_value) => ok_value(optional_track_seam_json(&seam_value)),
                Err(reason) => err_value(seam_history_error_json(&reason)),
            })
        }
        "NeumeCore.GenerationGraph.read" => {
            let [state, track] = arguments(args)?;
            Ok(
                match generation_graph::read(&workspace(state)?, &string(track)?) {
                    Ok(extras_value) => ok_value(extras_json(extras_value)),
                    Err(generation_graph::Error::History(reason)) => err_value(tag(
                        "NeumeCore.GenerationGraph.Error.history",
                        vec![history_error_json(&reason)],
                    )),
                    Err(generation_graph::Error::NotVocal(id)) => err_value(tag(
                        "NeumeCore.GenerationGraph.Error.notVocal",
                        vec![json!(id)],
                    )),
                },
            )
        }
        "NeumeCore.History.undo" => Ok(history_except(history(args)?.undo(execute_replay_default))),
        "NeumeCore.History.redo" => Ok(history_except(history(args)?.redo(execute_replay_default))),
        "NeumeCore.History.restore" => Ok(history_except(
            history_snapshot(args)?.restore(execute_replay_default),
        )),
        "NeumeCore.History.stateAt" => {
            let [state, index] = arguments(args)?;
            Ok(
                match history(state)?.state_at(version(index)?, execute_replay_default) {
                    Ok(ws) => ok_value(workspace_json(&ws)),
                    Err(reason) => err_value(history_error_json(&reason)),
                },
            )
        }
        _ => Err(format!("unknown operation {op}")),
    }
}

fn trace_expect(id: &str, results: &[Value]) -> Result<Value, String> {
    let state = |index: usize| history(&results[index]["ok"]);
    match id {
        "S11" => Ok(json!([results[0], results[1]])),
        "S12" => {
            let base_a = pin_base(&results[0]["ok"])?;
            let base_b = pin_base(&results[1]["ok"])?;
            Ok(json!([results[0], results[1], bool_json(base_a != base_b)]))
        }
        "S13" => {
            let h1 = state(0)?;
            Ok(json!([h1.seq, h1.cursor, results[1]]))
        }
        "S14" => {
            let s14u = state(2)?;
            let s14r = state(3)?;
            let s14snap = state(4)?;
            Ok(json!([
                s14u.cursor,
                s14r.cursor,
                s14snap.cursor,
                results[5],
                results[6],
                bool_json(s14snap == s14r),
            ]))
        }
        "S15" => {
            let b15right = state(3)?;
            Ok(json!([
                b15right.seq,
                b15right.cursor,
                results[6],
                results[7]
            ]))
        }
        "S16" => Ok(json!([results[0], results[1], results[2], results[3]])),
        other => Err(format!("unknown Seam trace {other}")),
    }
}

#[test]
fn seam_vectors() {
    let vectors = load_suite("Seam");
    assert_eq!(vectors.len(), 16);
    let mut op_count = 0;
    let mut trace_count = 0;
    let mut consumed = 0;
    for vector in &vectors {
        assert_eq!(vector["fixtures"], json!(["defaultPatchIdMinter"]));
        consumed += 1;
        match vector["level"].as_str().unwrap() {
            "op" => {
                op_count += 1;
                let actual = call(vector["op"].as_str().unwrap(), &vector["args"])
                    .unwrap_or_else(|error| panic!("Seam {}: {error}", vector["id"]));
                assert_eq!(actual, vector["expect"], "Seam {}", vector["id"]);
            }
            "trace" => {
                trace_count += 1;
                let mut results = Vec::new();
                for (index, step) in vector["steps"].as_array().unwrap().iter().enumerate() {
                    let actual =
                        call(step["op"].as_str().unwrap(), &step["args"]).unwrap_or_else(|error| {
                            panic!("Seam {} step {index}: {error}", vector["id"])
                        });
                    assert_eq!(
                        actual,
                        step["result"],
                        "Seam {} step {index} ({})",
                        vector["id"],
                        step["op"].as_str().unwrap()
                    );
                    results.push(actual);
                }
                let actual_expect = trace_expect(vector["id"].as_str().unwrap(), &results).unwrap();
                assert_eq!(
                    actual_expect, vector["expect"],
                    "Seam {} expect",
                    vector["id"]
                );
            }
            other => panic!("unsupported Seam vector level: {other}"),
        }
    }
    assert_eq!(consumed, 16, "every Seam vector must be consumed");
    assert_eq!((op_count, trace_count), (10, 6));
}

#[test]
fn seam_snapshot_baseline_and_extras_default() {
    let root: Value = serde_json::from_str(include_str!("../conformance/vectors/neumecore.json"))
        .expect("valid vector json");
    let vectors = root["vectors"].as_array().unwrap();
    assert_eq!(root["count"].as_u64(), Some(737));
    assert_eq!(vectors.len(), 737);
    let suites: BTreeSet<&str> = vectors
        .iter()
        .map(|vector| vector["suite"].as_str().unwrap())
        .collect();
    assert_eq!(suites.len(), 23);
    assert!(suites.contains("Seam"));
    assert_eq!(
        vectors
            .iter()
            .filter(|vector| vector["suite"] != "Seam")
            .count(),
        721
    );

    assert_eq!(parhelion::pin_lifecycle::SvsExtras::default().seam, None);
}

#[test]
fn seam_json_decoders_reject_bad_shapes() {
    let base_extras = json!({"unimplemented": [], "generationGraph": null, "seam": null});
    assert!(extras(&base_extras).is_ok());
    assert!(extras(&json!({"unimplemented": [], "generationGraph": null})).is_err());
    assert!(
        extras(&json!({"unimplemented": [], "generationGraph": null, "seam": null, "extra": 1}))
            .is_err()
    );

    let seam_json = json!({"schemaId": "s", "schemaVersion": 1, "channels": [], "routes": []});
    assert!(track_seam(&seam_json).is_ok());
    assert!(track_seam(&json!({"schemaId": "s", "schemaVersion": 1, "channels": []})).is_err());
    assert!(
        track_seam(
            &json!({"schemaId": "s", "schemaVersion": 1, "channels": [], "routes": [], "x": 1})
        )
        .is_err()
    );
    assert!(
        track_seam(
            &json!({"schemaId": "s", "schemaVersion": 1, "channels": [], "routes": [["onlyOne"]]})
        )
        .is_err()
    );

    assert!(seam_issue(&tag("NeumeCore.SeamIssue.emptySchemaId", vec![])).is_ok());
    assert!(seam_issue(&tag("NeumeCore.SeamIssue.emptySchemaId", vec![json!(1)])).is_err());
    assert!(seam_issue(&tag("NeumeCore.SeamIssue.notARealIssue", vec![])).is_err());
    assert!(seam_error(&tag("NeumeCore.SeamError.notARealError", vec![])).is_err());
}
