mod common;

use common::*;
use parhelion::{
    editing::operation_archive::OperationArchive,
    history::{
        History, HistoryError, HistorySnapshot, NodeId, NodeMap, TreeNode, lookup_node, put_node,
        replay_steps_at,
    },
};
use serde_json::{Value, json};

const TOY_PUSH: &str =
    "_private.NeumeCore.Checks.HistoryChecks.0.NeumeCore.HistoryChecks.ToyCmd.push";
const TOY_POP: &str =
    "_private.NeumeCore.Checks.HistoryChecks.0.NeumeCore.HistoryChecks.ToyCmd.pop";
const TOY_FAIL: &str =
    "_private.NeumeCore.Checks.HistoryChecks.0.NeumeCore.HistoryChecks.ToyCmd.fail";
const TOY_EMPTY_POP: &str =
    "_private.NeumeCore.Checks.HistoryChecks.0.NeumeCore.HistoryChecks.ToyErr.emptyPop";
const TOY_FORCED_FAIL: &str =
    "_private.NeumeCore.Checks.HistoryChecks.0.NeumeCore.HistoryChecks.ToyErr.forcedFail";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum FixtureKind {
    Toy,
    Add,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum FixtureState {
    Toy(Vec<String>),
    Add(u64),
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum ToyCommand {
    Push(Option<String>),
    Pop,
    Fail,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum FixtureCommand {
    Toy(ToyCommand),
    Add(u64),
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum ToyError {
    EmptyPop,
    ForcedFail,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum FixtureError {
    Toy(ToyError),
    Add(String),
}

type TestHistory = History<FixtureState, FixtureCommand>;
type TestSnapshot = HistorySnapshot<FixtureState, FixtureCommand>;
type TestNode = TreeNode<FixtureState, FixtureCommand>;
type TestNodes = NodeMap<FixtureState, FixtureCommand>;
type TestArchive = OperationArchive<FixtureState, FixtureCommand>;
type TestResult<T> = Result<T, HistoryError<FixtureError>>;

fn fixture_exec(
    state: &FixtureState,
    command: &FixtureCommand,
) -> Result<(FixtureState, FixtureCommand), FixtureError> {
    match (state, command) {
        (FixtureState::Toy(items), FixtureCommand::Toy(ToyCommand::Push(id))) => {
            let mut items = items.clone();
            let resolved = id
                .clone()
                .unwrap_or_else(|| format!("mint_{}", items.len()));
            items.push(resolved.clone());
            Ok((
                FixtureState::Toy(items),
                FixtureCommand::Toy(ToyCommand::Push(Some(resolved))),
            ))
        }
        (FixtureState::Toy(items), FixtureCommand::Toy(ToyCommand::Pop)) => {
            let mut items = items.clone();
            if items.pop().is_none() {
                return Err(FixtureError::Toy(ToyError::EmptyPop));
            }
            Ok((
                FixtureState::Toy(items),
                FixtureCommand::Toy(ToyCommand::Pop),
            ))
        }
        (FixtureState::Toy(_), FixtureCommand::Toy(ToyCommand::Fail)) => {
            Err(FixtureError::Toy(ToyError::ForcedFail))
        }
        (FixtureState::Add(state), FixtureCommand::Add(delta)) => Ok((
            FixtureState::Add(state + delta),
            FixtureCommand::Add(*delta),
        )),
        _ => Err(FixtureError::Add(
            "fixture state/command type mismatch".to_owned(),
        )),
    }
}

fn node_id(value: &Value) -> Result<NodeId, String> {
    value
        .as_u64()
        .ok_or_else(|| format!("expected nonnegative NodeId, got {value}"))
}

fn optional_string(value: &Value) -> Result<Option<String>, String> {
    if value.is_null() {
        Ok(None)
    } else {
        string(value).map(Some)
    }
}

fn state_kind(state: &FixtureState) -> FixtureKind {
    match state {
        FixtureState::Toy(_) => FixtureKind::Toy,
        FixtureState::Add(_) => FixtureKind::Add,
    }
}

fn history_kind(history: &TestHistory) -> FixtureKind {
    state_kind(&history.present)
}

fn state_value(value: &Value) -> Result<FixtureState, String> {
    if let Some(value) = value.as_u64() {
        return Ok(FixtureState::Add(value));
    }
    if let Ok(items) = id_list(value) {
        return Ok(FixtureState::Toy(items));
    }
    Err(format!("expected ToyState or Nat, got {value}"))
}

fn state_for_kind(value: &Value, kind: FixtureKind) -> Result<FixtureState, String> {
    let state = state_value(value)?;
    if state_kind(&state) == kind {
        Ok(state)
    } else {
        Err(format!(
            "state does not match fixture kind {kind:?}: {value}"
        ))
    }
}

fn state_json(state: &FixtureState) -> Value {
    match state {
        FixtureState::Toy(items) => json!(items),
        FixtureState::Add(value) => json!(value),
    }
}

fn toy_command(value: &Value) -> Result<ToyCommand, String> {
    let (name, _) = tagged(value)?;
    match name {
        TOY_PUSH => {
            let [item] = tagged_arguments(value, name)?;
            Ok(ToyCommand::Push(optional_string(item)?))
        }
        TOY_POP => {
            let [] = tagged_arguments(value, name)?;
            Ok(ToyCommand::Pop)
        }
        TOY_FAIL => {
            let [] = tagged_arguments(value, name)?;
            Ok(ToyCommand::Fail)
        }
        _ => Err(format!("unknown ToyCmd constructor: `{name}`")),
    }
}

fn command_for_kind(value: &Value, kind: FixtureKind) -> Result<FixtureCommand, String> {
    match kind {
        FixtureKind::Toy => toy_command(value).map(FixtureCommand::Toy),
        FixtureKind::Add => value
            .as_u64()
            .map(FixtureCommand::Add)
            .ok_or_else(|| format!("expected Nat command, got {value}")),
    }
}

fn command_json(command: &FixtureCommand) -> Value {
    match command {
        FixtureCommand::Toy(ToyCommand::Push(item)) => tag(TOY_PUSH, vec![json!(item)]),
        FixtureCommand::Toy(ToyCommand::Pop) => tag(TOY_POP, vec![]),
        FixtureCommand::Toy(ToyCommand::Fail) => tag(TOY_FAIL, vec![]),
        FixtureCommand::Add(delta) => json!(delta),
    }
}

fn node_value(value: &Value, kind: FixtureKind) -> Result<TestNode, String> {
    let fields = object(value)?;
    let parent = required(fields, "parent")?;
    let record = required(fields, "record")?;
    let checkpoint = required(fields, "checkpoint")?;
    Ok(TreeNode {
        parent: if parent.is_null() {
            None
        } else {
            Some(node_id(parent)?)
        },
        record: if record.is_null() {
            None
        } else {
            Some(command_for_kind(record, kind)?)
        },
        checkpoint: if checkpoint.is_null() {
            None
        } else {
            Some(state_for_kind(checkpoint, kind)?)
        },
        label: optional_string(required(fields, "label")?)?,
    })
}

fn nodes_value(value: &Value, kind: FixtureKind) -> Result<TestNodes, String> {
    array(value)?
        .iter()
        .map(|entry| {
            let [id, node] = arguments(entry)?;
            Ok((node_id(id)?, node_value(node, kind)?))
        })
        .collect()
}

fn infer_node_kind(value: &Value) -> Option<FixtureKind> {
    let fields = value.as_object()?;
    let checkpoint = fields.get("checkpoint")?;
    if !checkpoint.is_null() {
        return match checkpoint {
            Value::Array(_) => Some(FixtureKind::Toy),
            Value::Number(_) => Some(FixtureKind::Add),
            _ => None,
        };
    }
    let record = fields.get("record")?;
    if !record.is_null() {
        return match record {
            Value::Object(_) => Some(FixtureKind::Toy),
            Value::Number(_) => Some(FixtureKind::Add),
            _ => None,
        };
    }
    None
}

fn infer_nodes_kind(value: &Value) -> Result<FixtureKind, String> {
    for entry in array(value)? {
        let [_, node] = arguments(entry)?;
        if let Some(kind) = infer_node_kind(node) {
            return Ok(kind);
        }
    }
    Err(format!("cannot infer fixture kind from nodes: {value}"))
}

fn nodes_json(nodes: &TestNodes) -> Value {
    Value::Array(
        nodes
            .iter()
            .map(|(id, node)| json!([id, node_json(node)]))
            .collect(),
    )
}

fn node_json(node: &TestNode) -> Value {
    json!({
        "parent": node.parent,
        "record": node.record.as_ref().map(command_json),
        "checkpoint": node.checkpoint.as_ref().map(state_json),
        "label": node.label.as_deref(),
    })
}

fn history_value(value: &Value) -> Result<TestHistory, String> {
    let fields = object(value)?;
    let present = state_value(required(fields, "present")?)?;
    let kind = state_kind(&present);
    Ok(History {
        nodes: nodes_value(required(fields, "nodes")?, kind)?,
        cursor: node_id(required(fields, "cursor")?)?,
        seq: node_id(required(fields, "seq")?)?,
        root_seq: node_id(required(fields, "rootSeq")?)?,
        present,
        checkpoint_interval: node_id(required(fields, "checkpointInterval")?)?,
        max_edges: node_id(required(fields, "maxEdges")?)?,
    })
}

fn history_json(history: &TestHistory) -> Value {
    json!({
        "nodes": nodes_json(&history.nodes),
        "cursor": history.cursor,
        "seq": history.seq,
        "rootSeq": history.root_seq,
        "present": state_json(&history.present),
        "checkpointInterval": history.checkpoint_interval,
        "maxEdges": history.max_edges,
    })
}

fn snapshot_value(value: &Value) -> Result<TestSnapshot, String> {
    let fields = object(value)?;
    let nodes = required(fields, "nodes")?;
    let kind = infer_nodes_kind(nodes)?;
    Ok(HistorySnapshot {
        nodes: nodes_value(nodes, kind)?,
        cursor: node_id(required(fields, "cursor")?)?,
        seq: node_id(required(fields, "seq")?)?,
        root_seq: node_id(required(fields, "rootSeq")?)?,
        checkpoint_interval: node_id(required(fields, "checkpointInterval")?)?,
        max_edges: node_id(required(fields, "maxEdges")?)?,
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

fn archive_value(value: &Value, kind: FixtureKind) -> Result<TestArchive, String> {
    let fields = object(value)?;
    Ok(OperationArchive {
        nodes: nodes_value(required(fields, "nodes")?, kind)?,
    })
}

fn archive_json(archive: &TestArchive) -> Value {
    json!({ "nodes": nodes_json(&archive.nodes) })
}

fn toy_error_json(error: &ToyError) -> Value {
    tag(
        match error {
            ToyError::EmptyPop => TOY_EMPTY_POP,
            ToyError::ForcedFail => TOY_FORCED_FAIL,
        },
        vec![],
    )
}

fn history_error_json(error: &HistoryError<FixtureError>) -> Value {
    let (name, args) = match error {
        HistoryError::InvalidCheckpointInterval(interval) => {
            ("invalidCheckpointInterval", vec![json!(interval)])
        }
        HistoryError::InvalidMaxEdges(max_edges) => ("invalidMaxEdges", vec![json!(max_edges)]),
        HistoryError::UnknownNode(node) => ("unknownNode", vec![json!(node)]),
        HistoryError::NothingToUndo => ("nothingToUndo", vec![]),
        HistoryError::NothingToRedo => ("nothingToRedo", vec![]),
        HistoryError::StalePin { pin, current } => ("stalePin", vec![json!(pin), json!(current)]),
        HistoryError::ExecFailed(error) => (
            "execFailed",
            vec![match error {
                FixtureError::Toy(error) => toy_error_json(error),
                FixtureError::Add(error) => json!(error),
            }],
        ),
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

fn except_json<T>(result: TestResult<T>, encode: impl FnOnce(T) -> Value) -> Value {
    match result {
        Ok(value) => json!({ "ok": encode(value) }),
        Err(error) => json!({ "error": history_error_json(&error) }),
    }
}

fn optional_pin(value: Option<&Value>) -> Result<Option<NodeId>, String> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(value) => node_id(value).map(Some),
    }
}

fn optional_label(value: Option<&Value>) -> Result<Option<String>, String> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(value) => string(value).map(Some),
    }
}

fn call(op: &str, value: &Value) -> Result<Value, String> {
    match op {
        "NeumeCore.History.new" => {
            let [state, interval, max_edges] = arguments(value)?;
            let history =
                History::new(state_value(state)?, node_id(interval)?, node_id(max_edges)?);
            Ok(history_json(&history))
        }
        "NeumeCore.History.newChecked" => {
            let [state, interval, max_edges] = arguments(value)?;
            let result =
                History::new_checked(state_value(state)?, node_id(interval)?, node_id(max_edges)?);
            Ok(except_json(result, |history| history_json(&history)))
        }
        "NeumeCore.History.current" => {
            let history = history_value(value)?;
            let (state, cursor) = history.current();
            Ok(json!([state_json(&state), cursor]))
        }
        "NeumeCore.History.toSnapshot" => Ok(snapshot_json(&history_value(value)?.to_snapshot())),
        "NeumeCore.History.run" => {
            let items = array(value)?;
            if !(2..=4).contains(&items.len()) {
                return Err(format!("History.run expects 2 to 4 arguments, got {value}"));
            }
            let history = history_value(&items[0])?;
            let command = command_for_kind(&items[1], history_kind(&history))?;
            let pin = optional_pin(items.get(2))?;
            let label = optional_label(items.get(3))?;
            Ok(except_json(
                history.run(fixture_exec, &command, pin, label),
                |h| history_json(&h),
            ))
        }
        "NeumeCore.History.undo" => {
            Ok(except_json(history_value(value)?.undo(fixture_exec), |h| {
                history_json(&h)
            }))
        }
        "NeumeCore.History.redo" => {
            Ok(except_json(history_value(value)?.redo(fixture_exec), |h| {
                history_json(&h)
            }))
        }
        "NeumeCore.History.undoSweep" => {
            let [history, count] = arguments(value)?;
            let result = history_value(history)?.undo_sweep(node_id(count)?, fixture_exec);
            Ok(except_json(result, |(history, trace)| {
                json!([
                    history_json(&history),
                    trace
                        .iter()
                        .map(|(node, state)| json!([node, state_json(state)]))
                        .collect::<Vec<_>>()
                ])
            }))
        }
        "NeumeCore.History.stateAt" => {
            let [history, node] = arguments(value)?;
            let result = history_value(history)?.state_at(node_id(node)?, fixture_exec);
            Ok(except_json(result, |state| state_json(&state)))
        }
        "NeumeCore.History.restore" => {
            let result = snapshot_value(value)?.restore(fixture_exec);
            Ok(except_json(result, |history| history_json(&history)))
        }
        "NeumeCore.History.lookupNode" => {
            let [nodes, node] = arguments(value)?;
            let kind = infer_nodes_kind(nodes)?;
            let nodes = nodes_value(nodes, kind)?;
            Ok(lookup_node(&nodes, node_id(node)?).map_or(Value::Null, node_json))
        }
        "NeumeCore.History.putNode" => {
            let [nodes, id, node] = arguments(value)?;
            let kind = infer_nodes_kind(nodes).or_else(|_| {
                infer_node_kind(node).ok_or_else(|| "cannot infer TreeNode fixture kind".to_owned())
            })?;
            let nodes = nodes_value(nodes, kind)?;
            let node = node_value(node, kind)?;
            Ok(nodes_json(&put_node(&nodes, node_id(id)?, node)))
        }
        "NeumeCore.History.replayStepsAt" => {
            let [nodes, node] = arguments(value)?;
            let kind = infer_nodes_kind(nodes)?;
            let nodes = nodes_value(nodes, kind)?;
            Ok(replay_steps_at(&nodes, node_id(node)?).map_or(Value::Null, Value::from))
        }
        "NeumeCore.Editing.OperationArchive.record" => {
            let [archive, before, after, command, label] = arguments(value)?;
            let before = history_value(before)?;
            let after = history_value(after)?;
            let kind = history_kind(&before);
            if history_kind(&after) != kind {
                return Err("before/after fixture kinds differ".to_owned());
            }
            let archive = archive_value(archive, kind)?;
            let command = command_for_kind(command, kind)?;
            let label = optional_string(label)?;
            Ok(archive_json(
                &archive.record(&before, &after, &command, label),
            ))
        }
        "NeumeCore.Editing.OperationArchive.revisit" => {
            let [archive, history, node] = arguments(value)?;
            let history = history_value(history)?;
            let archive = archive_value(archive, history_kind(&history))?;
            let result = archive.revisit(&history, node_id(node)?, fixture_exec);
            Ok(except_json(result, |state| state_json(&state)))
        }
        "NeumeCore.Editing.OperationArchive.named" => {
            let [archive, label] = arguments(value)?;
            let fields = object(archive)?;
            let nodes = required(fields, "nodes")?;
            let kind = infer_nodes_kind(nodes)?;
            let archive = archive_value(archive, kind)?;
            Ok(json!(archive.named(&string(label)?)))
        }
        "NeumeCore.Editing.OperationArchive.descendsFrom" => {
            let [archive, history, ancestor, node] = arguments(value)?;
            let history = history_value(history)?;
            let archive = archive_value(archive, history_kind(&history))?;
            Ok(Value::Bool(archive.descends_from(
                &history,
                node_id(ancestor)?,
                node_id(node)?,
            )))
        }
        _ => Err(format!("unsupported op `{op}`")),
    }
}

#[test]
fn history_vectors_pass() {
    for vector in load_suite("History") {
        let fixtures = vector
            .get("fixtures")
            .and_then(Value::as_array)
            .expect("History vector must declare fixtures");
        assert_eq!(
            fixtures,
            &vec![json!("toyExec"), json!("add")],
            "unknown History fixture set"
        );
    }
    let (op_count, trace_count) = replay_suite("History", 47, call);
    assert_eq!((op_count, trace_count), (14, 33));
    eprintln!("History: 47/47 vectors passed (14 op, 33 trace)");
}
