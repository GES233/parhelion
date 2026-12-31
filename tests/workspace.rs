mod common;

use common::editing;
use common::editing::*;
use common::*;
use parhelion::{
    editing::{
        command::{Command, execute_replay_default, take_dead_patches_in_history},
        track::Track,
        workspace::{Workspace, WorkspaceError, default_patch_id_minter},
    },
    history::{History, HistoryError, HistorySnapshot, NodeId, NodeMap, TreeNode},
};
use serde_json::{Value, json};

type TestTrack = Track<String, String, String, String>;
type TestWorkspace = Workspace<String, String, String, String>;
type TestCommand = Command<String, String, String, String>;
type TestHistory = History<TestWorkspace, TestCommand>;
type TestSnapshot = HistorySnapshot<TestWorkspace, TestCommand>;

fn workspace(value: &Value) -> Result<TestWorkspace, String> {
    editing::workspace(value)
}

fn track(value: &Value) -> Result<TestTrack, String> {
    editing::track(value)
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

fn command(value: &Value) -> Result<TestCommand, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.Command.batch" => {
            let [batches, label] = tagged_arguments(value, name)?;
            Ok(Command::Batch {
                batches: self::batches(batches)?,
                label: string(label)?,
            })
        }
        "NeumeCore.Command.attachPatches" => {
            let [patches, label] = tagged_arguments(value, name)?;
            Ok(Command::AttachPatches {
                patches: array(patches)?
                    .iter()
                    .map(patch)
                    .collect::<Result<Vec<_>, _>>()?,
                label: string(label)?,
            })
        }
        "NeumeCore.Command.discardPatches" => {
            let [entries, label] = tagged_arguments(value, name)?;
            Ok(Command::DiscardPatches {
                entries: discard_entries(entries)?,
                label: string(label)?,
            })
        }
        "NeumeCore.Command.repatchPatches" => {
            let [discards, patches, label] = tagged_arguments(value, name)?;
            Ok(Command::RepatchPatches {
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
            Ok(Command::AddTrack {
                track: Box::new(self::track(track)?),
                label: string(label)?,
            })
        }
        "NeumeCore.Command.removeTrack" => {
            let [track_id, label] = tagged_arguments(value, name)?;
            Ok(Command::RemoveTrack {
                track_id: string(track_id)?,
                label: string(label)?,
            })
        }
        "NeumeCore.Command.renameTrack" => {
            let [track_id, name, label] = tagged_arguments(value, name)?;
            Ok(Command::RenameTrack {
                track_id: string(track_id)?,
                name: optional_string(name)?,
                label: string(label)?,
            })
        }
        "NeumeCore.Command.putTrackMetadata" => {
            let [track_id, metadata, label] = tagged_arguments(value, name)?;
            Ok(Command::PutTrackMetadata {
                track_id: string(track_id)?,
                metadata: string(metadata)?,
                label: string(label)?,
            })
        }
        "NeumeCore.Command.putTrackExtras" => {
            let [track_id, extras, label] = tagged_arguments(value, name)?;
            Ok(Command::PutTrackExtras {
                track_id: string(track_id)?,
                extras: string(extras)?,
                label: string(label)?,
            })
        }
        "NeumeCore.Command.setTimeSigs" => {
            let [events, label] = tagged_arguments(value, name)?;
            Ok(Command::SetTimeSigs {
                events: time_sigs(events)?,
                label: string(label)?,
            })
        }
        "NeumeCore.Command.consumeDead" => {
            let [drained, label] = tagged_arguments(value, name)?;
            Ok(Command::ConsumeDead {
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

fn command_json(command: &TestCommand) -> Value {
    match command {
        Command::Batch { batches, label } => tag(
            "NeumeCore.Command.batch",
            vec![batches_json(batches), json!(label)],
        ),
        Command::AttachPatches { patches, label } => tag(
            "NeumeCore.Command.attachPatches",
            vec![
                Value::Array(patches.iter().map(patch_json).collect()),
                json!(label),
            ],
        ),
        Command::DiscardPatches { entries, label } => tag(
            "NeumeCore.Command.discardPatches",
            vec![json!(entries), json!(label)],
        ),
        Command::RepatchPatches {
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
        Command::AddTrack { track, label } => tag(
            "NeumeCore.Command.addTrack",
            vec![track_json(track), json!(label)],
        ),
        Command::RemoveTrack { track_id, label } => tag(
            "NeumeCore.Command.removeTrack",
            vec![json!(track_id), json!(label)],
        ),
        Command::RenameTrack {
            track_id,
            name,
            label,
        } => tag(
            "NeumeCore.Command.renameTrack",
            vec![json!(track_id), json!(name), json!(label)],
        ),
        Command::PutTrackMetadata {
            track_id,
            metadata,
            label,
        } => tag(
            "NeumeCore.Command.putTrackMetadata",
            vec![json!(track_id), json!(metadata), json!(label)],
        ),
        Command::PutTrackExtras {
            track_id,
            extras,
            label,
        } => tag(
            "NeumeCore.Command.putTrackExtras",
            vec![json!(track_id), json!(extras), json!(label)],
        ),
        Command::SetTimeSigs { events, label } => tag(
            "NeumeCore.Command.setTimeSigs",
            vec![time_sigs_json(events), json!(label)],
        ),
        Command::ConsumeDead { drained, label } => tag(
            "NeumeCore.Command.consumeDead",
            vec![
                Value::Array(drained.iter().map(dead_patch_json).collect()),
                json!(label),
            ],
        ),
    }
}

fn node(value: &Value) -> Result<TreeNode<TestWorkspace, TestCommand>, String> {
    let fields = object(value)?;
    let parent = required(fields, "parent")?;
    let record = required(fields, "record")?;
    let checkpoint = required(fields, "checkpoint")?;
    Ok(TreeNode {
        parent: if parent.is_null() {
            None
        } else {
            Some(nat(parent)?)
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
    })
}

fn node_json(node: &TreeNode<TestWorkspace, TestCommand>) -> Value {
    json!({
        "parent": node.parent,
        "record": node.record.as_ref().map(command_json),
        "checkpoint": node.checkpoint.as_ref().map(workspace_json),
        "label": node.label,
    })
}

fn nodes(value: &Value) -> Result<NodeMap<TestWorkspace, TestCommand>, String> {
    array(value)?
        .iter()
        .map(|entry| {
            let [id, node] = arguments(entry)?;
            Ok((nat(id)?, self::node(node)?))
        })
        .collect()
}

fn nodes_json(nodes: &NodeMap<TestWorkspace, TestCommand>) -> Value {
    Value::Array(
        nodes
            .iter()
            .map(|(id, node)| json!([id, node_json(node)]))
            .collect(),
    )
}

fn history(value: &Value) -> Result<TestHistory, String> {
    let fields = object(value)?;
    Ok(TestHistory {
        nodes: nodes(required(fields, "nodes")?)?,
        cursor: nat(required(fields, "cursor")?)?,
        seq: nat(required(fields, "seq")?)?,
        root_seq: nat(required(fields, "rootSeq")?)?,
        present: workspace(required(fields, "present")?)?,
        checkpoint_interval: nat(required(fields, "checkpointInterval")?)?,
        max_edges: nat(required(fields, "maxEdges")?)?,
    })
}

fn history_json(history: &TestHistory) -> Value {
    json!({
        "nodes": nodes_json(&history.nodes),
        "cursor": history.cursor,
        "seq": history.seq,
        "rootSeq": history.root_seq,
        "present": workspace_json(&history.present),
        "checkpointInterval": history.checkpoint_interval,
        "maxEdges": history.max_edges,
    })
}

fn snapshot(value: &Value) -> Result<TestSnapshot, String> {
    let fields = object(value)?;
    Ok(TestSnapshot {
        nodes: nodes(required(fields, "nodes")?)?,
        cursor: nat(required(fields, "cursor")?)?,
        seq: nat(required(fields, "seq")?)?,
        root_seq: nat(required(fields, "rootSeq")?)?,
        checkpoint_interval: nat(required(fields, "checkpointInterval")?)?,
        max_edges: nat(required(fields, "maxEdges")?)?,
    })
}

fn snapshot_json(snapshot: &TestSnapshot) -> Value {
    json!({
        "nodes": nodes_json(&snapshot.nodes),
        "cursor": snapshot.cursor,
        "seq": snapshot.seq,
        "rootSeq": snapshot.root_seq,
        "checkpointInterval": snapshot.checkpoint_interval,
        "maxEdges": snapshot.max_edges,
    })
}

fn history_error_json(error: &HistoryError<WorkspaceError>) -> Value {
    let (name, args) = match error {
        HistoryError::InvalidCheckpointInterval(interval) => {
            ("invalidCheckpointInterval", vec![json!(interval)])
        }
        HistoryError::InvalidMaxEdges(max_edges) => ("invalidMaxEdges", vec![json!(max_edges)]),
        HistoryError::UnknownNode(node) => ("unknownNode", vec![json!(node)]),
        HistoryError::NothingToUndo => ("nothingToUndo", vec![]),
        HistoryError::NothingToRedo => ("nothingToRedo", vec![]),
        HistoryError::StalePin { pin, current } => ("stalePin", vec![json!(pin), json!(current)]),
        HistoryError::ExecFailed(error) => ("execFailed", vec![workspace_error_json(error)]),
        HistoryError::InvalidWindow {
            root_seq,
            cursor,
            seq,
        } => (
            "invalidWindow",
            vec![json!(root_seq), json!(cursor), json!(seq)],
        ),
        HistoryError::NonDenseWindow { root_seq, seq } => {
            ("nonDenseWindow", vec![json!(root_seq), json!(seq)])
        }
        HistoryError::DuplicateNodeId(node) => ("duplicateNodeId", vec![json!(node)]),
        HistoryError::MissingRootCheckpoint(node) => ("missingRootCheckpoint", vec![json!(node)]),
        HistoryError::InvalidRootRecord(node) => ("invalidRootRecord", vec![json!(node)]),
        HistoryError::InvalidParent { node, parent } => {
            ("invalidParent", vec![json!(node), json!(parent)])
        }
        HistoryError::MissingEdgeRecord(node) => ("missingEdgeRecord", vec![json!(node)]),
        HistoryError::MaterializeFailed(node) => ("materializeFailed", vec![json!(node)]),
    };
    tag(&format!("NeumeCore.HistoryError.{name}"), args)
}

fn history_except<T>(
    result: Result<T, HistoryError<WorkspaceError>>,
    encode: impl FnOnce(T) -> Value,
) -> Value {
    match result {
        Ok(value) => json!({ "ok": encode(value) }),
        Err(error) => json!({ "error": history_error_json(&error) }),
    }
}

fn optional_label(value: Option<&Value>) -> Result<Option<String>, String> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(value) => string(value).map(Some),
    }
}

fn optional_pin(value: Option<&Value>) -> Result<Option<NodeId>, String> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(value) => nat(value).map(Some),
    }
}

fn call(op: &str, value: &Value) -> Result<Value, String> {
    match op {
        "NeumeCore.Workspace.addTrack" => {
            let [workspace, track] = arguments(value)?;
            Ok(workspace_except(
                self::workspace(workspace)?.add_track(self::track(track)?),
                |workspace| workspace_json(&workspace),
            ))
        }
        "NeumeCore.Workspace.removeTrack" => {
            let [workspace, track_id] = arguments(value)?;
            Ok(workspace_except(
                self::workspace(workspace)?.remove_track(&string(track_id)?),
                |workspace| workspace_json(&workspace),
            ))
        }
        "NeumeCore.Workspace.fetchTrack" => {
            let [workspace, track_id] = arguments(value)?;
            let workspace = self::workspace(workspace)?;
            let result = workspace.fetch_track(&string(track_id)?).cloned();
            Ok(workspace_except(result, |track| track_json(&track)))
        }
        "NeumeCore.Workspace.renameTrack" => {
            let [workspace, track_id, name] = arguments(value)?;
            Ok(workspace_except(
                self::workspace(workspace)?
                    .rename_track(&string(track_id)?, optional_string(name)?),
                |workspace| workspace_json(&workspace),
            ))
        }
        "NeumeCore.Workspace.putTrackMetadata" => {
            let [workspace, track_id, metadata] = arguments(value)?;
            Ok(workspace_except(
                self::workspace(workspace)?
                    .put_track_metadata(&string(track_id)?, string(metadata)?),
                |workspace| workspace_json(&workspace),
            ))
        }
        "NeumeCore.Workspace.putTrackExtras" => {
            let [workspace, track_id, extras] = arguments(value)?;
            Ok(workspace_except(
                self::workspace(workspace)?.put_track_extras(&string(track_id)?, string(extras)?),
                |workspace| workspace_json(&workspace),
            ))
        }
        "NeumeCore.Workspace.setTimeSigs" => {
            let [workspace, events] = arguments(value)?;
            Ok(workspace_except(
                self::workspace(workspace)?.set_time_sigs(time_sigs(events)?),
                |workspace| workspace_json(&workspace),
            ))
        }
        "NeumeCore.Workspace.applyBatches" => {
            let [workspace, expected, batches] = arguments(value)?;
            Ok(workspace_except(
                self::workspace(workspace)?
                    .apply_batches(version(expected)?, &self::batches(batches)?),
                |workspace| workspace_json(&workspace),
            ))
        }
        "NeumeCore.Workspace.applyBatch" => {
            let [workspace, track_id, expected, ops, changes] = arguments(value)?;
            let ops = array(ops)?
                .iter()
                .map(op_value)
                .collect::<Result<Vec<_>, _>>()?;
            Ok(workspace_except(
                self::workspace(workspace)?.apply_batch(
                    &string(track_id)?,
                    version(expected)?,
                    &ops,
                    &side_changes(changes)?,
                ),
                |workspace| workspace_json(&workspace),
            ))
        }
        "NeumeCore.Workspace.attachPatches" => {
            let [workspace, patches] = arguments(value)?;
            let patches = array(patches)?
                .iter()
                .map(patch)
                .collect::<Result<Vec<_>, _>>()?;
            Ok(workspace_except(
                self::workspace(workspace)?.attach_patches(default_patch_id_minter, &patches),
                |(workspace, patches)| {
                    json!([
                        workspace_json(&workspace),
                        patches.iter().map(patch_json).collect::<Vec<_>>()
                    ])
                },
            ))
        }
        "NeumeCore.Workspace.discardPatches" => {
            let [workspace, entries] = arguments(value)?;
            Ok(workspace_except(
                self::workspace(workspace)?.discard_patches(&discard_entries(entries)?),
                |workspace| workspace_json(&workspace),
            ))
        }
        "NeumeCore.Workspace.takeDeadPatches" => {
            let (dead, workspace) = self::workspace(value)?.take_dead_patches();
            Ok(json!([
                dead.iter().map(dead_patch_json).collect::<Vec<_>>(),
                workspace_json(&workspace)
            ]))
        }
        "NeumeCore.Workspace.tempoStepsAt" => {
            let [workspace, edit_version] = arguments(value)?;
            Ok(self::workspace(workspace)?
                .tempo_steps_at(version(edit_version)?)
                .map_or(Value::Null, |steps| json!(steps)))
        }
        "NeumeCore.Workspace.validate" => {
            Ok(workspace_except(self::workspace(value)?.validate(), |_| {
                Value::Null
            }))
        }
        "NeumeCore.Track.truncate" => {
            let [track, cut] = arguments(value)?;
            Ok(track_json(&self::track(track)?.truncate(version(cut)?)))
        }
        "NeumeCore.Track.editVersionAt" => {
            let [track, space_version] = arguments(value)?;
            Ok(self::track(track)?
                .edit_version_at(version(space_version)?)
                .map_or(Value::Null, Value::from))
        }
        "NeumeCore.Command.execute" => {
            let [workspace, command] = arguments(value)?;
            Ok(workspace_except(
                self::command(command)?.execute(
                    &self::workspace(workspace)?,
                    default_patch_id_minter,
                    None,
                ),
                |(workspace, command)| json!([workspace_json(&workspace), command_json(&command)]),
            ))
        }
        "NeumeCore.Command.takeDeadPatchesInHistory" => {
            let (dead, history) =
                take_dead_patches_in_history(&history(value)?, default_patch_id_minter);
            Ok(json!([
                dead.iter().map(dead_patch_json).collect::<Vec<_>>(),
                history_json(&history)
            ]))
        }
        "NeumeCore.History.run" => {
            let items = array(value)?;
            if !(2..=4).contains(&items.len()) {
                return Err(format!("History.run expects 2 to 4 arguments, got {value}"));
            }
            let history = history(&items[0])?;
            let command = command(&items[1])?;
            let pin = optional_pin(items.get(2))?;
            let label = optional_label(items.get(3))?;
            Ok(history_except(
                history.run(execute_replay_default, &command, pin, label),
                |history| history_json(&history),
            ))
        }
        "NeumeCore.History.undo" => Ok(history_except(
            history(value)?.undo(execute_replay_default),
            |history| history_json(&history),
        )),
        "NeumeCore.History.redo" => Ok(history_except(
            history(value)?.redo(execute_replay_default),
            |history| history_json(&history),
        )),
        "NeumeCore.History.toSnapshot" => Ok(snapshot_json(&history(value)?.to_snapshot())),
        "NeumeCore.History.restore" => Ok(history_except(
            snapshot(value)?.restore(execute_replay_default),
            |history| history_json(&history),
        )),
        _ => Err(format!("unsupported op `{op}`")),
    }
}

#[test]
fn workspace_vectors_pass() {
    for vector in load_suite("Workspace") {
        let fixtures = vector
            .get("fixtures")
            .and_then(Value::as_array)
            .expect("Workspace vector must declare fixtures");
        assert_eq!(
            fixtures,
            &vec![json!("defaultPatchIdMinter"), json!("execR")],
            "unknown Workspace fixture set"
        );
    }
    let (op_count, trace_count) = replay_suite("Workspace", 52, call);
    assert_eq!((op_count, trace_count), (18, 34));
    eprintln!("Workspace: 52/52 vectors passed (18 op, 34 trace)");
}
