mod common;

use common::*;
use parhelion::{
    editing::{
        command::{Command, execute_replay_default, take_dead_patches_in_history},
        track::{
            DeadReason, Delta, EditPatch, SideChanges, Track, TrackElement, TrackError, TrackKind,
        },
        warp_provider::{
            CoordDomain, TempoStep, TrackSpans, WarpConstructionError, WarpProviderError,
        },
        workspace::{TimeSigEvent, TrackBatch, Workspace, WorkspaceError, default_patch_id_minter},
    },
    history::{History, HistoryError, HistorySnapshot, NodeId, NodeMap, TreeNode},
    temporal::{
        anchor::{Anchor, Metric, Ordinal, Relative},
        op::Op,
        space::SpaceError,
        transport::{Error as TransportError, TransportResult, UndefinedReason},
        warp::{AssemblyError, Coverage},
    },
};
use serde_json::{Value, json};

type TestTrack = Track<String, String, String, String>;
type TestWorkspace = Workspace<String, String, String, String>;
type TestCommand = Command<String, String, String, String>;
type TestHistory = History<TestWorkspace, TestCommand>;
type TestSnapshot = HistorySnapshot<TestWorkspace, TestCommand>;
type TestAnchor = Anchor<String, CoordDomain>;
type TestTransportResult = TransportResult<String, CoordDomain>;

fn nat(value: &Value) -> Result<u64, String> {
    value
        .as_u64()
        .ok_or_else(|| format!("expected nonnegative integer, got {value}"))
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
            Ok(Coverage::Ok(interval_value(interval)?))
        }
        "NeumeCore.Coverage.clip" => {
            let [covered, lost] = tagged_arguments(value, name)?;
            Ok(Coverage::Clip {
                covered: array(covered)?
                    .iter()
                    .map(interval_value)
                    .collect::<Result<Vec<_>, _>>()?,
                lost: array(lost)?
                    .iter()
                    .map(interval_value)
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

fn interval_value(value: &Value) -> Result<parhelion::temporal::warp::Interval, String> {
    interval(value)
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
                    .map(interval_value)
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
        metadata: string(required(fields, "metadata")?)?,
        extras: string(required(fields, "extras")?)?,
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

fn delta_element_json(delta: &Delta<TrackElement<String>>) -> Value {
    match delta {
        Delta::Upsert(element) => tag("NeumeCore.Delta.upsert", vec![track_element_json(element)]),
        Delta::Delete => tag("NeumeCore.Delta.delete", vec![]),
    }
}

fn delta_interval(value: &Value) -> Result<Delta<parhelion::temporal::warp::Interval>, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.Delta.upsert" => {
            let [span] = tagged_arguments(value, name)?;
            Ok(Delta::Upsert(interval_value(span)?))
        }
        "NeumeCore.Delta.delete" => {
            let [] = tagged_arguments(value, name)?;
            Ok(Delta::Delete)
        }
        _ => Err(format!("unknown Delta constructor: `{name}`")),
    }
}

fn delta_interval_json(delta: &Delta<parhelion::temporal::warp::Interval>) -> Value {
    match delta {
        Delta::Upsert(span) => tag("NeumeCore.Delta.upsert", vec![interval_json(span)]),
        Delta::Delete => tag("NeumeCore.Delta.delete", vec![]),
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

fn side_changes_json(changes: &SideChanges<String, String>) -> Value {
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
                    .collect::<Result<Vec<Op<String>>, _>>()?,
                side_changes(changes)?,
            ))
        })
        .collect()
}

fn batches_json(batches: &[TrackBatch<String, String>]) -> Value {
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

fn workspace_except<T>(
    result: Result<T, WorkspaceError>,
    encode: impl FnOnce(T) -> Value,
) -> Value {
    match result {
        Ok(value) => json!({ "ok": encode(value) }),
        Err(error) => json!({ "error": workspace_error_json(&error) }),
    }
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
