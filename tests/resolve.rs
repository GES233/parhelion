mod common;

use common::*;
use parhelion::{
    editing::{
        check_engine::{
            ChannelRegistry, ChannelSpec, CheckEntry, CheckEntryKind, PortRef, ResolveStage,
            Verdict,
        },
        resolve::{run_check, total_patches, transport_all},
        track::{
            DeadReason, Delta, EditPatch, SideChanges, Track, TrackElement, TrackError, TrackKind,
            lookup_assoc, put_assoc, unique_keys,
        },
        warp_provider::{
            CoordDomain, TempoStep, TrackSpans, WarpConstructionError, WarpProviderError,
        },
        workspace::{TimeSigEvent, TrackBatch, Workspace, WorkspaceError, default_patch_id_minter},
    },
    temporal::{
        anchor::{Anchor, Metric, Ordinal, Relative},
        space::SpaceError,
        transport::{Error as TransportError, TransportResult, UndefinedReason},
        warp::{AssemblyError, Coverage},
    },
};
use serde_json::{Value, json};

type TestTrack = Track<String, (), (), String>;
type TestWorkspace = Workspace<String, (), (), String>;
type TestAnchor = Anchor<String, CoordDomain>;
type TestTransportResult = TransportResult<String, CoordDomain>;
type TestPortRef = PortRef<String, String>;
type TestBindings = Vec<(TestPortRef, String)>;
type TestChannels<'a> =
    ChannelRegistry<'a, TestWorkspace, String, String, String, String, String, String>;

fn nat(value: &Value) -> Result<u64, String> {
    value
        .as_u64()
        .ok_or_else(|| format!("expected nonnegative integer, got {value}"))
}

fn unit(value: &Value) -> Result<(), String> {
    if value.is_null() {
        Ok(())
    } else {
        Err(format!("expected null unit value, got {value}"))
    }
}

fn optional_string(value: &Value) -> Result<Option<String>, String> {
    if value.is_null() {
        Ok(None)
    } else {
        string(value).map(Some)
    }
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

fn metric(value: &Value) -> Result<Metric<CoordDomain>, String> {
    let fields = object(value)?;
    Ok(Metric {
        coord: coord_domain(required(fields, "coord")?)?,
        start: coord_value(required(fields, "start")?)?,
        stop: coord_value(required(fields, "stop")?)?,
        at_version: version(required(fields, "atVersion")?)?,
    })
}

fn metric_json(metric: &Metric<CoordDomain>) -> Value {
    json!({
        "coord": coord_domain_json(metric.coord),
        "start": coord_json(&metric.start),
        "stop": coord_json(&metric.stop),
        "atVersion": metric.at_version,
    })
}

fn relative(value: &Value) -> Result<Relative<String>, String> {
    let fields = object(value)?;
    Ok(Relative {
        reference: string(required(fields, "ref")?)?,
        from_offset: coord_value(required(fields, "fromOffset")?)?,
        to_offset: coord_value(required(fields, "toOffset")?)?,
        at_version: version(required(fields, "atVersion")?)?,
    })
}

fn relative_json(relative: &Relative<String>) -> Value {
    json!({
        "ref": relative.reference,
        "fromOffset": coord_json(&relative.from_offset),
        "toOffset": coord_json(&relative.to_offset),
        "atVersion": relative.at_version,
    })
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
            Ok(Anchor::Metric(metric(value)?))
        }
        "NeumeCore.Anchor.relative" => {
            let [value] = tagged_arguments(value, name)?;
            Ok(Anchor::Relative(relative(value)?))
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

fn assembly_error(value: &Value) -> Result<AssemblyError, String> {
    match tagged(value)? {
        ("NeumeCore.AssemblyError.invalidSegment", []) => Ok(AssemblyError::InvalidSegment),
        ("NeumeCore.AssemblyError.segmentsOverlap", []) => Ok(AssemblyError::SegmentsOverlap),
        ("NeumeCore.AssemblyError.nonMonotone", []) => Ok(AssemblyError::NonMonotone),
        (name, _) => Err(format!("unknown AssemblyError constructor: `{name}`")),
    }
}

fn construction_error(value: &Value) -> Result<WarpConstructionError, String> {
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

fn construction_error_json(error: &WarpConstructionError) -> Value {
    let (name, args) = match error {
        WarpConstructionError::Assembly(error) => ("assembly", vec![assembly_error_json(*error)]),
        WarpConstructionError::MissingTempoEvents => ("missingTempoEvents", vec![]),
        WarpConstructionError::InvalidTempoSteps => ("invalidTempoSteps", vec![]),
        WarpConstructionError::InvalidFrameRate => ("invalidFrameRate", vec![]),
    };
    tag(&format!("NeumeCore.WarpConstructionError.{name}"), args)
}

fn provider_error(value: &Value) -> Result<WarpProviderError, String> {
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

fn coverage(value: &Value) -> Result<Coverage, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.Coverage.ok" => {
            let [interval] = tagged_arguments(value, name)?;
            Ok(Coverage::Ok(common::interval(interval)?))
        }
        "NeumeCore.Coverage.clip" => {
            let [covered, lost] = tagged_arguments(value, name)?;
            Ok(Coverage::Clip {
                covered: array(covered)?
                    .iter()
                    .map(common::interval)
                    .collect::<Result<Vec<_>, _>>()?,
                lost: array(lost)?
                    .iter()
                    .map(common::interval)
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

fn undefined_reason(value: &Value) -> Result<UndefinedReason<String>, String> {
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

fn transport_result(value: &Value) -> Result<TestTransportResult, String> {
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
                    .map(common::interval)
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

fn transport_error(value: &Value) -> Result<TransportError<String, WarpProviderError>, String> {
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

fn transport_error_json(error: &TransportError<String, WarpProviderError>) -> Value {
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

fn dead_reason(value: &Value) -> Result<DeadReason, String> {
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

fn dead_reason_json(reason: &DeadReason) -> Value {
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

fn patch(value: &Value) -> Result<EditPatch<String>, String> {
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

fn patch_json(patch: &EditPatch<String>) -> Value {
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

fn dead_patch(value: &Value) -> Result<(EditPatch<String>, DeadReason), String> {
    let [patch, reason] = arguments(value)?;
    Ok((self::patch(patch)?, dead_reason(reason)?))
}

fn dead_patch_json((patch, reason): &(EditPatch<String>, DeadReason)) -> Value {
    json!([patch_json(patch), dead_reason_json(reason)])
}

fn track_kind(value: &Value) -> Result<TrackKind, String> {
    match tagged(value)? {
        ("NeumeCore.TrackKind.vocal", []) => Ok(TrackKind::Vocal),
        ("NeumeCore.TrackKind.tempo", []) => Ok(TrackKind::Tempo),
        ("NeumeCore.TrackKind.audio", []) => Ok(TrackKind::Audio),
        (name, _) => Err(format!("unknown TrackKind constructor: `{name}`")),
    }
}

fn track_kind_json(kind: TrackKind) -> Value {
    tag(
        match kind {
            TrackKind::Vocal => "NeumeCore.TrackKind.vocal",
            TrackKind::Tempo => "NeumeCore.TrackKind.tempo",
            TrackKind::Audio => "NeumeCore.TrackKind.audio",
        },
        vec![],
    )
}

fn track_element(value: &Value) -> Result<TrackElement<String>, String> {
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

fn track_element_json(element: &TrackElement<String>) -> Value {
    match element {
        TrackElement::Content(content) => {
            tag("NeumeCore.TrackElement.content", vec![json!(content)])
        }
        TrackElement::Tempo(milli) => tag("NeumeCore.TrackElement.tempo", vec![json!(milli)]),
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

fn track_spans_json(spans: &TrackSpans<String>) -> Value {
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

fn track(value: &Value) -> Result<TestTrack, String> {
    let fields = object(value)?;
    Ok(TestTrack {
        id: string(required(fields, "id")?)?,
        kind: track_kind(required(fields, "kind")?)?,
        name: optional_string(required(fields, "name")?)?,
        metadata: unit(required(fields, "metadata")?)?,
        extras: unit(required(fields, "extras")?)?,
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

fn track_json(track: &TestTrack) -> Value {
    json!({
        "id": track.id,
        "kind": track_kind_json(track.kind),
        "name": track.name,
        "metadata": track.metadata,
        "extras": track.extras,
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

fn track_entry(value: &Value) -> Result<(String, TestTrack), String> {
    let [id, track] = arguments(value)?;
    Ok((string(id)?, self::track(track)?))
}

fn track_entry_json((id, track): &(String, TestTrack)) -> Value {
    json!([id, track_json(track)])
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

fn time_sigs(value: &Value) -> Result<Vec<TimeSigEvent>, String> {
    array(value)?
        .iter()
        .map(|event| {
            let [bar, numerator, denominator] = arguments(event)?;
            Ok((nat(bar)?, (nat(numerator)?, nat(denominator)?)))
        })
        .collect()
}

fn time_sigs_json(events: &[TimeSigEvent]) -> Value {
    Value::Array(
        events
            .iter()
            .map(|(bar, (numerator, denominator))| json!([bar, numerator, denominator]))
            .collect(),
    )
}

fn workspace(value: &Value) -> Result<TestWorkspace, String> {
    let fields = object(value)?;
    Ok(TestWorkspace {
        id: string(required(fields, "id")?)?,
        edit_version: version(required(fields, "editVersion")?)?,
        tracks: array(required(fields, "tracks")?)?
            .iter()
            .map(track_entry)
            .collect::<Result<Vec<_>, _>>()?,
        globals: array(required(fields, "globals")?)?
            .iter()
            .map(track_entry)
            .collect::<Result<Vec<_>, _>>()?,
        seen_track_ids: id_list(required(fields, "seenTrackIds")?)?,
        next_patch_seq: nat(required(fields, "nextPatchSeq")?)?,
        tempo_steps_by_edit_version: array(required(fields, "tempoStepsByEditVersion")?)?
            .iter()
            .map(|entry| {
                let [version, steps] = arguments(entry)?;
                Ok((self::version(version)?, tempo_steps(steps)?))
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

fn workspace_json(workspace: &TestWorkspace) -> Value {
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

fn delta_element(value: &Value) -> Result<Delta<TrackElement<String>>, String> {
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

fn delta_interval(value: &Value) -> Result<Delta<parhelion::temporal::warp::Interval>, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.Delta.upsert" => {
            let [span] = tagged_arguments(value, name)?;
            Ok(Delta::Upsert(common::interval(span)?))
        }
        "NeumeCore.Delta.delete" => {
            let [] = tagged_arguments(value, name)?;
            Ok(Delta::Delete)
        }
        _ => Err(format!("unknown Delta constructor: `{name}`")),
    }
}

fn side_changes(value: &Value) -> Result<SideChanges<String, String>, String> {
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

fn batches(value: &Value) -> Result<Vec<TrackBatch<String, String>>, String> {
    array(value)?
        .iter()
        .map(|batch| {
            let [track_id, ops, changes] = arguments(batch)?;
            Ok((
                string(track_id)?,
                array(ops)?
                    .iter()
                    .map(op_value)
                    .collect::<Result<Vec<_>, _>>()?,
                side_changes(changes)?,
            ))
        })
        .collect()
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

fn track_error_json(error: &TrackError) -> Value {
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

fn workspace_error_json(error: &WorkspaceError) -> Value {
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

fn workspace_except<T>(
    result: Result<T, WorkspaceError>,
    encode: impl FnOnce(T) -> Value,
) -> Value {
    match result {
        Ok(value) => json!({ "ok": encode(value) }),
        Err(error) => json!({ "error": workspace_error_json(&error) }),
    }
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
