mod common;

use common::editing;
use common::editing::*;
use common::*;
use parhelion::{
    editing::{
        check_engine::{
            ChannelRegistry, ChannelSpec, CheckEntry, CheckEntryKind, PortRef, ResolveStage,
            Verdict,
        },
        resolve::{run_check, total_patches, transport_all},
        track::{EditPatch, Track, TrackElement, lookup_assoc, put_assoc, unique_keys},
        workspace::{Workspace, default_patch_id_minter},
    },
    temporal::anchor::Anchor,
};
use serde_json::{Value, json};

type TestTrack = Track<String, (), (), String>;
type TestWorkspace = Workspace<String, (), (), String>;
type TestPortRef = PortRef<String, String>;
type TestBindings = Vec<(TestPortRef, String)>;
type TestChannels<'a> =
    ChannelRegistry<'a, TestWorkspace, String, String, String, String, String, String>;

fn workspace(value: &Value) -> Result<TestWorkspace, String> {
    editing::workspace(value)
}

fn track(value: &Value) -> Result<TestTrack, String> {
    editing::track(value)
}

fn port_ref(value: &Value) -> Result<TestPortRef, String> {
    let fields = object(value)?;
    Ok(PortRef {
        node: string(required(fields, "node")?)?,
        port: string(required(fields, "port")?)?,
    })
}

fn port_ref_json(port_ref: &TestPortRef) -> Value {
    json!({ "node": port_ref.node, "port": port_ref.port })
}

fn bindings(value: &Value) -> Result<TestBindings, String> {
    array(value)?
        .iter()
        .map(|entry| {
            let [port_ref, value] = arguments(entry)?;
            Ok((self::port_ref(port_ref)?, string(value)?))
        })
        .collect()
}

fn bindings_json(bindings: &TestBindings) -> Value {
    Value::Array(
        bindings
            .iter()
            .map(|(port_ref, value)| json!([port_ref_json(port_ref), value]))
            .collect(),
    )
}

fn check_entry_kind_json(kind: &CheckEntryKind<String>) -> Value {
    let (name, args) = match kind {
        CheckEntryKind::Transport(reason) => ("transport", vec![dead_reason_json(reason)]),
        CheckEntryKind::UnknownChannel => ("unknownChannel", vec![]),
        CheckEntryKind::Conflict {
            expected_digest,
            actual_digest,
        } => (
            "conflict",
            vec![json!(expected_digest), json!(actual_digest)],
        ),
        CheckEntryKind::ProjectionFailed(error) => ("projectionFailed", vec![json!(error)]),
    };
    tag(&format!("NeumeCore.Generic.CheckEntryKind.{name}"), args)
}

fn check_entry_json(entry: &CheckEntry<String, String>) -> Value {
    json!({
        "kind": check_entry_kind_json(&entry.kind),
        "trackId": entry.track_id,
        "patch": patch_json(&entry.patch),
        "channel": entry.channel,
    })
}

fn verdict_json(verdict: &Verdict<String, String, String, String, String>) -> Value {
    match verdict {
        Verdict::Passed {
            interventions,
            survivors,
        } => tag(
            "NeumeCore.Generic.Verdict.passed",
            vec![
                bindings_json(interventions),
                Value::Array(survivors.iter().map(patch_json).collect()),
            ],
        ),
        Verdict::Failed(entries) => tag(
            "NeumeCore.Generic.Verdict.failed",
            vec![Value::Array(entries.iter().map(check_entry_json).collect())],
        ),
    }
}

fn patch_ref(patch: &EditPatch<String>) -> Result<&String, String> {
    let Anchor::Ordinal(ordinal) = &patch.anchor else {
        return Err("fixture projection requires an ordinal anchor".to_owned());
    };
    ordinal
        .refs
        .first()
        .ok_or_else(|| "fixture projection requires an anchor reference".to_owned())
}

fn projection_base(workspace: &TestWorkspace, patch: &EditPatch<String>) -> Result<String, String> {
    let reference = patch_ref(patch)?;
    let track = workspace
        .fetch_track(&patch.track_id)
        .map_err(|error| format!("fixture projection track lookup failed: {error:?}"))?;
    match lookup_assoc(&track.elements_by_id, reference) {
        Some(TrackElement::Content(content)) => Ok(content.clone()),
        _ => Err("fixture projection requires referenced content".to_owned()),
    }
}

fn node_target(patch: &EditPatch<String>, payload: &str, port: &str) -> TestBindings {
    vec![(
        PortRef {
            node: patch_ref(patch).unwrap_or(&patch.track_id).clone(),
            port: port.to_owned(),
        },
        payload.to_owned(),
    )]
}

fn channels() -> TestChannels<'static> {
    vec![
        (
            "lyric".to_owned(),
            ChannelSpec {
                resolve_stage: ResolveStage::Static,
                projection: Box::new(projection_base),
                target: Box::new(|_, payload| {
                    vec![(
                        PortRef {
                            node: "synth".to_owned(),
                            port: "lyric".to_owned(),
                        },
                        payload.clone(),
                    )]
                }),
            },
        ),
        (
            "pitch".to_owned(),
            ChannelSpec {
                resolve_stage: ResolveStage::Static,
                projection: Box::new(projection_base),
                target: Box::new(|patch, payload| node_target(patch, payload, "pitch")),
            },
        ),
        (
            "fanout".to_owned(),
            ChannelSpec {
                resolve_stage: ResolveStage::Static,
                projection: Box::new(projection_base),
                target: Box::new(|_, payload| {
                    vec![
                        (
                            PortRef {
                                node: "synth".to_owned(),
                                port: "lyric".to_owned(),
                            },
                            payload.clone(),
                        ),
                        (
                            PortRef {
                                node: "synth".to_owned(),
                                port: "energy".to_owned(),
                            },
                            format!("energy:{payload}"),
                        ),
                    ]
                }),
            },
        ),
        (
            "probe_pin".to_owned(),
            ChannelSpec {
                resolve_stage: ResolveStage::Probe,
                projection: Box::new(|_, _| Err("probe projection must not run".to_owned())),
                target: Box::new(|patch, payload| node_target(patch, payload, "probe_pin")),
            },
        ),
        (
            "broken".to_owned(),
            ChannelSpec {
                resolve_stage: ResolveStage::Static,
                projection: Box::new(|_, _| Err("projection_boom".to_owned())),
                target: Box::new(|_, _| Vec::new()),
            },
        ),
    ]
}

fn call(op: &str, value: &Value) -> Result<Value, String> {
    match op {
        "NeumeCore.Workspace.empty" => {
            let [id, metadata, extras, tpqn, frame_rate] = arguments(value)?;
            unit(metadata)?;
            unit(extras)?;
            let frame_rate = if frame_rate.is_null() {
                None
            } else {
                Some(coord_value(frame_rate)?)
            };
            Ok(workspace_json(&TestWorkspace::empty(
                string(id)?,
                (),
                (),
                nat(tpqn)?,
                frame_rate,
            )))
        }
        "NeumeCore.Workspace.addTrack" => {
            let [workspace, track] = arguments(value)?;
            Ok(workspace_except(
                self::workspace(workspace)?.add_track(self::track(track)?),
                |workspace| workspace_json(&workspace),
            ))
        }
        "NeumeCore.Workspace.putTrack" => {
            let [workspace, track] = arguments(value)?;
            Ok(workspace_json(
                &self::workspace(workspace)?.put_track(self::track(track)?),
            ))
        }
        "NeumeCore.Workspace.fetchTrack" => {
            let [workspace, track_id] = arguments(value)?;
            let workspace = self::workspace(workspace)?;
            let result = workspace.fetch_track(&string(track_id)?).cloned();
            Ok(workspace_except(result, |track| track_json(&track)))
        }
        "NeumeCore.Workspace.applyBatches" => {
            let [workspace, expected, batches] = arguments(value)?;
            Ok(workspace_except(
                self::workspace(workspace)?
                    .apply_batches(version(expected)?, &self::batches(batches)?),
                |workspace| workspace_json(&workspace),
            ))
        }
        "NeumeCore.Workspace.attachPatch" => {
            let [seq, idx, workspace, patch] = arguments(value)?;
            Ok(workspace_except(
                self::workspace(workspace)?.attach_patch(
                    default_patch_id_minter,
                    nat(seq)?,
                    nat(idx)?,
                    &self::patch(patch)?,
                ),
                |(workspace, patch)| json!([workspace_json(&workspace), patch_json(&patch)]),
            ))
        }
        "NeumeCore.Resolve.runCheck" => {
            let workspace = self::workspace(value)?;
            let channels = channels();
            Ok(verdict_json(&run_check(
                &workspace,
                |base| format!("sha:{base}"),
                &workspace,
                &channels,
            )))
        }
        "NeumeCore.Resolve.transportAll" => {
            let (survivors, entries) =
                transport_all::<_, _, _, _, String>(&self::workspace(value)?);
            Ok(json!([
                survivors.iter().map(patch_json).collect::<Vec<_>>(),
                entries.iter().map(check_entry_json).collect::<Vec<_>>()
            ]))
        }
        "NeumeCore.Resolve.totalPatches" => Ok(json!(total_patches(&self::workspace(value)?))),
        "NeumeCore.putAssoc" => {
            let [table, key, value] = arguments(value)?;
            let table = array(table)?
                .iter()
                .map(|entry| {
                    let [id, element] = arguments(entry)?;
                    Ok((string(id)?, track_element(element)?))
                })
                .collect::<Result<Vec<_>, String>>()?;
            let result = put_assoc(&table, string(key)?, track_element(value)?);
            Ok(Value::Array(
                result
                    .iter()
                    .map(|(id, element)| json!([id, track_element_json(element)]))
                    .collect(),
            ))
        }
        "NeumeCore.lookupAssoc" => {
            let [bindings, key] = arguments(value)?;
            let bindings = self::bindings(bindings)?;
            Ok(lookup_assoc(&bindings, &self::port_ref(key)?)
                .map_or(Value::Null, |value| json!(value)))
        }
        "NeumeCore.uniqueKeysBool" => {
            let keys = array(value)?
                .iter()
                .map(port_ref)
                .collect::<Result<Vec<_>, _>>()?;
            Ok(tag(
                if unique_keys(&keys) { "true" } else { "false" },
                vec![],
            ))
        }
        _ => Err(format!("unsupported op `{op}`")),
    }
}

#[test]
fn resolve_vectors_pass() {
    let expected_fixtures = vec![
        json!("digestFn"),
        json!("defaultPatchIdMinter"),
        json!("lyricChannel.projection"),
        json!("lyricChannel.target"),
        json!("notePitchChannel.target"),
        json!("fanoutChannel.target"),
        json!("probeChannel.projection"),
        json!("probeChannel.target"),
        json!("failingProjectionChannel.projection"),
        json!("failingProjectionChannel.target"),
    ];
    for vector in load_suite("Resolve") {
        let fixtures = vector
            .get("fixtures")
            .and_then(Value::as_array)
            .expect("Resolve vector must declare fixtures");
        assert_eq!(fixtures, &expected_fixtures, "unknown Resolve fixture set");
    }
    let (op_count, trace_count) = replay_suite("Resolve", 22, call);
    assert_eq!((op_count, trace_count), (6, 16));
    eprintln!("Resolve: 22/22 vectors passed (6 op, 16 trace)");
}
