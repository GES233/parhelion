mod common;

use common::*;
use parhelion::{
    editing::warp_provider::{
        self, CoordDomain, FrameContext, TempoPair, TempoStep, TrackSpans, WarpConstructionError,
        WarpProviderError,
    },
    temporal::{
        anchor::{Anchor, Metric, Ordinal, Relative},
        space::Version,
        transport::{self, Error as TransportError, TransportResult, UndefinedReason},
        warp::Warp,
    },
};
use serde_json::{Map, Value, json};

type TestAnchor = Anchor<String, CoordDomain>;
type TestTransportResult = TransportResult<String, CoordDomain>;

fn coord_domain(value: &Value) -> Result<CoordDomain, String> {
    match tagged(value)? {
        ("NeumeCore.CoordDomain.tick", []) => Ok(CoordDomain::Tick),
        ("NeumeCore.CoordDomain.frame", []) => Ok(CoordDomain::Frame),
        (name, _) => Err(format!("unknown CoordDomain constructor: `{name}`")),
    }
}

fn coord_domain_json(value: CoordDomain) -> Value {
    tag(
        match value {
            CoordDomain::Tick => "NeumeCore.CoordDomain.tick",
            CoordDomain::Frame => "NeumeCore.CoordDomain.frame",
        },
        vec![],
    )
}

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

fn metric_value(value: &Value) -> Result<Metric<CoordDomain>, String> {
    let fields = object(value)?;
    Ok(Metric {
        coord: coord_domain(required(fields, "coord")?)?,
        start: coord_value(required(fields, "start")?)?,
        stop: coord_value(required(fields, "stop")?)?,
        at_version: version(required(fields, "atVersion")?)?,
    })
}

fn metric_json(metric: &Metric<CoordDomain>) -> Value {
    let mut fields = Map::new();
    fields.insert("coord".into(), coord_domain_json(metric.coord));
    fields.insert("start".into(), coord_json(&metric.start));
    fields.insert("stop".into(), coord_json(&metric.stop));
    fields.insert("atVersion".into(), Value::from(metric.at_version));
    Value::Object(fields)
}

fn metrics(value: &Value) -> Result<Vec<Metric<CoordDomain>>, String> {
    array(value)?.iter().map(metric_value).collect()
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

fn track_spans(value: &Value) -> Result<TrackSpans<String>, String> {
    array(value)?
        .iter()
        .map(|snapshot| {
            let [version, spans] = arguments(snapshot)?;
            let spans = array(spans)?
                .iter()
                .map(|span| {
                    let [id, start, stop] = arguments(span)?;
                    Ok((string(id)?, (coord_value(start)?, coord_value(stop)?)))
                })
                .collect::<Result<Vec<_>, String>>()?;
            Ok((self::version(version)?, spans))
        })
        .collect()
}

fn ops(value: &Value) -> Result<Vec<parhelion::temporal::op::Op<String>>, String> {
    array(value)?.iter().map(op_value).collect()
}

fn nat(value: &Value) -> Result<u64, String> {
    value
        .as_u64()
        .ok_or_else(|| format!("expected nonnegative integer, got {value}"))
}

fn tempo_steps(value: &Value) -> Result<Vec<TempoStep>, String> {
    array(value)?
        .iter()
        .map(|step| {
            let [tick, milli] = arguments(step)?;
            Ok((nat(tick)?, nat(milli)?))
        })
        .collect()
}

fn optional_tempo_steps(value: &Value) -> Result<Option<Vec<TempoStep>>, String> {
    if value.is_null() {
        Ok(None)
    } else {
        tempo_steps(value).map(Some)
    }
}

fn optional_tempo_pair(value: &Value) -> Result<Option<TempoPair>, String> {
    if value.is_null() {
        return Ok(None);
    }
    let [old, new] = arguments(value)?;
    Ok(Some((tempo_steps(old)?, tempo_steps(new)?)))
}

fn frame_context(
    value: &Value,
) -> Result<FrameContext<impl Fn(Version) -> Option<TempoPair>>, String> {
    let [tempo_pair, frame_rate, tpqn] = arguments(value)?;
    let tempo_pair = optional_tempo_pair(tempo_pair)?;
    Ok(FrameContext {
        tempo_pair_at: move |_| tempo_pair.clone(),
        frame_rate: coord_value(frame_rate)?,
        tpqn: nat(tpqn)?,
    })
}

fn construction_error_json(error: &WarpConstructionError) -> Value {
    let (name, args) = match error {
        WarpConstructionError::Assembly(error) => ("assembly", vec![assembly_error_json(*error)]),
        WarpConstructionError::MissingTempoEvents => ("missingTempoEvents", vec![]),
        WarpConstructionError::InvalidTempoSteps => ("invalidTempoSteps", vec![]),
        WarpConstructionError::InvalidFrameRate => ("invalidFrameRate", vec![]),
    };
    tag(&format!("NeumeCore.WarpConstructionError.{name}"), args)
}

fn provider_error_json(error: &WarpProviderError) -> Value {
    match error {
        WarpProviderError::ConstructionFailed(error) => tag(
            "NeumeCore.WarpProviderError.constructionFailed",
            vec![construction_error_json(error)],
        ),
        WarpProviderError::WarpProviderRequired => {
            tag("NeumeCore.WarpProviderError.warpProviderRequired", vec![])
        }
    }
}

fn construction_result_json(result: Result<Warp, WarpConstructionError>) -> Value {
    match result {
        Ok(warp) => json!({ "ok": warp_json(&warp) }),
        Err(error) => json!({ "error": construction_error_json(&error) }),
    }
}

fn provider_result_json(result: Result<Warp, WarpProviderError>) -> Value {
    match result {
        Ok(warp) => json!({ "ok": warp_json(&warp) }),
        Err(error) => json!({ "error": provider_error_json(&error) }),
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

fn transport_error_json(error: &TransportError<String, WarpProviderError>) -> Value {
    let (name, args) = match error {
        TransportError::FutureVersion(version) => ("futureVersion", vec![Value::from(*version)]),
        TransportError::LogTruncated => ("logTruncated", vec![]),
        TransportError::UnknownRef(id) => ("unknownRef", vec![json!(id)]),
        TransportError::Provider(reason) => ("provider", vec![provider_error_json(reason)]),
        TransportError::WarpProviderRequired => ("warpProviderRequired", vec![]),
        TransportError::InvalidInterval => ("invalidInterval", vec![]),
        TransportError::InvalidLog => ("invalidLog", vec![]),
    };
    tag(&format!("NeumeCore.Transport.Error.{name}"), args)
}

fn call(op: &str, value: &Value) -> Result<Value, String> {
    match op {
        "NeumeCore.WarpProvider.tick" => {
            let [spans, anchors, coord, version, ops_value] = arguments(value)?;
            let spans = track_spans(spans)?;
            let anchors = metrics(anchors)?;
            let coord = coord_domain(coord)?;
            let entry = (self::version(version)?, ops(ops_value)?);
            let mut provider = warp_provider::tick(&spans, &anchors);
            Ok(provider_result_json(provider(&coord, &entry)))
        }
        "NeumeCore.WarpProvider.frameOverTick" => {
            let [spans, anchors, context, coord, version, ops_value] = arguments(value)?;
            let spans = track_spans(spans)?;
            let anchors = metrics(anchors)?;
            let context = frame_context(context)?;
            let coord = coord_domain(coord)?;
            let entry = (self::version(version)?, ops(ops_value)?);
            let mut provider = warp_provider::frame_over_tick(&spans, &anchors, &context);
            Ok(provider_result_json(provider(&coord, &entry)))
        }
        "NeumeCore.WarpProvider.forCoord" => {
            let [
                coord,
                spans,
                anchors,
                context,
                requested,
                version,
                ops_value,
            ] = arguments(value)?;
            let coord = coord_domain(coord)?;
            let spans = track_spans(spans)?;
            let anchors = metrics(anchors)?;
            let context = if context.is_null() {
                None
            } else {
                Some(frame_context(context)?)
            };
            let requested = coord_domain(requested)?;
            let entry = (self::version(version)?, ops(ops_value)?);
            let mut provider = warp_provider::for_coord(coord, &spans, &anchors, context.as_ref());
            Ok(provider_result_json(provider(&requested, &entry)))
        }
        "NeumeCore.WarpProvider.tempoShift" => {
            let [old, new, frame_rate, tpqn, anchors] = arguments(value)?;
            let old = optional_tempo_steps(old)?;
            let new = optional_tempo_steps(new)?;
            Ok(construction_result_json(warp_provider::tempo_shift(
                old.as_deref(),
                new.as_deref(),
                &coord_value(frame_rate)?,
                nat(tpqn)?,
                &metrics(anchors)?,
            )))
        }
        "NeumeCore.WarpProvider.supportedCoords" => {
            if !value.is_null() {
                return Err(format!("expected unit arguments, got {value}"));
            }
            Ok(Value::Array(
                warp_provider::supported_coords()
                    .into_iter()
                    .map(coord_domain_json)
                    .collect(),
            ))
        }
        "NeumeCore.Warp.evalAt" => {
            let [warp_value, coord] = arguments(value)?;
            let result = warp(warp_value)?.eval_at(&coord_value(coord)?);
            Ok(result.as_ref().map_or(Value::Null, coord_json))
        }
        "NeumeCore.Warp.mapInterval" => {
            let [warp_value, start, stop] = arguments(value)?;
            let result = warp(warp_value)?.map_interval(&coord_value(start)?, &coord_value(stop)?);
            Ok(match result {
                Ok(coverage) => json!({ "ok": coverage_json(&coverage) }),
                Err(error) => json!({ "error": interval_error_json(error) }),
            })
        }
        "NeumeCore.Transport.transport" => {
            let [anchor_value, space_value, spans, anchors] = arguments(value)?;
            let anchor = anchor(anchor_value)?;
            let space = space(space_value)?;
            let spans = track_spans(spans)?;
            let anchors = metrics(anchors)?;
            let provider = warp_provider::for_coord(
                CoordDomain::Tick,
                &spans,
                &anchors,
                None::<&FrameContext<fn(Version) -> Option<TempoPair>>>,
            );
            Ok(match transport::transport(&anchor, &space, provider) {
                Ok(result) => json!({ "ok": transport_result_json(&result) }),
                Err(error) => json!({ "error": transport_error_json(&error) }),
            })
        }
        _ => Err(format!("unsupported op `{op}`")),
    }
}

#[test]
fn warp_provider_vectors_pass() {
    let (op_count, trace_count) = replay_suite("WarpProvider", 48, call);
    assert_eq!((op_count, trace_count), (14, 34));
    eprintln!("WarpProvider: 48/48 vectors passed (14 op, 34 trace)");
}

#[test]
fn malformed_calls_are_rejected() {
    assert!(call("NeumeCore.WarpProvider.unknown", &Value::Null).is_err());
    assert!(call("NeumeCore.WarpProvider.tick", &json!([])).is_err());
    assert!(coord_domain(&json!({ "$tag": "NeumeCore.CoordDomain.unknown" })).is_err());
    assert!(op_value(&json!({ "$tag": "NeumeCore.Op.unknown" })).is_err());
}
