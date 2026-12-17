mod common;

use std::collections::BTreeSet;

use common::{
    arguments, array, big_int, coord_json, coord_value, load_suite, object, replay_suite_with_id,
    required, string, tag, tagged, tagged_arguments, version,
};
use num_bigint::BigInt;
use parhelion::{
    generic::anchor::{Description, Error as AnchorError},
    history::{History, HistoryError, HistorySnapshot, NodeId, TreeNode},
    instances::grid_anchor::{
        self, Alignment, Cell, Grid, GridCapture, GridContext, GridError, GridEvidence, GridIntent,
        GridOutcome, GridRejection, InterventionError, Rect,
    },
    pin_binding::Evidence,
    temporal::coord::Coord,
};
use serde_json::{Value, json};

const GRID_CAPTURE: &str = "_private.NeumeCore.Checks.GridAnchorChecks.0.NeumeCore.Instances.GridAnchorChecks.GridCommand.capture";
const GRID_GENERATE: &str = "_private.NeumeCore.Checks.GridAnchorChecks.0.NeumeCore.Instances.GridAnchorChecks.GridCommand.generate";
const GRID_CITE: &str = "_private.NeumeCore.Checks.GridAnchorChecks.0.NeumeCore.Instances.GridAnchorChecks.GridCommand.cite";

#[derive(Clone, Debug, Eq, PartialEq)]
enum GridCommand {
    Capture {
        selection: Rect,
        radius: u64,
        tolerance: Coord,
    },
    Generate {
        grid: Grid,
    },
    Cite {
        reference: String,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct GridState {
    intent: Option<GridIntent>,
    grid: Grid,
    anchor: Option<Description<GridCapture>>,
    generation: u64,
    citations: Vec<String>,
}

type TestHistory = History<GridState, GridCommand>;
type TestSnapshot = HistorySnapshot<GridState, GridCommand>;
type TestNode = TreeNode<GridState, GridCommand>;
type TestNodes = Vec<(NodeId, TestNode)>;
type TestResult<T> = Result<T, HistoryError<String>>;

fn grid_exec(state: &GridState, command: &GridCommand) -> Result<(GridState, GridCommand), String> {
    match command {
        GridCommand::Capture {
            selection,
            radius,
            tolerance,
        } => match grid_anchor::capture(&state.grid, *selection, *radius, tolerance.clone()) {
            None => Err("capture failed".to_owned()),
            Some(captured) => Ok((
                GridState {
                    anchor: Some(grid_anchor::saved(&captured)),
                    generation: state.generation + 1,
                    ..state.clone()
                },
                command.clone(),
            )),
        },
        GridCommand::Generate { grid } => Ok((
            GridState {
                grid: grid.clone(),
                generation: state.generation + 1,
                ..state.clone()
            },
            command.clone(),
        )),
        GridCommand::Cite { reference } => {
            let mut citations = state.citations.clone();
            citations.insert(0, reference.clone());
            Ok((
                GridState {
                    citations,
                    ..state.clone()
                },
                command.clone(),
            ))
        }
    }
}

fn state_context(state: &GridState) -> GridContext {
    GridContext {
        grid: state.grid.clone(),
        alignments: Some(vec![Alignment {
            row_shift: BigInt::from(0),
            col_shift: BigInt::from(0),
        }]),
    }
}

fn state_evaluation(state: &GridState) -> Option<GridOutcome> {
    state
        .anchor
        .as_ref()
        .map(|description| grid_anchor::evaluate(description, &state_context(state)))
}

fn nat(value: &Value) -> Result<u64, String> {
    version(value)
}

fn grid_value(value: &Value) -> Result<Grid, String> {
    array(value)?
        .iter()
        .map(|row| {
            array(row)?
                .iter()
                .map(coord_value)
                .collect::<Result<Vec<Coord>, String>>()
        })
        .collect()
}

fn grid_json(grid: &Grid) -> Value {
    Value::Array(
        grid.iter()
            .map(|row| Value::Array(row.iter().map(coord_json).collect()))
            .collect(),
    )
}

fn rect_value(value: &Value) -> Result<Rect, String> {
    let fields = object(value)?;
    Ok(Rect {
        row: nat(required(fields, "row")?)?,
        col: nat(required(fields, "col")?)?,
        height: nat(required(fields, "height")?)?,
        width: nat(required(fields, "width")?)?,
    })
}

fn rect_json(rect: &Rect) -> Value {
    json!({
        "row": rect.row,
        "col": rect.col,
        "height": rect.height,
        "width": rect.width,
    })
}

fn alignment_value(value: &Value) -> Result<Alignment, String> {
    let fields = object(value)?;
    Ok(Alignment {
        row_shift: big_int(required(fields, "rowShift")?)?,
        col_shift: big_int(required(fields, "colShift")?)?,
    })
}

fn grid_context_value(value: &Value) -> Result<GridContext, String> {
    let fields = object(value)?;
    let grid = grid_value(required(fields, "grid")?)?;
    let alignments = match required(fields, "alignments")? {
        Value::Null => None,
        value => Some(
            array(value)?
                .iter()
                .map(alignment_value)
                .collect::<Result<Vec<_>, String>>()?,
        ),
    };
    Ok(GridContext { grid, alignments })
}

fn capture_value(value: &Value) -> Result<GridCapture, String> {
    let fields = object(value)?;
    Ok(GridCapture {
        selection: rect_value(required(fields, "selection")?)?,
        support: rect_value(required(fields, "support")?)?,
        reference: grid_value(required(fields, "reference")?)?,
        tolerance: coord_value(required(fields, "tolerance")?)?,
        radius: nat(required(fields, "radius")?)?,
    })
}

fn capture_json(capture: &GridCapture) -> Value {
    json!({
        "selection": rect_json(&capture.selection),
        "support": rect_json(&capture.support),
        "reference": grid_json(&capture.reference),
        "tolerance": coord_json(&capture.tolerance),
        "radius": capture.radius,
    })
}

fn description_value(value: &Value) -> Result<Description<GridCapture>, String> {
    let fields = object(value)?;
    Ok(Description {
        interpreter: string(required(fields, "interpreter")?)?,
        version: nat(required(fields, "version")?)?,
        capture: capture_value(required(fields, "capture")?)?,
    })
}

fn description_json(description: &Description<GridCapture>) -> Value {
    json!({
        "interpreter": description.interpreter,
        "version": description.version,
        "capture": capture_json(&description.capture),
    })
}

fn intent_value(value: &Value) -> Result<GridIntent, String> {
    let fields = object(value)?;
    Ok(GridIntent {
        height: nat(required(fields, "height")?)?,
        width: nat(required(fields, "width")?)?,
        delta: coord_value(required(fields, "delta")?)?,
    })
}

fn intent_json(intent: &GridIntent) -> Value {
    json!({
        "height": intent.height,
        "width": intent.width,
        "delta": coord_json(&intent.delta),
    })
}

fn command_value(value: &Value) -> Result<GridCommand, String> {
    let (name, _) = tagged(value)?;
    match name {
        GRID_CAPTURE => {
            let [selection, radius, tolerance] = tagged_arguments(value, name)?;
            Ok(GridCommand::Capture {
                selection: rect_value(selection)?,
                radius: nat(radius)?,
                tolerance: coord_value(tolerance)?,
            })
        }
        GRID_GENERATE => {
            let [grid] = tagged_arguments(value, name)?;
            Ok(GridCommand::Generate {
                grid: grid_value(grid)?,
            })
        }
        GRID_CITE => {
            let [reference] = tagged_arguments(value, name)?;
            Ok(GridCommand::Cite {
                reference: string(reference)?,
            })
        }
        other => Err(format!("unknown GridCommand constructor: `{other}`")),
    }
}

fn command_json(command: &GridCommand) -> Value {
    match command {
        GridCommand::Capture {
            selection,
            radius,
            tolerance,
        } => tag(
            GRID_CAPTURE,
            vec![rect_json(selection), json!(radius), coord_json(tolerance)],
        ),
        GridCommand::Generate { grid } => tag(GRID_GENERATE, vec![grid_json(grid)]),
        GridCommand::Cite { reference } => tag(GRID_CITE, vec![json!(reference)]),
    }
}

fn state_value(value: &Value) -> Result<GridState, String> {
    let fields = object(value)?;
    let intent = match required(fields, "intent")? {
        Value::Null => None,
        value => Some(intent_value(value)?),
    };
    let anchor = match required(fields, "anchor")? {
        Value::Null => None,
        value => Some(description_value(value)?),
    };
    Ok(GridState {
        intent,
        grid: grid_value(required(fields, "grid")?)?,
        anchor,
        generation: nat(required(fields, "generation")?)?,
        citations: array(required(fields, "citations")?)?
            .iter()
            .map(string)
            .collect::<Result<Vec<_>, String>>()?,
    })
}

fn state_json(state: &GridState) -> Value {
    json!({
        "intent": state.intent.as_ref().map(intent_json),
        "grid": grid_json(&state.grid),
        "anchor": state.anchor.as_ref().map(description_json),
        "generation": state.generation,
        "citations": &state.citations,
    })
}

fn node_value(value: &Value) -> Result<TestNode, String> {
    let fields = object(value)?;
    let parent = required(fields, "parent")?;
    let record = required(fields, "record")?;
    let checkpoint = required(fields, "checkpoint")?;
    let label = required(fields, "label")?;
    Ok(TreeNode {
        parent: if parent.is_null() {
            None
        } else {
            Some(nat(parent)?)
        },
        record: if record.is_null() {
            None
        } else {
            Some(command_value(record)?)
        },
        checkpoint: if checkpoint.is_null() {
            None
        } else {
            Some(state_value(checkpoint)?)
        },
        label: if label.is_null() {
            None
        } else {
            Some(string(label)?)
        },
    })
}

fn node_json(node: &TestNode) -> Value {
    json!({
        "parent": node.parent,
        "record": node.record.as_ref().map(command_json),
        "checkpoint": node.checkpoint.as_ref().map(state_json),
        "label": node.label.as_deref(),
    })
}

fn nodes_value(value: &Value) -> Result<TestNodes, String> {
    array(value)?
        .iter()
        .map(|entry| {
            let [id, node] = arguments::<2>(entry)?;
            Ok((nat(id)?, node_value(node)?))
        })
        .collect()
}

fn nodes_json(nodes: &TestNodes) -> Value {
    Value::Array(
        nodes
            .iter()
            .map(|(id, node)| json!([id, node_json(node)]))
            .collect(),
    )
}

fn history_value(value: &Value) -> Result<TestHistory, String> {
    let fields = object(value)?;
    Ok(History {
        nodes: nodes_value(required(fields, "nodes")?)?,
        cursor: nat(required(fields, "cursor")?)?,
        seq: nat(required(fields, "seq")?)?,
        root_seq: nat(required(fields, "rootSeq")?)?,
        present: state_value(required(fields, "present")?)?,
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
        "present": state_json(&history.present),
        "checkpointInterval": history.checkpoint_interval,
        "maxEdges": history.max_edges,
    })
}

fn snapshot_value(value: &Value) -> Result<TestSnapshot, String> {
    let fields = object(value)?;
    Ok(HistorySnapshot {
        nodes: nodes_value(required(fields, "nodes")?)?,
        cursor: nat(required(fields, "cursor")?)?,
        seq: nat(required(fields, "seq")?)?,
        root_seq: nat(required(fields, "rootSeq")?)?,
        checkpoint_interval: nat(required(fields, "checkpointInterval")?)?,
        max_edges: nat(required(fields, "maxEdges")?)?,
    })
}

fn history_error_json(error: &HistoryError<String>) -> Value {
    let (name, args) = match error {
        HistoryError::InvalidCheckpointInterval(interval) => {
            ("invalidCheckpointInterval", vec![json!(interval)])
        }
        HistoryError::InvalidMaxEdges(max_edges) => ("invalidMaxEdges", vec![json!(max_edges)]),
        HistoryError::UnknownNode(node) => ("unknownNode", vec![json!(node)]),
        HistoryError::NothingToUndo => ("nothingToUndo", vec![]),
        HistoryError::NothingToRedo => ("nothingToRedo", vec![]),
        HistoryError::StalePin { pin, current } => ("stalePin", vec![json!(pin), json!(current)]),
        HistoryError::ExecFailed(error) => ("execFailed", vec![json!(error)]),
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

fn history_result_json(result: TestResult<TestHistory>) -> Value {
    match result {
        Ok(history) => json!({ "ok": history_json(&history) }),
        Err(error) => json!({ "error": history_error_json(&error) }),
    }
}

fn optional_node(value: &Value) -> Result<Option<NodeId>, String> {
    if value.is_null() {
        Ok(None)
    } else {
        nat(value).map(Some)
    }
}

fn optional_label(value: &Value) -> Result<Option<String>, String> {
    if value.is_null() {
        Ok(None)
    } else {
        string(value).map(Some)
    }
}

fn anchor_error_json(error: &AnchorError) -> Value {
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

fn cell_json(cell: &Cell) -> Value {
    json!([cell.0, cell.1])
}

fn rejection_json(reason: &GridRejection) -> Value {
    match reason {
        GridRejection::ShapeMismatch {
            expected_height,
            expected_width,
            actual_height,
            actual_width,
        } => tag(
            "NeumeCore.Instances.GridAnchor.GridRejection.shapeMismatch",
            vec![
                json!(expected_height),
                json!(expected_width),
                json!(actual_height),
                json!(actual_width),
            ],
        ),
    }
}

fn grid_evidence_json(evidence: &GridEvidence) -> Value {
    let prefix = "NeumeCore.Generic.PinBinding.Evidence";
    match evidence {
        Evidence::Missing { original } => {
            tag(&format!("{prefix}.missing"), vec![cell_json(original)])
        }
        Evidence::Ambiguous {
            first,
            second,
            rest,
        } => tag(
            &format!("{prefix}.ambiguous"),
            vec![
                cell_json(first),
                cell_json(second),
                Value::Array(rest.iter().map(cell_json).collect()),
            ],
        ),
        Evidence::Changed {
            position,
            expected,
            observed,
        } => tag(
            &format!("{prefix}.changed"),
            vec![
                cell_json(position),
                grid_json(expected),
                grid_json(observed),
            ],
        ),
        Evidence::Rejected { position, reason } => tag(
            &format!("{prefix}.rejected"),
            vec![cell_json(position), rejection_json(reason)],
        ),
        Evidence::Matched {
            original,
            position,
            expected,
            observed,
        } => tag(
            &format!("{prefix}.matched"),
            vec![
                cell_json(original),
                cell_json(position),
                grid_json(expected),
                grid_json(observed),
            ],
        ),
    }
}

fn grid_error_json(error: &GridError) -> Value {
    match error {
        GridError::Resolution(reason) => tag(
            "NeumeCore.Instances.GridAnchor.GridError.resolution",
            vec![anchor_error_json(reason)],
        ),
        GridError::AlignmentUnavailable => tag(
            "NeumeCore.Instances.GridAnchor.GridError.alignmentUnavailable",
            vec![],
        ),
    }
}

fn outcome_json(outcome: &GridOutcome) -> Value {
    match outcome {
        Ok(evidence) => json!({ "ok": grid_evidence_json(evidence) }),
        Err(error) => json!({ "error": grid_error_json(error) }),
    }
}

fn intervention_error_json(error: &InterventionError) -> Value {
    match error {
        InterventionError::Anchor(error) => tag(
            "NeumeCore.Instances.GridAnchor.InterventionError.anchor",
            vec![grid_error_json(error)],
        ),
        InterventionError::Blocked(evidence) => tag(
            "NeumeCore.Instances.GridAnchor.InterventionError.blocked",
            vec![grid_evidence_json(evidence)],
        ),
    }
}

fn rendered_json(result: Result<Grid, InterventionError>) -> Value {
    match result {
        Ok(grid) => json!({ "ok": grid_json(&grid) }),
        Err(error) => json!({ "error": intervention_error_json(&error) }),
    }
}

fn call(op: &str, value: &Value) -> Result<Value, String> {
    match op {
        "NeumeCore.Instances.GridAnchor.evaluate" => {
            let [description, context] = arguments::<2>(value)?;
            let description = description_value(description)?;
            let context = grid_context_value(context)?;
            Ok(outcome_json(&grid_anchor::evaluate(&description, &context)))
        }
        "NeumeCore.Instances.GridAnchor.evaluateWith" => {
            let [registry, description, context] = arguments::<3>(value)?;
            let registry = string(registry)?;
            let description = description_value(description)?;
            let context = grid_context_value(context)?;
            let interpreters = if registry == "empty" {
                Vec::new()
            } else {
                grid_anchor::registry()
            };
            Ok(outcome_json(&grid_anchor::evaluate_with(
                &interpreters,
                &description,
                &context,
            )))
        }
        "NeumeCore.Instances.GridAnchor.renderDelta" => {
            let [description, intent, context] = arguments::<3>(value)?;
            let description = description_value(description)?;
            let intent = intent_value(intent)?;
            let context = grid_context_value(context)?;
            Ok(rendered_json(grid_anchor::render_delta(
                &description,
                &intent,
                &context,
            )))
        }
        "NeumeCore.History.run" => {
            let [history, command, pin, label] = arguments::<4>(value)?;
            let history = history_value(history)?;
            let command = command_value(command)?;
            let pin = optional_node(pin)?;
            let label = optional_label(label)?;
            Ok(history_result_json(
                history.run(grid_exec, &command, pin, label),
            ))
        }
        "NeumeCore.History.undo" => Ok(history_result_json(history_value(value)?.undo(grid_exec))),
        "NeumeCore.History.redo" => Ok(history_result_json(history_value(value)?.redo(grid_exec))),
        "NeumeCore.History.restore" => Ok(history_result_json(
            snapshot_value(value)?.restore(grid_exec),
        )),
        other => Err(format!("unknown GridAnchor op `{other}`")),
    }
}

#[test]
fn grid_anchor_suite_replays_all_traces() {
    let (op_count, trace_count) =
        replay_suite_with_id("GridAnchor", 24, |_, op, args| call(op, args));
    assert_eq!(op_count, 0, "GridAnchor suite has only trace vectors");
    assert_eq!(trace_count, 24, "every GridAnchor trace must be consumed");

    let vectors = load_suite("GridAnchor");
    let mut steps = 0;
    let mut unique = BTreeSet::new();
    for vector in &vectors {
        assert_eq!(
            vector.get("level").and_then(Value::as_str),
            Some("trace"),
            "GridAnchor vector must be a trace: {vector}"
        );
        for step in vector
            .get("steps")
            .and_then(Value::as_array)
            .expect("trace vector must contain steps")
        {
            steps += 1;
            unique.insert(
                step.get("op")
                    .and_then(Value::as_str)
                    .expect("trace step must contain an op")
                    .to_owned(),
            );
        }
    }
    assert_eq!(steps, 31, "unexpected GridAnchor step count");
    let expected: BTreeSet<String> = [
        "NeumeCore.History.redo",
        "NeumeCore.History.restore",
        "NeumeCore.History.run",
        "NeumeCore.History.undo",
        "NeumeCore.Instances.GridAnchor.evaluate",
        "NeumeCore.Instances.GridAnchor.evaluateWith",
        "NeumeCore.Instances.GridAnchor.renderDelta",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    assert_eq!(unique, expected, "unexpected GridAnchor operation coverage");
}

#[test]
fn fixture_state_machine_tracks_the_captured_neighborhood() {
    let small_grid = grid_value(&json!([
        [10, 11, 12, 13],
        [14, 20, 21, 15],
        [16, 22, 23, 17],
        [18, 19, 24, 25]
    ]))
    .unwrap();
    let initial = GridState {
        intent: None,
        grid: small_grid.clone(),
        anchor: None,
        generation: 0,
        citations: Vec::new(),
    };
    let history = History::new(initial, 2, 16);
    let selection = Rect {
        row: 1,
        col: 1,
        height: 2,
        width: 2,
    };
    let capture = GridCommand::Capture {
        selection,
        radius: 1,
        tolerance: Coord::from_integer(BigInt::from(0)),
    };
    let history = history
        .run(grid_exec, &capture, None, Some("capture".to_owned()))
        .expect("capture must succeed");
    assert_eq!(history.present.generation, 1);
    let stored = history.present.anchor.as_ref().expect("anchor stored");
    assert_eq!(stored.capture.reference, small_grid);
    assert_eq!(
        state_evaluation(&history.present),
        Some(Ok(Evidence::Matched {
            original: (1, 1),
            position: (1, 1),
            expected: small_grid.clone(),
            observed: small_grid.clone(),
        }))
    );
    assert_eq!(
        grid_anchor::read_dependencies(stored),
        vec![
            "example.grid2d.absoluteMaxV1",
            "version:1",
            "generated-grid",
            "alignment-evidence",
        ]
    );

    let modified = grid_value(&json!([
        [999, 11, 12, 13],
        [14, 20, 21, 15],
        [16, 22, 23, 17],
        [18, 19, 24, 25]
    ]))
    .unwrap();
    let generate = GridCommand::Generate {
        grid: modified.clone(),
    };
    let history = history
        .run(grid_exec, &generate, None, Some("modify".to_owned()))
        .expect("regeneration must succeed");
    assert_eq!(history.present.generation, 2);
    assert_eq!(
        history.present.anchor.as_ref().unwrap().capture.reference,
        small_grid
    );
    assert!(matches!(
        state_evaluation(&history.present),
        Some(Ok(Evidence::Changed {
            position: (1, 1),
            ..
        }))
    ));

    let snapshot = history.to_snapshot();
    let restored = snapshot.restore(grid_exec).expect("snapshot restores");
    assert_eq!(restored.present, history.present);
    assert_eq!(
        state_evaluation(&restored.present),
        state_evaluation(&history.present)
    );
    assert_eq!(restored.present.grid, modified);

    let cited = GridCommand::Cite {
        reference: "creator-reference".to_owned(),
    };
    let history = history
        .run(grid_exec, &cited, None, Some("cite".to_owned()))
        .expect("citation must succeed");
    assert_eq!(
        history.present.citations,
        vec!["creator-reference".to_owned()]
    );
    assert_eq!(
        history.present.anchor.as_ref().unwrap().capture.reference,
        small_grid
    );
}

#[test]
fn malformed_grid_anchor_inputs_are_explicit_errors() {
    let cases = [
        (
            "NeumeCore.Instances.GridAnchor.evaluate",
            json!("not an argument array"),
        ),
        (
            "NeumeCore.Instances.GridAnchor.evaluate",
            json!([{ "interpreter": "example.grid2d.absoluteMaxV1" }]),
        ),
        (
            "NeumeCore.Instances.GridAnchor.evaluate",
            json!([
                { "interpreter": "example.grid2d.absoluteMaxV1", "version": 1 },
                { "grid": [], "alignments": null }
            ]),
        ),
        (
            "NeumeCore.Instances.GridAnchor.evaluate",
            json!([
                {
                    "interpreter": "example.grid2d.absoluteMaxV1",
                    "version": 1,
                    "capture": {
                        "selection": { "row": 0, "col": 0, "height": 1, "width": 1 },
                        "support": { "row": 0, "col": 0, "height": 1, "width": 1 },
                        "reference": [[10]], "tolerance": 0, "radius": 0
                    }
                },
                { "grid": "not a grid", "alignments": null }
            ]),
        ),
        (
            "NeumeCore.Instances.GridAnchor.evaluate",
            json!([
                {
                    "interpreter": "example.grid2d.absoluteMaxV1",
                    "version": 1,
                    "capture": {
                        "selection": { "row": 0, "col": 0, "height": 1, "width": 1 },
                        "support": { "row": 0, "col": 0, "height": 1, "width": 1 },
                        "reference": [[10]], "tolerance": 0, "radius": 0
                    }
                },
                { "grid": [[10]], "alignments": [{ "rowShift": 0 }] }
            ]),
        ),
        (
            "NeumeCore.Instances.GridAnchor.evaluateWith",
            json!(["empty", {}, {}]),
        ),
        (
            "NeumeCore.Instances.GridAnchor.evaluateWith",
            json!([1, {}, {}]),
        ),
        (
            "NeumeCore.Instances.GridAnchor.renderDelta",
            json!([
                {
                    "interpreter": "example.grid2d.absoluteMaxV1",
                    "version": 1,
                    "capture": {
                        "selection": { "row": 0, "col": 0, "height": 1, "width": 1 },
                        "support": { "row": 0, "col": 0, "height": 1, "width": 1 },
                        "reference": [[10]], "tolerance": 0, "radius": 0
                    }
                },
                { "height": 1, "width": 1 },
                { "grid": [[10]], "alignments": [] }
            ]),
        ),
        (
            "NeumeCore.Instances.GridAnchor.renderDelta",
            json!([
                {
                    "interpreter": "example.grid2d.absoluteMaxV1",
                    "version": 1,
                    "capture": {
                        "selection": { "row": 0, "col": 0, "height": 1, "width": 1 },
                        "support": { "row": 0, "col": 0, "height": 1, "width": 1 },
                        "reference": [[10]], "tolerance": 0, "radius": 0
                    }
                },
                { "height": 1, "width": 1, "delta": { "num": 1 } },
                { "grid": [[10]], "alignments": [] }
            ]),
        ),
        ("NeumeCore.History.run", json!([{}, {}, null, null])),
        (
            "NeumeCore.History.run",
            json!([
                {
                    "nodes": [],
                    "cursor": 0,
                    "seq": 0,
                    "rootSeq": 0,
                    "checkpointInterval": 2,
                    "maxEdges": 16
                },
                null,
                null,
                null
            ]),
        ),
        (
            "NeumeCore.History.run",
            json!([
                {
                    "nodes": [[0, {
                        "parent": null,
                        "record": null,
                        "checkpoint": {
                            "intent": null, "grid": [], "anchor": null,
                            "generation": 0, "citations": []
                        },
                        "label": null
                    }]],
                    "cursor": 0,
                    "seq": 0,
                    "rootSeq": 0,
                    "present": {
                        "intent": null, "grid": [], "anchor": null,
                        "generation": 0, "citations": []
                    },
                    "checkpointInterval": 2,
                    "maxEdges": 16
                },
                { "$tag": "GridCommand.notACommand", "$args": [] },
                null,
                null
            ]),
        ),
        (
            "NeumeCore.History.run",
            json!([
                {
                    "nodes": [[0, {
                        "parent": null,
                        "record": null,
                        "checkpoint": {
                            "intent": null, "grid": [], "anchor": null,
                            "generation": 0, "citations": []
                        },
                        "label": null
                    }]],
                    "cursor": 0,
                    "seq": 0,
                    "rootSeq": 0,
                    "present": {
                        "intent": null, "grid": [], "anchor": null,
                        "generation": 0, "citations": []
                    },
                    "checkpointInterval": 2,
                    "maxEdges": 16
                },
                { "$tag": "_private.NeumeCore.Checks.GridAnchorChecks.0.NeumeCore.Instances.GridAnchorChecks.GridCommand.capture", "$args": [] },
                null,
                null
            ]),
        ),
        ("NeumeCore.History.undo", json!({ "nodes": [] })),
        (
            "NeumeCore.History.restore",
            json!({ "nodes": "not nodes", "cursor": 0, "seq": 0, "rootSeq": 0 }),
        ),
        ("NeumeCore.History.notAnOp", json!([])),
    ];
    for (op, args) in cases {
        assert!(
            call(op, &args).is_err(),
            "malformed input must be rejected explicitly: {op} {args}"
        );
    }
}
