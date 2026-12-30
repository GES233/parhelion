mod common;
#[path = "pin_transfer/final_checks.rs"]
mod final_checks;

use std::{cell::RefCell, collections::BTreeSet};

use common::{
    arguments, array, load_suite, replay_suite_with_id, string, svs::*, transfer::*, version,
};
use num_bigint::BigInt;
use parhelion::{
    editing::{command::execute_replay_default, workspace::WorkspaceError},
    generic::dependency_graph::DependencyGraph,
    history::{HistoryError, NodeId},
    pin_lifecycle::{
        LifecycleError, PinBase, PitchValue, SvsExtras, SvsHistory, SvsPatch, SvsWorkspace,
        describe_payload, find_alive_patch, lower, pin_channel as channel_id, resolve_pins,
    },
    pin_transfer::*,
    pitch::Pitch,
    temporal::coord::Coord,
};
use serde_json::{Value, json};

const FIXTURES: [&str; 17] = [
    "digest",
    "digest:other",
    "digest:signature",
    "digest:wrong",
    "defaultPatchIdMinter",
    "replay",
    "probe:none",
    "probe:same",
    "probe:changedPhone",
    "observe:compareNames",
    "observe:id",
    "observe:pt63",
    "observe:none",
    "observe:pt64",
    "reader:reader",
    "reader:empty",
    "reader:gap",
];

fn validate_fixtures(vector: &Value) -> Result<(), String> {
    let fixtures = vector
        .get("fixtures")
        .and_then(Value::as_array)
        .ok_or_else(|| "PinTransfer vector must declare fixtures".to_owned())?;
    if fixtures.len() == FIXTURES.len() && fixtures.iter().filter_map(Value::as_str).eq(FIXTURES) {
        Ok(())
    } else {
        Err(format!("unknown PinTransfer fixture set: {fixtures:?}"))
    }
}

fn validate_digest(name: &str) -> Result<(), String> {
    if matches!(name, "digest" | "other" | "signature" | "wrong") {
        Ok(())
    } else {
        Err(format!("unknown digest fixture `{name}`"))
    }
}

fn digest_fixture(name: &str, base: &PinBase) -> String {
    match name {
        "digest" => match base {
            PinBase::ScoreRegionV1(base) => format!("{}/{}", base.track_id, base.note_id),
            _ => "unsupported".to_owned(),
        },
        "other" => "other".to_owned(),
        "wrong" => "wrong".to_owned(),
        "signature" => signature(base),
        _ => "unsupported".to_owned(),
    }
}

fn validate_probe(name: &str) -> Result<(), String> {
    if matches!(name, "none" | "same" | "changedPhone") {
        Ok(())
    } else {
        Err(format!("unknown probe fixture `{name}`"))
    }
}

fn probe_fixture(name: &str, _: &SvsWorkspace, _: &str, note: &str) -> Option<Pronunciation> {
    match name {
        "same" => Some(Pronunciation {
            dictionary: "dict".to_owned(),
            phonemes: vec!["k".to_owned(), "a".to_owned()],
        }),
        "changedPhone" => Some(Pronunciation {
            dictionary: "dict".to_owned(),
            phonemes: vec![
                if note == "a" { "k" } else { "s" }.to_owned(),
                "a".to_owned(),
            ],
        }),
        _ => None,
    }
}

const REVISED_NODE: NodeId = 5;
const COPY_NODE: NodeId = 7;

struct ReaderFixture<'a> {
    name: &'a str,
}

impl FactReader for ReaderFixture<'_> {
    fn input(&self, workspace: &SvsWorkspace, track: &str, _: &str) -> Option<String> {
        if self.name == "empty" {
            return None;
        }
        workspace
            .fetch_track(track)
            .ok()
            .map(|track| track.name.clone().unwrap_or_default())
    }

    fn seed(&self, node: NodeId, stage: &str) -> Option<u64> {
        if self.name == "empty" || stage != "curve" || (self.name == "gap" && node == REVISED_NODE)
        {
            None
        } else {
            Some(if node < REVISED_NODE { 0 } else { 1 })
        }
    }
}

fn validate_reader(name: &str) -> Result<(), String> {
    if matches!(name, "reader" | "empty" | "gap") {
        Ok(())
    } else {
        Err(format!("unknown reader fixture `{name}`"))
    }
}

fn graph(name: &str) -> Result<DependencyGraph, String> {
    match name {
        "graph" => DependencyGraph::new(vec![vec![], vec![], vec![0, 1], vec![]])
            .map_err(|error| format!("invalid graph fixture: {error:?}")),
        "rendering" => {
            DependencyGraph::new(vec![vec![], vec![], vec![], vec![0, 1], vec![3, 2], vec![]])
                .map_err(|error| format!("invalid rendering fixture: {error:?}"))
        }
        _ => Err(format!("unknown graph fixture `{name}`")),
    }
}

fn generation(seed: u64) -> Result<Generation, String> {
    Ok(Generation {
        graph: graph("rendering")?,
        facts: vec![
            Fact::Input {
                track: "lead".to_owned(),
                note: "a".to_owned(),
                digest: "lead/a".to_owned(),
            },
            Fact::Seed {
                stage: "curve".to_owned(),
                value: seed,
            },
            Fact::Intervention(Address {
                node: COPY_NODE,
                track: "lead".to_owned(),
                patch: "copy".to_owned(),
            }),
            Fact::Output {
                track: "lead".to_owned(),
                note: "a".to_owned(),
                channel: channel_id::PITCH_OFFSET.to_owned(),
            },
            Fact::Output {
                track: "lead".to_owned(),
                note: "a".to_owned(),
                channel: channel_id::PITCH.to_owned(),
            },
            Fact::Output {
                track: "lead".to_owned(),
                note: "b".to_owned(),
                channel: channel_id::PITCH.to_owned(),
            },
        ],
    })
}

fn transfer_result<T>(result: Result<T, TransferError>, encode: impl FnOnce(T) -> Value) -> Value {
    match result {
        Ok(value) => json!({"ok": encode(value)}),
        Err(error) => json!({"error": transfer_error_json(&error)}),
    }
}

fn history_result(result: Result<SvsHistory, HistoryError<WorkspaceError>>) -> Value {
    match result {
        Ok(history) => json!({"ok": history_json(&history)}),
        Err(error) => json!({"error": history_error_json(&error)}),
    }
}

fn lifecycle_result<T>(
    result: Result<T, LifecycleError>,
    encode: impl FnOnce(T) -> Value,
) -> Value {
    match result {
        Ok(value) => json!({"ok": encode(value)}),
        Err(error) => json!({"error": lifecycle_error_json(&error)}),
    }
}

fn optional_node(value: &Value) -> Result<Option<NodeId>, String> {
    if value.is_null() {
        Ok(None)
    } else {
        version(value).map(Some)
    }
}

fn patches(value: &Value) -> Result<Vec<SvsPatch>, String> {
    array(value)?.iter().map(patch).collect()
}

fn node_list(value: &Value) -> Result<Vec<NodeId>, String> {
    array(value)?.iter().map(version).collect()
}

fn observation_reference(session: &Session, right: &FragmentRef) -> Result<Slice, String> {
    let origin = session
        .origins
        .iter()
        .find(|origin| origin.target.node == right.node)
        .ok_or_else(|| "observe fixture cannot locate transferred reference".to_owned())?;
    let workspace = revisit(session, right.node).map_err(|error| format!("{error:?}"))?;
    let track = workspace
        .fetch_track(&origin.target.track)
        .map_err(|error| format!("{error:?}"))?;
    let patch = find_alive_patch(&track.patches, &origin.target.patch)
        .ok_or_else(|| "observe fixture cannot find copied patch".to_owned())?;
    extract(&|base| digest_fixture("digest", base), track, patch)
        .map_err(|error| format!("{error:?}"))
}

fn shifted_value(value: &PitchValue, shift: &Coord) -> PitchValue {
    match value {
        PitchValue::Absolute(Pitch::Midi(semitones)) => {
            PitchValue::Absolute(Pitch::Midi(semitones + shift))
        }
        PitchValue::Absolute(Pitch::Ratio(ratio)) => {
            PitchValue::Absolute(Pitch::Ratio(ratio + shift))
        }
        PitchValue::Offset(offset) => PitchValue::Offset(offset + shift),
    }
}

fn shifted(mut slice: Slice, seed: u64) -> Slice {
    let shift = Coord::from_integer(BigInt::from(seed)) / Coord::from_integer(BigInt::from(2));
    for (_, value) in &mut slice.points {
        *value = shifted_value(value, &shift);
    }
    slice
}

fn call(op: &str, value: &Value) -> Result<Value, String> {
    match op {
        "NeumeCore.History.run" => {
            let [history_value, command_value] = arguments(value)?;
            let history = history(history_value)?;
            let command = command(command_value)?;
            Ok(history_result(history.run(
                execute_replay_default,
                &command,
                None,
                None,
            )))
        }
        "NeumeCore.History.undo" => {
            Ok(history_result(history(value)?.undo(execute_replay_default)))
        }
        "NeumeCore.History.redo" => {
            Ok(history_result(history(value)?.redo(execute_replay_default)))
        }
        "NeumeCore.PinTransfer.remember" => {
            let [session_value, source, name, annotation] = arguments(value)?;
            Ok(transfer_result(
                remember(
                    &session(session_value)?,
                    &address(source)?,
                    &string(name)?,
                    &string(annotation)?,
                ),
                |session| session_json(&session),
            ))
        }
        "NeumeCore.PinTransfer.locate" => {
            let [session_value, name] = arguments(value)?;
            Ok(transfer_result(
                locate(&session(session_value)?, &string(name)?),
                |tag| tag_json(&tag),
            ))
        }
        "NeumeCore.PinTransfer.revisit" => {
            let [session_value, node] = arguments(value)?;
            Ok(transfer_result(
                revisit(&session(session_value)?, version(node)?),
                |workspace| workspace_json(&workspace),
            ))
        }
        "NeumeCore.PinTransfer.trace" => {
            let [session_value, target] = arguments(value)?;
            Ok(trace(&session(session_value)?, &address(target)?)
                .as_ref()
                .map_or(Value::Null, transfer_origin_json))
        }
        "NeumeCore.PinTransfer.uses" => {
            let [session_value, source] = arguments(value)?;
            Ok(transfer_origins_json(&uses(
                &session(session_value)?,
                &address(source)?,
            )))
        }
        "NeumeCore.PinTransfer.lineage" => {
            let [session_value, observed] = arguments(value)?;
            Ok(transfer_origins_json(&lineage(
                &session(session_value)?,
                &address(observed)?,
            )))
        }
        "NeumeCore.PinTransfer.slice" => {
            let [digest_name, tag_value] = arguments(value)?;
            let digest_name = string(digest_name)?;
            validate_digest(&digest_name)?;
            Ok(transfer_result(
                slice(
                    &|base| digest_fixture(&digest_name, base),
                    &self::tag_value(tag_value)?,
                ),
                |slice| slice_json(&slice),
            ))
        }
        "NeumeCore.PinTransfer.annotate" => {
            let [session_value, subject, annotation] = arguments(value)?;
            Ok(transfer_result(
                annotate(
                    &session(session_value)?,
                    version(subject)?,
                    node_annotation(annotation)?,
                ),
                |session| session_json(&session),
            ))
        }
        "NeumeCore.PinTransfer.annotationsAt" => {
            let [session_value, subject] = arguments(value)?;
            Ok(Value::Array(
                annotations_at(&session(session_value)?, version(subject)?)
                    .iter()
                    .map(node_annotation_json)
                    .collect(),
            ))
        }
        "NeumeCore.PinTransfer.annotationStatus" => {
            let [session_value, annotation] = arguments(value)?;
            Ok(node_status_json(&annotation_status(
                &session(session_value)?,
                &node_annotation(annotation)?,
            )))
        }
        "NeumeCore.PinTransfer.operationsNamed" => {
            let [session_value, label] = arguments(value)?;
            Ok(json!(operations_named(
                &session(session_value)?,
                &string(label)?,
            )))
        }
        "NeumeCore.PinTransfer.citeFragment" => {
            let [session_value, subject, annotation] = arguments(value)?;
            Ok(transfer_result(
                cite_fragment(
                    &session(session_value)?,
                    &fragment_ref(subject)?,
                    fragment_annotation(annotation)?,
                ),
                |session| session_json(&session),
            ))
        }
        "NeumeCore.PinTransfer.citationsAt" => {
            let [session_value, subject] = arguments(value)?;
            Ok(Value::Array(
                citations_at(&session(session_value)?, &fragment_ref(subject)?)
                    .iter()
                    .map(|(annotation, status)| {
                        json!([
                            fragment_annotation_json(annotation),
                            fragment_status_json(status),
                        ])
                    })
                    .collect(),
            ))
        }
        "NeumeCore.PinTransfer.edit" => {
            let [session_value, command_value, pin, label] = arguments(value)?;
            Ok(transfer_result(
                edit(
                    &session(session_value)?,
                    &command(command_value)?,
                    optional_node(pin)?,
                    optional_string(label)?,
                ),
                |session| session_json(&session),
            ))
        }
        "NeumeCore.PinTransfer.transplant" => {
            let [digest_name, probe_name, session_value, request_value] = arguments(value)?;
            let digest_name = string(digest_name)?;
            let probe_name = string(probe_name)?;
            validate_digest(&digest_name)?;
            validate_probe(&probe_name)?;
            Ok(transfer_result(
                transplant(
                    &|base| digest_fixture(&digest_name, base),
                    &session(session_value)?,
                    &request(request_value)?,
                    &|workspace, track, note| probe_fixture(&probe_name, workspace, track, note),
                ),
                |session| session_json(&session),
            ))
        }
        "NeumeCore.PinTransfer.transplantMany" => {
            let [digest_name, probe_name, session_value, requests_value] = arguments(value)?;
            let digest_name = string(digest_name)?;
            let probe_name = string(probe_name)?;
            validate_digest(&digest_name)?;
            validate_probe(&probe_name)?;
            Ok(transfer_result(
                transplant_many(
                    &|base| digest_fixture(&digest_name, base),
                    &session(session_value)?,
                    &requests(requests_value)?,
                    &|workspace, track, note| probe_fixture(&probe_name, workspace, track, note),
                ),
                |session| session_json(&session),
            ))
        }
        "NeumeCore.Workspace.fetchTrack" => {
            let [workspace_value, track_id] = arguments(value)?;
            match workspace(workspace_value)?.fetch_track(&string(track_id)?) {
                Ok(track) => Ok(json!({"ok": track_json(track)})),
                Err(error) => Ok(json!({"error": workspace_error_json(&error)})),
            }
        }
        "NeumeCore.Generic.upstream" => {
            let [graph_name, node] = arguments(value)?;
            Ok(json!(graph(&string(graph_name)?)?.upstream(
                usize::try_from(version(node)?).map_err(|error| error.to_string())?,
            )))
        }
        "NeumeCore.Generic.downstream" => {
            let [graph_name, node] = arguments(value)?;
            Ok(json!(graph(&string(graph_name)?)?.downstream(
                usize::try_from(version(node)?).map_err(|error| error.to_string())?,
            )))
        }
        "NeumeCore.PinLifecycle.resolvePins" => {
            let [track_id, patches_value] = arguments(value)?;
            match resolve_pins(
                &string(track_id)?,
                &patches(patches_value)?,
                &SvsExtras::default(),
            ) {
                Ok(pins) => Ok(json!({
                    "ok": pins.iter().map(resolved_pin_json).collect::<Vec<_>>()
                })),
                Err(issue) => Ok(json!({"error": check_issue_json(&issue)})),
            }
        }
        "NeumeCore.PinLifecycle.lower" => {
            let [pins, notes] = arguments(value)?;
            let pins = array(pins)?
                .iter()
                .map(resolved_pin)
                .collect::<Result<Vec<_>, _>>()?;
            Ok(lifecycle_result(lower(&pins, &pin_notes(notes)?), |pins| {
                lowered_pins_json(&pins)
            }))
        }
        "NeumeCore.PinLifecycle.describePayload" => {
            let [channel, payload] = arguments(value)?;
            Ok(lifecycle_result(
                describe_payload(pin_channel(channel)?, &pin_payload(payload)?),
                |descriptor| descriptor_json(&descriptor),
            ))
        }
        "NeumeCore.PinTransfer.Generation.inputs" => {
            let [seed, node] = arguments(value)?;
            Ok(facts_json(&generation(version(seed)?)?.inputs(
                usize::try_from(version(node)?).map_err(|error| error.to_string())?,
            )))
        }
        "NeumeCore.PinTransfer.Generation.impact" => {
            let [seed, node] = arguments(value)?;
            Ok(facts_json(&generation(version(seed)?)?.impact(
                usize::try_from(version(node)?).map_err(|error| error.to_string())?,
            )))
        }
        "NeumeCore.PinTransfer.factOrigin" => {
            let [session_value, reader_name, fact_value] = arguments(value)?;
            let reader_name = string(reader_name)?;
            validate_reader(&reader_name)?;
            Ok(fact_origin_json(fact_origin(
                &session(session_value)?,
                &ReaderFixture { name: &reader_name },
                &fact(fact_value)?,
            )))
        }
        "NeumeCore.PinTransfer.Generation.inputOrigins" => {
            let [seed, node, session_value, reader_name] = arguments(value)?;
            let reader_name = string(reader_name)?;
            validate_reader(&reader_name)?;
            Ok(input_origins_json(
                &generation(version(seed)?)?.input_origins(
                    usize::try_from(version(node)?).map_err(|error| error.to_string())?,
                    &session(session_value)?,
                    &ReaderFixture { name: &reader_name },
                ),
            ))
        }
        "NeumeCore.PinTransfer.Generation.fragmentInputs" => {
            let [seed, fragment_value, session_value, reader_name] = arguments(value)?;
            let reader_name = string(reader_name)?;
            validate_reader(&reader_name)?;
            Ok(fragment_inputs_json(
                &generation(version(seed)?)?.fragment_inputs(
                    &fragment(fragment_value)?,
                    &session(session_value)?,
                    &ReaderFixture { name: &reader_name },
                ),
            ))
        }
        "NeumeCore.PinTransfer.Generation.operationImpact" => {
            let [seed, session_value, operation, reader_name] = arguments(value)?;
            let reader_name = string(reader_name)?;
            validate_reader(&reader_name)?;
            Ok(json!(generation(version(seed)?)?.operation_impact(
                &session(session_value)?,
                version(operation)?,
                &ReaderFixture { name: &reader_name },
            )))
        }
        "NeumeCore.PinTransfer.compareOperation" => {
            let [session_value, node, selector, unit_value] = arguments(value)?;
            unit(unit_value)?;
            let session = session(session_value)?;
            let selector = string(selector)?;
            match selector.as_str() {
                "compareNames" => Ok(transfer_result(
                    compare_operation(&session, version(node)?, |workspace| {
                        workspace
                            .fetch_track("lead")
                            .ok()
                            .and_then(|track| track.name.clone())
                    }),
                    |comparison| json!({"before": comparison.before, "after": comparison.after}),
                )),
                "id" => Ok(transfer_result(
                    compare_operation(&session, version(node)?, Clone::clone),
                    |comparison| {
                        json!({
                            "before": workspace_json(&comparison.before),
                            "after": workspace_json(&comparison.after),
                        })
                    },
                )),
                _ => Err(format!("unknown compareOperation observer `{selector}`")),
            }
        }
        "NeumeCore.PinTransfer.compareObservations" => {
            let [session_value, left, right, selector] = arguments(value)?;
            let session = session(session_value)?;
            let left = fragment_ref(left)?;
            let right = fragment_ref(right)?;
            let selector = string(selector)?;
            if !matches!(selector.as_str(), "pt63" | "pt64" | "none") {
                return Err(format!("unknown observation fixture `{selector}`"));
            }
            let reference = observation_reference(&session, &right)?;
            let baseline = shifted(reference.clone(), 0);
            let changed = shifted(reference, 1);
            Ok(transfer_result(
                compare_observations(&session, &left, &right, |reference, _| {
                    match selector.as_str() {
                        "none" => None,
                        "pt63" => Some(if *reference == left {
                            baseline.clone()
                        } else {
                            changed.clone()
                        }),
                        "pt64" => Some(if *reference == left {
                            baseline.clone()
                        } else {
                            Slice {
                                points: Vec::new(),
                                ..changed.clone()
                            }
                        }),
                        _ => None,
                    }
                }),
                |points| coord_points_json(&points),
            ))
        }
        "NeumeCore.PinTransfer.referenceCandidates" => {
            let [session_value, recent] = arguments(value)?;
            Ok(json!(reference_candidates(
                &session(session_value)?,
                &node_list(recent)?,
            )))
        }
        "NeumeCore.PinTransfer.matchesFeature" => {
            let [policy, reference, observed] = arguments(value)?;
            Ok(transfer_result(
                matches_feature(
                    &acceptance(policy)?,
                    &slice_value(reference)?,
                    &slice_value(observed)?,
                ),
                bool_json,
            ))
        }
        _ => Err(format!("unsupported op `{op}`")),
    }
}

fn actual_steps(vector: &Value) -> Result<Vec<Value>, String> {
    let steps = vector
        .get("steps")
        .and_then(Value::as_array)
        .ok_or_else(|| "trace is missing steps".to_owned())?;
    steps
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
fn pin_transfer_steps_pass() {
    let vectors = load_suite("PinTransfer");
    for vector in &vectors {
        validate_fixtures(vector).unwrap();
        assert_eq!(vector.get("expect"), Some(&json!(true)));
    }
    let consumed_ops = RefCell::new(BTreeSet::new());
    let (op_count, trace_count) = replay_suite_with_id("PinTransfer", 71, |_, op, args| {
        consumed_ops.borrow_mut().insert(op.to_owned());
        call(op, args)
    });
    assert_eq!((op_count, trace_count), (0, 71));
    let step_count = vectors
        .iter()
        .map(|vector| {
            vector
                .get("steps")
                .and_then(Value::as_array)
                .map_or(0, Vec::len)
        })
        .sum::<usize>();
    assert_eq!(step_count, 145);
    let expected_ops = [
        "NeumeCore.Generic.downstream",
        "NeumeCore.Generic.upstream",
        "NeumeCore.History.redo",
        "NeumeCore.History.run",
        "NeumeCore.History.undo",
        "NeumeCore.PinLifecycle.describePayload",
        "NeumeCore.PinLifecycle.lower",
        "NeumeCore.PinLifecycle.resolvePins",
        "NeumeCore.PinTransfer.Generation.fragmentInputs",
        "NeumeCore.PinTransfer.Generation.impact",
        "NeumeCore.PinTransfer.Generation.inputOrigins",
        "NeumeCore.PinTransfer.Generation.inputs",
        "NeumeCore.PinTransfer.Generation.operationImpact",
        "NeumeCore.PinTransfer.annotate",
        "NeumeCore.PinTransfer.annotationStatus",
        "NeumeCore.PinTransfer.annotationsAt",
        "NeumeCore.PinTransfer.citationsAt",
        "NeumeCore.PinTransfer.citeFragment",
        "NeumeCore.PinTransfer.compareObservations",
        "NeumeCore.PinTransfer.compareOperation",
        "NeumeCore.PinTransfer.edit",
        "NeumeCore.PinTransfer.factOrigin",
        "NeumeCore.PinTransfer.lineage",
        "NeumeCore.PinTransfer.locate",
        "NeumeCore.PinTransfer.matchesFeature",
        "NeumeCore.PinTransfer.operationsNamed",
        "NeumeCore.PinTransfer.referenceCandidates",
        "NeumeCore.PinTransfer.remember",
        "NeumeCore.PinTransfer.revisit",
        "NeumeCore.PinTransfer.slice",
        "NeumeCore.PinTransfer.trace",
        "NeumeCore.PinTransfer.transplant",
        "NeumeCore.PinTransfer.transplantMany",
        "NeumeCore.PinTransfer.uses",
        "NeumeCore.Workspace.fetchTrack",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect::<BTreeSet<_>>();
    assert_eq!(consumed_ops.into_inner(), expected_ops);
    eprintln!("PinTransfer steps: 71/71 vectors, 145/145 steps, 35/35 ops");
}

#[test]
fn pin_transfer_final_expectations_pass() {
    for vector in load_suite("PinTransfer") {
        let id = vector.get("id").and_then(Value::as_str).unwrap_or("?");
        let steps = actual_steps(&vector)
            .unwrap_or_else(|error| panic!("PinTransfer {id} actual steps failed: {error}"));
        let passed = final_checks::evaluate(&vector, &steps)
            .unwrap_or_else(|error| panic!("PinTransfer {id} final assertion failed: {error}"));
        assert!(passed, "PinTransfer {id} final assertion returned false");
        assert_eq!(vector.get("expect"), Some(&json!(true)));
    }
    eprintln!("PinTransfer final assertions: 71/71 computed true");
}

#[test]
fn malformed_transfer_inputs_fail_loudly() {
    assert!(call("unknown", &json!([])).is_err());
    assert!(call("NeumeCore.PinTransfer.transplant", &json!([])).is_err());
    assert!(validate_fixtures(&json!({"fixtures": ["unknown"]})).is_err());
    assert!(call("NeumeCore.Generic.upstream", &json!(["unknown", 0])).is_err());
}
