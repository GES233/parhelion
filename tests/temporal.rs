mod common;

use common::*;
use parhelion::temporal::{
    anchor::{Anchor, Metric, Ordinal, ProjectError, Relative},
    space::{Entry, LogError, SpaceError},
    transport::{Error as TransportError, TransportResult, UndefinedReason},
    warp::{Piece, Warp},
};
use serde_json::{Map, Value, json};

const TICKS: &str =
    "_private.NeumeCore.Checks.TemporalChecks.0.NeumeCore.TemporalChecks.CoordTag.ticks";
const FRAMES: &str =
    "_private.NeumeCore.Checks.TemporalChecks.0.NeumeCore.TemporalChecks.CoordTag.frames";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CoordTag {
    Ticks,
    Frames,
}

type TestAnchor = Anchor<String, CoordTag>;
type TestTransportResult = TransportResult<String, CoordTag>;

fn bool_value(value: &Value) -> Result<bool, String> {
    if let Some(value) = value.as_bool() {
        return Ok(value);
    }
    match tagged(value)? {
        ("true", []) => Ok(true),
        ("false", []) => Ok(false),
        (name, _) => Err(format!("expected Bool, got tag `{name}`")),
    }
}

fn space_error_json(error: &SpaceError<String>) -> Value {
    let (name, args) = match error {
        SpaceError::DuplicateIds => ("duplicateIds", vec![]),
        SpaceError::DuplicateId(id) => ("duplicateId", vec![json!(id)]),
        SpaceError::IdReused(id) => ("idReused", vec![json!(id)]),
        SpaceError::UnknownId(id) => ("unknownId", vec![json!(id)]),
        SpaceError::SplitTrivial => ("splitTrivial", vec![]),
        SpaceError::SplitIdentity => ("splitIdentity", vec![]),
        SpaceError::SplitDuplicateChildren => ("splitDuplicateChildren", vec![]),
        SpaceError::MergeTrivial => ("mergeTrivial", vec![]),
        SpaceError::MergeInto => ("mergeInto", vec![]),
        SpaceError::MergeDuplicateIds => ("mergeDuplicateIds", vec![]),
        SpaceError::MergeNotAdjacent => ("mergeNotAdjacent", vec![]),
        SpaceError::MoveSelf => ("moveSelf", vec![]),
        SpaceError::InvalidSpan => ("invalidSpan", vec![]),
    };
    tag(&format!("NeumeCore.SpaceError.{name}"), args)
}

fn log_error_json(error: &LogError) -> Value {
    match error {
        LogError::FutureVersion(version) => tag(
            "NeumeCore.LogError.futureVersion",
            vec![Value::from(*version)],
        ),
        LogError::LogTruncated => tag("NeumeCore.LogError.logTruncated", vec![]),
    }
}

fn coord_tag(value: &Value) -> Result<CoordTag, String> {
    match tagged(value)? {
        (TICKS, []) => Ok(CoordTag::Ticks),
        (FRAMES, []) => Ok(CoordTag::Frames),
        (name, _) => Err(format!("unknown CoordTag constructor: `{name}`")),
    }
}

fn coord_tag_json(value: CoordTag) -> Value {
    tag(
        match value {
            CoordTag::Ticks => TICKS,
            CoordTag::Frames => FRAMES,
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
        "adjacent": ordinal.adjacent,
        "atVersion": ordinal.at_version,
    })
}

fn metric_value(value: &Value) -> Result<Metric<CoordTag>, String> {
    let fields = object(value)?;
    Ok(Metric {
        coord: coord_tag(required(fields, "coord")?)?,
        start: coord_value(required(fields, "start")?)?,
        stop: coord_value(required(fields, "stop")?)?,
        at_version: version(required(fields, "atVersion")?)?,
    })
}

fn metric_json(metric: &Metric<CoordTag>) -> Value {
    let mut fields = Map::new();
    fields.insert("coord".into(), coord_tag_json(metric.coord));
    fields.insert("start".into(), coord_json(&metric.start));
    fields.insert("stop".into(), coord_json(&metric.stop));
    fields.insert("atVersion".into(), Value::from(metric.at_version));
    Value::Object(fields)
}

fn relative_value(value: &Value) -> Result<Relative<String>, String> {
    let fields = object(value)?;
    Ok(Relative {
        reference: string(required(fields, "ref")?)?,
        from_offset: coord_value(required(fields, "fromOffset")?)?,
        to_offset: coord_value(required(fields, "toOffset")?)?,
        at_version: version(required(fields, "atVersion")?)?,
    })
}

fn relative_json(relative: &Relative<String>) -> Value {
    let mut fields = Map::new();
    fields.insert("ref".into(), json!(relative.reference));
    fields.insert("fromOffset".into(), coord_json(&relative.from_offset));
    fields.insert("toOffset".into(), coord_json(&relative.to_offset));
    fields.insert("atVersion".into(), Value::from(relative.at_version));
    Value::Object(fields)
}

fn anchor(value: &Value) -> Result<TestAnchor, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.Anchor.ordinal" => {
            let [value] = tagged_arguments(value, name)?;
            Ok(Anchor::Ordinal(ordinal(value)?))
        }
        "NeumeCore.Anchor.metric" => {
            let [value] = tagged_arguments(value, name)?;
            Ok(Anchor::Metric(metric_value(value)?))
        }
        "NeumeCore.Anchor.relative" => {
            let [value] = tagged_arguments(value, name)?;
            Ok(Anchor::Relative(relative_value(value)?))
        }
        _ => Err(format!("unknown Anchor constructor: `{name}`")),
    }
}

fn anchor_json(anchor: &TestAnchor) -> Value {
    match anchor {
        Anchor::Ordinal(ordinal) => tag("NeumeCore.Anchor.ordinal", vec![ordinal_json(ordinal)]),
        Anchor::Metric(metric) => tag("NeumeCore.Anchor.metric", vec![metric_json(metric)]),
        Anchor::Relative(relative) => {
            tag("NeumeCore.Anchor.relative", vec![relative_json(relative)])
        }
    }
}

fn project_error_json(error: &ProjectError<String>) -> Value {
    match error {
        ProjectError::UnknownId(id) => {
            tag("NeumeCore.Anchor.ProjectError.unknownId", vec![json!(id)])
        }
        ProjectError::InvalidInterval => {
            tag("NeumeCore.Anchor.ProjectError.invalidInterval", vec![])
        }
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

fn transport_result_json(result: &TestTransportResult) -> Value {
    match result {
        TransportResult::Ok(anchor) => {
            tag("NeumeCore.Transport.Result.ok", vec![anchor_json(anchor)])
        }
        TransportResult::Clip { covered, lost } => tag(
            "NeumeCore.Transport.Result.clip",
            vec![
                Value::Array(covered.iter().map(metric_json).collect()),
                Value::Array(lost.iter().map(interval_json).collect()),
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

fn transport_error_json<ProviderError>(
    error: &TransportError<String, ProviderError>,
    provider_reason: impl Fn(&ProviderError) -> Value,
) -> Value {
    let (name, args) = match error {
        TransportError::FutureVersion(version) => ("futureVersion", vec![Value::from(*version)]),
        TransportError::LogTruncated => ("logTruncated", vec![]),
        TransportError::UnknownRef(id) => ("unknownRef", vec![json!(id)]),
        TransportError::Provider(reason) => ("provider", vec![provider_reason(reason)]),
        TransportError::WarpProviderRequired => ("warpProviderRequired", vec![]),
        TransportError::InvalidInterval => ("invalidInterval", vec![]),
        TransportError::InvalidLog => ("invalidLog", vec![]),
    };
    tag(&format!("NeumeCore.Transport.Error.{name}"), args)
}

fn integer_coord(value: i64) -> parhelion::temporal::coord::Coord {
    parhelion::temporal::coord::Coord::from_integer(value.into())
}

fn piece(old_start: i64, old_stop: i64, new_start: i64, new_stop: i64) -> Piece {
    Piece {
        old_start: integer_coord(old_start),
        old_stop: integer_coord(old_stop),
        new_start: integer_coord(new_start),
        new_stop: integer_coord(new_stop),
    }
}

fn pieces(values: &[[i64; 4]]) -> Warp {
    Warp::Pieces(
        values
            .iter()
            .map(|[old_start, old_stop, new_start, new_stop]| {
                piece(*old_start, *old_stop, *new_start, *new_stop)
            })
            .collect(),
    )
}

fn provider(
    name: &str,
) -> Result<impl FnMut(&CoordTag, &Entry<String>) -> Result<Warp, String>, String> {
    match name {
        "identityProvider"
        | "pairProvider"
        | "singleProvider:warpJ"
        | "singleProvider:warpG"
        | "rejectingProvider:ordinal provider called"
        | "rejectingProvider:relative provider called"
        | "rejectingProvider:unexpected provider call"
        | "rejectingProvider:provider must not be called"
        | "rejectingProvider:warp unavailable" => {}
        _ => return Err(format!("unknown provider fixture: {name}")),
    }
    let name = name.to_owned();
    Ok(move |coord: &CoordTag, entry: &Entry<String>| {
        if let Some(reason) = name.strip_prefix("rejectingProvider:") {
            return Err(reason.to_owned());
        }
        if *coord != CoordTag::Ticks {
            return Err("unexpected coordinate tag".to_owned());
        }
        match name.as_str() {
            "identityProvider" => Ok(Warp::Identity),
            "pairProvider" => match entry.0 {
                1 => Ok(pieces(&[[0, 2, 0, 4]])),
                2 => Ok(pieces(&[[2, 6, 10, 18]])),
                version => Err(format!("unexpected entry version {version}")),
            },
            "singleProvider:warpJ" | "singleProvider:warpG" if entry.0 == 1 => {
                if name == "singleProvider:warpJ" {
                    Ok(pieces(&[[0, 1, 0, 2], [1, 3, 5, 7]]))
                } else {
                    Ok(pieces(&[[0, 1, 10, 11], [2, 3, 20, 21]]))
                }
            }
            "singleProvider:warpJ" | "singleProvider:warpG" => {
                Err(format!("unexpected entry version {}", entry.0))
            }
            _ => unreachable!("provider fixture was validated above"),
        }
    })
}

fn host_span(id: &str) -> Option<parhelion::temporal::warp::Interval> {
    match id {
        "host" => Some((integer_coord(10), integer_coord(20))),
        "ignored-stop" => Some((integer_coord(10), integer_coord(5))),
        _ => None,
    }
}

fn call(op: &str, value: &Value) -> Result<Value, String> {
    match op {
        "NeumeCore.Space.new" => match TestSpace::new(id_list(value)?) {
            Ok(space) => Ok(json!({ "ok": space_json(&space) })),
            Err(error) => Ok(json!({ "error": space_error_json(&error) })),
        },
        "NeumeCore.Space.applyOp" => {
            let [space_value, op_value_arg] = arguments(value)?;
            match space(space_value)?.apply_op(&op_value(op_value_arg)?) {
                Ok(space) => Ok(json!({ "ok": space_json(&space) })),
                Err(error) => Ok(json!({ "error": space_error_json(&error) })),
            }
        }
        "NeumeCore.Space.applyBatch" => {
            let [space_value, ops] = arguments(value)?;
            let ops = array(ops)?
                .iter()
                .map(op_value)
                .collect::<Result<Vec<_>, _>>()?;
            match space(space_value)?.apply_batch(&ops) {
                Ok(space) => Ok(json!({ "ok": space_json(&space) })),
                Err(error) => Ok(json!({ "error": space_error_json(&error) })),
            }
        }
        "NeumeCore.Space.member" => {
            let [space_value, id] = arguments(value)?;
            Ok(Value::Bool(space(space_value)?.member(&string(id)?)))
        }
        "NeumeCore.Space.logFrom" => {
            let [space_value, from_version] = arguments(value)?;
            match space(space_value)?.log_from(version(from_version)?) {
                Ok(entries) => Ok(json!({
                    "ok": entries.iter().map(entry_json).collect::<Vec<_>>()
                })),
                Err(error) => Ok(json!({ "error": log_error_json(&error) })),
            }
        }
        "NeumeCore.Space.truncate" => {
            let [space_value, oldest_live_version] = arguments(value)?;
            Ok(space_json(
                &space(space_value)?.truncate(version(oldest_live_version)?),
            ))
        }
        "NeumeCore.Anchor.project" => {
            let [anchor, coord] = arguments(value)?;
            let anchor = relative_value(anchor)?;
            let coord = coord_tag(coord)?;
            match anchor.project(coord, |id| host_span(id)) {
                Ok(metric) => Ok(json!({ "ok": metric_json(&metric) })),
                Err(error) => Ok(json!({ "error": project_error_json(&error) })),
            }
        }
        "NeumeCore.Transport.transport" => {
            let [anchor_value, space_value, provider_name] = arguments(value)?;
            let provider_name = string(provider_name)?;
            match parhelion::temporal::transport::transport(
                &anchor(anchor_value)?,
                &space(space_value)?,
                provider(&provider_name)?,
            ) {
                Ok(result) => Ok(json!({ "ok": transport_result_json(&result) })),
                Err(error) => Ok(json!({
                    "error": transport_error_json(&error, |reason| Value::String(reason.clone()))
                })),
            }
        }
        "NeumeCore.Transport.transportNoProvider" => {
            let [anchor_value, space_value] = arguments(value)?;
            match parhelion::temporal::transport::transport_no_provider(
                &anchor(anchor_value)?,
                &space(space_value)?,
            ) {
                Ok(result) => Ok(json!({ "ok": transport_result_json(&result) })),
                Err(error) => Ok(json!({
                    "error": transport_error_json(&error, |()| Value::Null)
                })),
            }
        }
        "NeumeCore.Transport.foldWarp" => {
            let [coord, space_value, from_version, provider_name] = arguments(value)?;
            let provider_name = string(provider_name)?;
            match parhelion::temporal::transport::fold_warp(
                &coord_tag(coord)?,
                &space(space_value)?,
                version(from_version)?,
                provider(&provider_name)?,
            ) {
                Ok(warp) => Ok(json!({ "ok": warp_json(&warp) })),
                Err(error) => Ok(json!({
                    "error": transport_error_json(&error, |reason| Value::String(reason.clone()))
                })),
            }
        }
        _ => Err(format!("unsupported op `{op}`")),
    }
}

#[test]
fn temporal_vectors_pass() {
    let (op_count, trace_count) = replay_suite("Temporal", 95, call);
    assert_eq!((op_count, trace_count), (83, 12));
    eprintln!("Temporal: 95/95 vectors passed (83 op, 12 trace)");
}
