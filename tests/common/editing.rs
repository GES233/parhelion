use parhelion::{
    editing::{
        track::{
            DeadReason, Delta, EditPatch, SideChanges, Track, TrackElement, TrackError, TrackKind,
        },
        warp_provider::{
            CoordDomain, TempoStep, TrackSpans, WarpConstructionError, WarpProviderError,
        },
        workspace::{TimeSigEvent, TrackBatch, Workspace, WorkspaceError},
    },
    temporal::{
        anchor::{Anchor, Metric, Ordinal, Relative},
        op::Op,
        space::SpaceError,
        transport::{Error as TransportError, TransportResult, UndefinedReason},
        warp::{AssemblyError, Coverage},
    },
};
use serde_json::{Value, json};

pub use super::svs::{bool_value, optional_string, unit};
use super::{
    arguments, array, assembly_error_json, coord_json, coord_value, coverage_json, id_list,
    interval_json, object, op_json, op_value, required, space, space_json, string, tag, tagged,
    tagged_arguments, version,
};

pub type TrackValue<Meta, Extras> = Track<String, Meta, Extras, String>;

pub trait TrackMeta: Sized {
    fn decode(value: &Value) -> Result<Self, String>;
    fn encode(&self) -> Value;
}

impl TrackMeta for String {
    fn decode(value: &Value) -> Result<Self, String> {
        super::string(value)
    }

    fn encode(&self) -> Value {
        json!(self)
    }
}

impl TrackMeta for () {
    fn decode(value: &Value) -> Result<Self, String> {
        unit(value)
    }

    fn encode(&self) -> Value {
        Value::Null
    }
}

pub fn nat(value: &Value) -> Result<u64, String> {
    value
        .as_u64()
        .ok_or_else(|| format!("expected nonnegative integer, got {value}"))
}

pub fn coord_domain(value: &Value) -> Result<CoordDomain, String> {
    match tagged(value)? {
        ("NeumeCore.CoordDomain.tick", []) => Ok(CoordDomain::Tick),
        ("NeumeCore.CoordDomain.frame", []) => Ok(CoordDomain::Frame),
        (name, _) => Err(format!("unknown CoordDomain constructor: `{name}`")),
    }
}

pub fn coord_domain_json(value: CoordDomain) -> Value {
    tag(
        match value {
            CoordDomain::Tick => "NeumeCore.CoordDomain.tick",
            CoordDomain::Frame => "NeumeCore.CoordDomain.frame",
        },
        vec![],
    )
}

pub fn ordinal(value: &Value) -> Result<Ordinal<String>, String> {
    let fields = object(value)?;
    Ok(Ordinal {
        refs: id_list(required(fields, "refs")?)?,
        adjacent: bool_value(required(fields, "adjacent")?)?,
        at_version: version(required(fields, "atVersion")?)?,
    })
}

pub fn ordinal_json(ordinal: &Ordinal<String>) -> Value {
    json!({
        "refs": ordinal.refs,
        "adjacent": ordinal.adjacent,
        "atVersion": ordinal.at_version,
    })
}

pub fn metric(value: &Value) -> Result<Metric<CoordDomain>, String> {
    let fields = object(value)?;
    Ok(Metric {
        coord: coord_domain(required(fields, "coord")?)?,
        start: coord_value(required(fields, "start")?)?,
        stop: coord_value(required(fields, "stop")?)?,
        at_version: version(required(fields, "atVersion")?)?,
    })
}

pub fn metric_json(metric: &Metric<CoordDomain>) -> Value {
    json!({
        "coord": coord_domain_json(metric.coord),
        "start": coord_json(&metric.start),
        "stop": coord_json(&metric.stop),
        "atVersion": metric.at_version,
    })
}

pub fn relative(value: &Value) -> Result<Relative<String>, String> {
    let fields = object(value)?;
    Ok(Relative {
        reference: string(required(fields, "ref")?)?,
        from_offset: coord_value(required(fields, "fromOffset")?)?,
        to_offset: coord_value(required(fields, "toOffset")?)?,
        at_version: version(required(fields, "atVersion")?)?,
    })
}

pub fn relative_json(relative: &Relative<String>) -> Value {
    json!({
        "ref": relative.reference,
        "fromOffset": coord_json(&relative.from_offset),
        "toOffset": coord_json(&relative.to_offset),
        "atVersion": relative.at_version,
    })
}

pub fn anchor(value: &Value) -> Result<Anchor<String, CoordDomain>, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.Anchor.ordinal" => {
            let [value] = tagged_arguments(value, name)?;
            Ok(Anchor::Ordinal(ordinal(value)?))
        }
        "NeumeCore.Anchor.metric" => {
            let [value] = tagged_arguments(value, name)?;
            Ok(Anchor::Metric(metric(value)?))
        }
        "NeumeCore.Anchor.relative" => {
            let [value] = tagged_arguments(value, name)?;
            Ok(Anchor::Relative(relative(value)?))
        }
        _ => Err(format!("unknown Anchor constructor: `{name}`")),
    }
}

pub fn anchor_json(anchor: &Anchor<String, CoordDomain>) -> Value {
    match anchor {
        Anchor::Ordinal(ordinal) => tag("NeumeCore.Anchor.ordinal", vec![ordinal_json(ordinal)]),
        Anchor::Metric(metric) => tag("NeumeCore.Anchor.metric", vec![metric_json(metric)]),
        Anchor::Relative(relative) => {
            tag("NeumeCore.Anchor.relative", vec![relative_json(relative)])
        }
    }
}

pub fn assembly_error(value: &Value) -> Result<AssemblyError, String> {
    match tagged(value)? {
        ("NeumeCore.AssemblyError.invalidSegment", []) => Ok(AssemblyError::InvalidSegment),
        ("NeumeCore.AssemblyError.segmentsOverlap", []) => Ok(AssemblyError::SegmentsOverlap),
        ("NeumeCore.AssemblyError.nonMonotone", []) => Ok(AssemblyError::NonMonotone),
        (name, _) => Err(format!("unknown AssemblyError constructor: `{name}`")),
    }
}

pub fn construction_error(value: &Value) -> Result<WarpConstructionError, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.WarpConstructionError.assembly" => {
            let [error] = tagged_arguments(value, name)?;
            Ok(WarpConstructionError::Assembly(assembly_error(error)?))
        }
        "NeumeCore.WarpConstructionError.missingTempoEvents" => {
            let [] = tagged_arguments(value, name)?;
            Ok(WarpConstructionError::MissingTempoEvents)
        }
        "NeumeCore.WarpConstructionError.invalidTempoSteps" => {
            let [] = tagged_arguments(value, name)?;
            Ok(WarpConstructionError::InvalidTempoSteps)
        }
        "NeumeCore.WarpConstructionError.invalidFrameRate" => {
            let [] = tagged_arguments(value, name)?;
            Ok(WarpConstructionError::InvalidFrameRate)
        }
        _ => Err(format!(
            "unknown WarpConstructionError constructor: `{name}`"
        )),
    }
}

pub fn construction_error_json(error: &WarpConstructionError) -> Value {
    let (name, args) = match error {
        WarpConstructionError::Assembly(error) => ("assembly", vec![assembly_error_json(*error)]),
        WarpConstructionError::MissingTempoEvents => ("missingTempoEvents", vec![]),
        WarpConstructionError::InvalidTempoSteps => ("invalidTempoSteps", vec![]),
        WarpConstructionError::InvalidFrameRate => ("invalidFrameRate", vec![]),
    };
    tag(&format!("NeumeCore.WarpConstructionError.{name}"), args)
}

pub fn provider_error(value: &Value) -> Result<WarpProviderError, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.WarpProviderError.constructionFailed" => {
            let [error] = tagged_arguments(value, name)?;
            Ok(WarpProviderError::ConstructionFailed(construction_error(
                error,
            )?))
        }
        "NeumeCore.WarpProviderError.warpProviderRequired" => {
            let [] = tagged_arguments(value, name)?;
            Ok(WarpProviderError::WarpProviderRequired)
        }
        _ => Err(format!("unknown WarpProviderError constructor: `{name}`")),
    }
}

pub fn provider_error_json(error: &WarpProviderError) -> Value {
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

pub fn coverage(value: &Value) -> Result<Coverage, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.Coverage.ok" => {
            let [interval] = tagged_arguments(value, name)?;
            Ok(Coverage::Ok(super::interval(interval)?))
        }
        "NeumeCore.Coverage.clip" => {
            let [covered, lost] = tagged_arguments(value, name)?;
            Ok(Coverage::Clip {
                covered: array(covered)?
                    .iter()
                    .map(super::interval)
                    .collect::<Result<Vec<_>, _>>()?,
                lost: array(lost)?
                    .iter()
                    .map(super::interval)
                    .collect::<Result<Vec<_>, _>>()?,
            })
        }
        "NeumeCore.Coverage.undefined" => {
            let [] = tagged_arguments(value, name)?;
            Ok(Coverage::Undefined)
        }
        _ => Err(format!("unknown Coverage constructor: `{name}`")),
    }
}

pub fn undefined_reason(value: &Value) -> Result<UndefinedReason<String>, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.Transport.UndefinedReason.deleted" => {
            let [id] = tagged_arguments(value, name)?;
            Ok(UndefinedReason::Deleted(string(id)?))
        }
        "NeumeCore.Transport.UndefinedReason.boundaryMerged" => {
            let [] = tagged_arguments(value, name)?;
            Ok(UndefinedReason::BoundaryMerged)
        }
        "NeumeCore.Transport.UndefinedReason.adjacencyBroken" => {
            let [] = tagged_arguments(value, name)?;
            Ok(UndefinedReason::AdjacencyBroken)
        }
        "NeumeCore.Transport.UndefinedReason.outsideWarp" => {
            let [] = tagged_arguments(value, name)?;
            Ok(UndefinedReason::OutsideWarp)
        }
        _ => Err(format!(
            "unknown Transport.UndefinedReason constructor: `{name}`"
        )),
    }
}

pub fn undefined_reason_json(reason: &UndefinedReason<String>) -> Value {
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

pub fn transport_result(value: &Value) -> Result<TransportResult<String, CoordDomain>, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.Transport.Result.ok" => {
            let [value] = tagged_arguments(value, name)?;
            Ok(TransportResult::Ok(anchor(value)?))
        }
        "NeumeCore.Transport.Result.clip" => {
            let [covered, lost] = tagged_arguments(value, name)?;
            Ok(TransportResult::Clip {
                covered: array(covered)?
                    .iter()
                    .map(metric)
                    .collect::<Result<Vec<_>, _>>()?,
                lost: array(lost)?
                    .iter()
                    .map(super::interval)
                    .collect::<Result<Vec<_>, _>>()?,
            })
        }
        "NeumeCore.Transport.Result.ambiguous" => {
            let [candidates] = tagged_arguments(value, name)?;
            Ok(TransportResult::Ambiguous(
                array(candidates)?
                    .iter()
                    .map(anchor)
                    .collect::<Result<Vec<_>, _>>()?,
            ))
        }
        "NeumeCore.Transport.Result.undefined" => {
            let [reason] = tagged_arguments(value, name)?;
            Ok(TransportResult::Undefined(undefined_reason(reason)?))
        }
        _ => Err(format!("unknown Transport.Result constructor: `{name}`")),
    }
}

pub fn transport_result_json(result: &TransportResult<String, CoordDomain>) -> Value {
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

pub fn transport_error(value: &Value) -> Result<TransportError<String, WarpProviderError>, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.Transport.Error.futureVersion" => {
            let [version] = tagged_arguments(value, name)?;
            Ok(TransportError::FutureVersion(self::version(version)?))
        }
        "NeumeCore.Transport.Error.logTruncated" => {
            let [] = tagged_arguments(value, name)?;
            Ok(TransportError::LogTruncated)
        }
        "NeumeCore.Transport.Error.unknownRef" => {
            let [id] = tagged_arguments(value, name)?;
            Ok(TransportError::UnknownRef(string(id)?))
        }
        "NeumeCore.Transport.Error.provider" => {
            let [error] = tagged_arguments(value, name)?;
            Ok(TransportError::Provider(provider_error(error)?))
        }
        "NeumeCore.Transport.Error.warpProviderRequired" => {
            let [] = tagged_arguments(value, name)?;
            Ok(TransportError::WarpProviderRequired)
        }
        "NeumeCore.Transport.Error.invalidInterval" => {
            let [] = tagged_arguments(value, name)?;
            Ok(TransportError::InvalidInterval)
        }
        "NeumeCore.Transport.Error.invalidLog" => {
            let [] = tagged_arguments(value, name)?;
            Ok(TransportError::InvalidLog)
        }
        _ => Err(format!("unknown Transport.Error constructor: `{name}`")),
    }
}

pub fn transport_error_json(error: &TransportError<String, WarpProviderError>) -> Value {
    let (name, args) = match error {
        TransportError::FutureVersion(version) => ("futureVersion", vec![json!(version)]),
        TransportError::LogTruncated => ("logTruncated", vec![]),
        TransportError::UnknownRef(id) => ("unknownRef", vec![json!(id)]),
        TransportError::Provider(error) => ("provider", vec![provider_error_json(error)]),
        TransportError::WarpProviderRequired => ("warpProviderRequired", vec![]),
        TransportError::InvalidInterval => ("invalidInterval", vec![]),
        TransportError::InvalidLog => ("invalidLog", vec![]),
    };
    tag(&format!("NeumeCore.Transport.Error.{name}"), args)
}

pub fn dead_reason(value: &Value) -> Result<DeadReason, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.DeadReason.transportResult" => {
            let [result] = tagged_arguments(value, name)?;
            Ok(DeadReason::TransportResult(Box::new(transport_result(
                result,
            )?)))
        }
        "NeumeCore.DeadReason.transportError" => {
            let [error] = tagged_arguments(value, name)?;
            Ok(DeadReason::TransportError(transport_error(error)?))
        }
        "NeumeCore.DeadReason.echoMapResult" => {
            let [result] = tagged_arguments(value, name)?;
            Ok(DeadReason::EchoMapResult(Box::new(coverage(result)?)))
        }
        "NeumeCore.DeadReason.echoWarpFailed" => {
            let [error] = tagged_arguments(value, name)?;
            Ok(DeadReason::EchoWarpFailed(construction_error(error)?))
        }
        "NeumeCore.DeadReason.discarded" => {
            let [reason] = tagged_arguments(value, name)?;
            Ok(DeadReason::Discarded(string(reason)?))
        }
        _ => Err(format!("unknown DeadReason constructor: `{name}`")),
    }
}

pub fn dead_reason_json(reason: &DeadReason) -> Value {
    match reason {
        DeadReason::TransportResult(result) => tag(
            "NeumeCore.DeadReason.transportResult",
            vec![transport_result_json(result)],
        ),
        DeadReason::TransportError(error) => tag(
            "NeumeCore.DeadReason.transportError",
            vec![transport_error_json(error)],
        ),
        DeadReason::EchoMapResult(result) => tag(
            "NeumeCore.DeadReason.echoMapResult",
            vec![coverage_json(result)],
        ),
        DeadReason::EchoWarpFailed(error) => tag(
            "NeumeCore.DeadReason.echoWarpFailed",
            vec![construction_error_json(error)],
        ),
        DeadReason::Discarded(reason) => tag("NeumeCore.DeadReason.discarded", vec![json!(reason)]),
    }
}

pub fn patch(value: &Value) -> Result<EditPatch<String>, String> {
    let fields = object(value)?;
    Ok(EditPatch {
        id: optional_string(required(fields, "id")?)?,
        track_id: string(required(fields, "trackId")?)?,
        anchor: anchor(required(fields, "anchor")?)?,
        channel: string(required(fields, "channel")?)?,
        base_digest: string(required(fields, "baseDigest")?)?,
        anchor_version: nat(required(fields, "anchorVersion")?)?,
        payload: string(required(fields, "payload")?)?,
    })
}

pub fn patch_json(patch: &EditPatch<String>) -> Value {
    json!({
        "id": patch.id,
        "trackId": patch.track_id,
        "anchor": anchor_json(&patch.anchor),
        "channel": patch.channel,
        "baseDigest": patch.base_digest,
        "anchorVersion": patch.anchor_version,
        "payload": patch.payload,
    })
}

pub fn dead_patch(value: &Value) -> Result<(EditPatch<String>, DeadReason), String> {
    let [patch, reason] = arguments(value)?;
    Ok((self::patch(patch)?, dead_reason(reason)?))
}

pub fn dead_patch_json((patch, reason): &(EditPatch<String>, DeadReason)) -> Value {
    json!([patch_json(patch), dead_reason_json(reason)])
}

pub fn track_kind(value: &Value) -> Result<TrackKind, String> {
    match tagged(value)? {
        ("NeumeCore.TrackKind.vocal", []) => Ok(TrackKind::Vocal),
        ("NeumeCore.TrackKind.tempo", []) => Ok(TrackKind::Tempo),
        ("NeumeCore.TrackKind.audio", []) => Ok(TrackKind::Audio),
        (name, _) => Err(format!("unknown TrackKind constructor: `{name}`")),
    }
}

pub fn track_kind_json(kind: TrackKind) -> Value {
    tag(
        match kind {
            TrackKind::Vocal => "NeumeCore.TrackKind.vocal",
            TrackKind::Tempo => "NeumeCore.TrackKind.tempo",
            TrackKind::Audio => "NeumeCore.TrackKind.audio",
        },
        vec![],
    )
}

pub fn track_element(value: &Value) -> Result<TrackElement<String>, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.TrackElement.content" => {
            let [content] = tagged_arguments(value, name)?;
            Ok(TrackElement::Content(string(content)?))
        }
        "NeumeCore.TrackElement.tempo" => {
            let [milli] = tagged_arguments(value, name)?;
            Ok(TrackElement::Tempo(nat(milli)?))
        }
        _ => Err(format!("unknown TrackElement constructor: `{name}`")),
    }
}

pub fn track_element_json(element: &TrackElement<String>) -> Value {
    match element {
        TrackElement::Content(content) => {
            tag("NeumeCore.TrackElement.content", vec![json!(content)])
        }
        TrackElement::Tempo(milli) => tag("NeumeCore.TrackElement.tempo", vec![json!(milli)]),
    }
}

pub fn track_spans(value: &Value) -> Result<TrackSpans<String>, String> {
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

pub fn track_spans_json(spans: &TrackSpans<String>) -> Value {
    Value::Array(
        spans
            .iter()
            .map(|(version, spans)| {
                json!([
                    version,
                    spans
                        .iter()
                        .map(|(id, (start, stop))| {
                            json!([id, coord_json(start), coord_json(stop)])
                        })
                        .collect::<Vec<_>>()
                ])
            })
            .collect(),
    )
}

pub fn tempo_steps(value: &Value) -> Result<Vec<TempoStep>, String> {
    array(value)?
        .iter()
        .map(|step| {
            let [tick, milli] = arguments(step)?;
            Ok((nat(tick)?, nat(milli)?))
        })
        .collect()
}

pub fn time_sigs(value: &Value) -> Result<Vec<TimeSigEvent>, String> {
    array(value)?
        .iter()
        .map(|event| {
            let [bar, numerator, denominator] = arguments(event)?;
            Ok((nat(bar)?, (nat(numerator)?, nat(denominator)?)))
        })
        .collect()
}

pub fn time_sigs_json(events: &[TimeSigEvent]) -> Value {
    Value::Array(
        events
            .iter()
            .map(|(bar, (numerator, denominator))| json!([bar, numerator, denominator]))
            .collect(),
    )
}

pub fn delta_element(value: &Value) -> Result<Delta<TrackElement<String>>, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.Delta.upsert" => {
            let [element] = tagged_arguments(value, name)?;
            Ok(Delta::Upsert(track_element(element)?))
        }
        "NeumeCore.Delta.delete" => {
            let [] = tagged_arguments(value, name)?;
            Ok(Delta::Delete)
        }
        _ => Err(format!("unknown Delta constructor: `{name}`")),
    }
}

pub fn delta_element_json(delta: &Delta<TrackElement<String>>) -> Value {
    match delta {
        Delta::Upsert(element) => tag("NeumeCore.Delta.upsert", vec![track_element_json(element)]),
        Delta::Delete => tag("NeumeCore.Delta.delete", vec![]),
    }
}

pub fn delta_interval(value: &Value) -> Result<Delta<parhelion::temporal::warp::Interval>, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.Delta.upsert" => {
            let [span] = tagged_arguments(value, name)?;
            Ok(Delta::Upsert(super::interval(span)?))
        }
        "NeumeCore.Delta.delete" => {
            let [] = tagged_arguments(value, name)?;
            Ok(Delta::Delete)
        }
        _ => Err(format!("unknown Delta constructor: `{name}`")),
    }
}

pub fn delta_interval_json(delta: &Delta<parhelion::temporal::warp::Interval>) -> Value {
    match delta {
        Delta::Upsert(span) => tag("NeumeCore.Delta.upsert", vec![interval_json(span)]),
        Delta::Delete => tag("NeumeCore.Delta.delete", vec![]),
    }
}

pub fn side_changes(value: &Value) -> Result<SideChanges<String, String>, String> {
    let fields = object(value)?;
    Ok(SideChanges {
        elements: array(required(fields, "elements")?)?
            .iter()
            .map(|entry| {
                let [id, delta] = arguments(entry)?;
                Ok((string(id)?, delta_element(delta)?))
            })
            .collect::<Result<Vec<_>, String>>()?,
        span_snapshot: array(required(fields, "spanSnapshot")?)?
            .iter()
            .map(|entry| {
                let [id, delta] = arguments(entry)?;
                Ok((string(id)?, delta_interval(delta)?))
            })
            .collect::<Result<Vec<_>, String>>()?,
        patches_remove: id_list(required(fields, "patchesRemove")?)?,
        patches_add: array(required(fields, "patchesAdd")?)?
            .iter()
            .map(patch)
            .collect::<Result<Vec<_>, _>>()?,
    })
}

pub fn side_changes_json(changes: &SideChanges<String, String>) -> Value {
    json!({
        "elements": changes.elements.iter().map(|(id, delta)| {
            json!([id, delta_element_json(delta)])
        }).collect::<Vec<_>>(),
        "spanSnapshot": changes.span_snapshot.iter().map(|(id, delta)| {
            json!([id, delta_interval_json(delta)])
        }).collect::<Vec<_>>(),
        "patchesRemove": changes.patches_remove,
        "patchesAdd": changes.patches_add.iter().map(patch_json).collect::<Vec<_>>(),
    })
}

pub fn batches(value: &Value) -> Result<Vec<TrackBatch<String, String>>, String> {
    array(value)?
        .iter()
        .map(|batch| {
            let [track_id, ops, changes] = arguments(batch)?;
            Ok((
                string(track_id)?,
                array(ops)?
                    .iter()
                    .map(op_value)
                    .collect::<Result<Vec<Op<String>>, _>>()?,
                side_changes(changes)?,
            ))
        })
        .collect()
}

pub fn batches_json(batches: &[TrackBatch<String, String>]) -> Value {
    Value::Array(
        batches
            .iter()
            .map(|(track_id, ops, changes)| {
                json!([
                    track_id,
                    ops.iter().map(op_json).collect::<Vec<_>>(),
                    side_changes_json(changes)
                ])
            })
            .collect(),
    )
}

pub fn space_error_json(error: &SpaceError<String>) -> Value {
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

pub fn track_error_json(error: &TrackError) -> Value {
    let (name, args) = match error {
        TrackError::DuplicateTrackIds => ("duplicateTrackIds", vec![]),
        TrackError::ElementsTableMismatch => ("elementsTableMismatch", vec![]),
        TrackError::SpansTableMismatch => ("spansTableMismatch", vec![]),
        TrackError::InvalidTrackSpan { id, span } => {
            ("invalidTrackSpan", vec![json!(id), interval_json(span)])
        }
        TrackError::MissingPatchId => ("missingPatchId", vec![]),
        TrackError::DuplicatePatchId(id) => ("duplicatePatchId", vec![json!(id)]),
        TrackError::PatchTrackMismatch { expected, actual } => {
            ("patchTrackMismatch", vec![json!(expected), json!(actual)])
        }
        TrackError::UnregisteredPatchId(id) => ("unregisteredPatchId", vec![json!(id)]),
    };
    tag(&format!("NeumeCore.TrackError.{name}"), args)
}

pub fn workspace_error_json(error: &WorkspaceError) -> Value {
    let (name, args) = match error {
        WorkspaceError::InvalidTpqn(tpqn) => ("invalidTpqn", vec![json!(tpqn)]),
        WorkspaceError::InvalidFrameRate(rate) => ("invalidFrameRate", vec![coord_json(rate)]),
        WorkspaceError::InvalidTimeSigs => ("invalidTimeSigs", vec![]),
        WorkspaceError::GlobalIdReserved(id) => ("globalIdReserved", vec![json!(id)]),
        WorkspaceError::TrackIdTaken(id) => ("trackIdTaken", vec![json!(id)]),
        WorkspaceError::TrackIdRetired(id) => ("trackIdRetired", vec![json!(id)]),
        WorkspaceError::UnregisteredTrackId(id) => ("unregisteredTrackId", vec![json!(id)]),
        WorkspaceError::TempoTrackInTracks(id) => ("tempoTrackInTracks", vec![json!(id)]),
        WorkspaceError::InvalidGlobalTrack(key, id) => {
            ("invalidGlobalTrack", vec![json!(key), json!(id)])
        }
        WorkspaceError::InvalidTempoTrack(kind) => {
            ("invalidTempoTrack", vec![track_kind_json(*kind)])
        }
        WorkspaceError::DuplicateTrackKey(id) => ("duplicateTrackKey", vec![json!(id)]),
        WorkspaceError::GlobalTrackImmutable(id) => ("globalTrackImmutable", vec![json!(id)]),
        WorkspaceError::UnknownTrack(id) => ("unknownTrack", vec![json!(id)]),
        WorkspaceError::EmptyBatches => ("emptyBatches", vec![]),
        WorkspaceError::VersionConflict(expected, actual) => {
            ("versionConflict", vec![json!(expected), json!(actual)])
        }
        WorkspaceError::SpaceError(id, error) => {
            ("spaceError", vec![json!(id), space_error_json(error)])
        }
        WorkspaceError::TrackInvalid(id, error) => {
            ("trackInvalid", vec![json!(id), track_error_json(error)])
        }
        WorkspaceError::MissingFrameRate => ("missingFrameRate", vec![]),
        WorkspaceError::AnchorCoordMismatch(anchor, domain) => (
            "anchorCoordMismatch",
            vec![coord_domain_json(*anchor), coord_domain_json(*domain)],
        ),
        WorkspaceError::DuplicatePatchDiscard => ("duplicatePatchDiscard", vec![]),
        WorkspaceError::UnknownPatch(track, patch) => {
            ("unknownPatch", vec![json!(track), json!(patch)])
        }
        WorkspaceError::AmbiguousPatch(track, patch) => {
            ("ambiguousPatch", vec![json!(track), json!(patch)])
        }
    };
    tag(&format!("NeumeCore.WorkspaceError.{name}"), args)
}

pub fn workspace_except<T>(
    result: Result<T, WorkspaceError>,
    encode: impl FnOnce(T) -> Value,
) -> Value {
    match result {
        Ok(value) => json!({ "ok": encode(value) }),
        Err(error) => json!({ "error": workspace_error_json(&error) }),
    }
}

pub fn track<Meta: TrackMeta, Extras: TrackMeta>(
    value: &Value,
) -> Result<TrackValue<Meta, Extras>, String> {
    let fields = object(value)?;
    Ok(Track::<String, Meta, Extras, String> {
        id: string(required(fields, "id")?)?,
        kind: track_kind(required(fields, "kind")?)?,
        name: optional_string(required(fields, "name")?)?,
        metadata: Meta::decode(required(fields, "metadata")?)?,
        extras: Extras::decode(required(fields, "extras")?)?,
        space: space(required(fields, "space")?)?,
        spans_by_version: track_spans(required(fields, "spansByVersion")?)?,
        version_clock: array(required(fields, "versionClock")?)?
            .iter()
            .map(|entry| {
                let [space, edit] = arguments(entry)?;
                Ok((version(space)?, version(edit)?))
            })
            .collect::<Result<Vec<_>, String>>()?,
        elements_by_id: array(required(fields, "elementsById")?)?
            .iter()
            .map(|entry| {
                let [id, element] = arguments(entry)?;
                Ok((string(id)?, track_element(element)?))
            })
            .collect::<Result<Vec<_>, String>>()?,
        patches: array(required(fields, "patches")?)?
            .iter()
            .map(patch)
            .collect::<Result<Vec<_>, _>>()?,
        dead_patches: array(required(fields, "deadPatches")?)?
            .iter()
            .map(dead_patch)
            .collect::<Result<Vec<_>, _>>()?,
        seen_patch_ids: id_list(required(fields, "seenPatchIds")?)?,
    })
}

pub fn track_json<Meta: TrackMeta, Extras: TrackMeta>(track: &TrackValue<Meta, Extras>) -> Value {
    json!({
        "id": track.id,
        "kind": track_kind_json(track.kind),
        "name": track.name,
        "metadata": track.metadata.encode(),
        "extras": track.extras.encode(),
        "space": space_json(&track.space),
        "spansByVersion": track_spans_json(&track.spans_by_version),
        "versionClock": track.version_clock,
        "elementsById": track.elements_by_id.iter().map(|(id, element)| {
            json!([id, track_element_json(element)])
        }).collect::<Vec<_>>(),
        "patches": track.patches.iter().map(patch_json).collect::<Vec<_>>(),
        "deadPatches": track.dead_patches.iter().map(dead_patch_json).collect::<Vec<_>>(),
        "seenPatchIds": track.seen_patch_ids,
    })
}

pub fn track_entry<Meta: TrackMeta, Extras: TrackMeta>(
    value: &Value,
) -> Result<(String, TrackValue<Meta, Extras>), String> {
    let [id, track] = arguments(value)?;
    Ok((string(id)?, self::track::<Meta, Extras>(track)?))
}

pub fn track_entry_json<Meta: TrackMeta, Extras: TrackMeta>(
    (id, track): &(String, TrackValue<Meta, Extras>),
) -> Value {
    json!([id, track_json(track)])
}

pub fn workspace<Meta: TrackMeta, Extras: TrackMeta>(
    value: &Value,
) -> Result<Workspace<String, Meta, Extras, String>, String> {
    let fields = object(value)?;
    Ok(Workspace::<String, Meta, Extras, String> {
        id: string(required(fields, "id")?)?,
        edit_version: version(required(fields, "editVersion")?)?,
        tracks: array(required(fields, "tracks")?)?
            .iter()
            .map(track_entry::<Meta, Extras>)
            .collect::<Result<Vec<_>, _>>()?,
        globals: array(required(fields, "globals")?)?
            .iter()
            .map(track_entry::<Meta, Extras>)
            .collect::<Result<Vec<_>, _>>()?,
        seen_track_ids: id_list(required(fields, "seenTrackIds")?)?,
        next_patch_seq: nat(required(fields, "nextPatchSeq")?)?,
        tempo_steps_by_edit_version: array(required(fields, "tempoStepsByEditVersion")?)?
            .iter()
            .map(|entry| {
                let [version, steps] = arguments(entry)?;
                Ok((super::version(version)?, tempo_steps(steps)?))
            })
            .collect::<Result<Vec<_>, String>>()?,
        tpqn: nat(required(fields, "tpqn")?)?,
        frame_rate: match required(fields, "frameRate")? {
            Value::Null => None,
            value => Some(coord_value(value)?),
        },
        time_sigs: time_sigs(required(fields, "timeSigs")?)?,
    })
}

pub fn workspace_json<Meta: TrackMeta, Extras: TrackMeta>(
    workspace: &Workspace<String, Meta, Extras, String>,
) -> Value {
    json!({
        "id": workspace.id,
        "editVersion": workspace.edit_version,
        "tracks": workspace.tracks.iter().map(track_entry_json).collect::<Vec<_>>(),
        "globals": workspace.globals.iter().map(track_entry_json).collect::<Vec<_>>(),
        "seenTrackIds": workspace.seen_track_ids,
        "nextPatchSeq": workspace.next_patch_seq,
        "tempoStepsByEditVersion": workspace.tempo_steps_by_edit_version.iter().map(|(version, steps)| {
            json!([version, steps])
        }).collect::<Vec<_>>(),
        "tpqn": workspace.tpqn,
        "frameRate": workspace.frame_rate.as_ref().map_or(Value::Null, coord_json),
        "timeSigs": time_sigs_json(&workspace.time_sigs),
    })
}
