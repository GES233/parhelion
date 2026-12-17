mod common;

use std::{cell::RefCell, collections::BTreeSet};

use common::svs::{bool_json, bool_value};
use common::{
    arguments, array, coord_json, coord_value, object, replay_suite_with_id, required, string, tag,
    tagged, tagged_arguments, version,
};
use parhelion::runtime_spec::*;
use serde_json::{Value, json};

fn status(value: &Value) -> Result<RenderJobStatus, String> {
    match tagged(value)? {
        ("NeumeCore.RenderJobStatus.queued", []) => Ok(RenderJobStatus::Queued),
        ("NeumeCore.RenderJobStatus.running", []) => Ok(RenderJobStatus::Running),
        ("NeumeCore.RenderJobStatus.completed", []) => Ok(RenderJobStatus::Completed),
        ("NeumeCore.RenderJobStatus.failed", []) => Ok(RenderJobStatus::Failed),
        ("NeumeCore.RenderJobStatus.cancelled", []) => Ok(RenderJobStatus::Cancelled),
        (name, _) => Err(format!("unknown RenderJobStatus constructor: `{name}`")),
    }
}

fn status_json(value: RenderJobStatus) -> Value {
    let name = match value {
        RenderJobStatus::Queued => "queued",
        RenderJobStatus::Running => "running",
        RenderJobStatus::Completed => "completed",
        RenderJobStatus::Failed => "failed",
        RenderJobStatus::Cancelled => "cancelled",
    };
    tag(&format!("NeumeCore.RenderJobStatus.{name}"), vec![])
}

fn optional_string(value: &Value) -> Result<Option<String>, String> {
    if value.is_null() {
        Ok(None)
    } else {
        string(value).map(Some)
    }
}

type Job = RenderJob<String, String>;

fn job(value: &Value) -> Result<Job, String> {
    let fields = object(value)?;
    Ok(RenderJob {
        id: string(required(fields, "id")?)?,
        project_id: string(required(fields, "projectId")?)?,
        source_pin: version(required(fields, "sourcePin")?)?,
        status: status(required(fields, "status")?)?,
        artifact: optional_string(required(fields, "artifact")?)?,
        error: optional_string(required(fields, "error")?)?,
    })
}

fn job_json(job: &Job) -> Value {
    json!({
        "id": job.id,
        "projectId": job.project_id,
        "sourcePin": job.source_pin,
        "status": status_json(job.status),
        "artifact": job.artifact,
        "error": job.error,
    })
}

fn render_error_json(error: &RenderJobError) -> Value {
    let prefix = "NeumeCore.RenderJobError";
    match error {
        RenderJobError::EmptyJobId => tag(&format!("{prefix}.emptyJobId"), vec![]),
        RenderJobError::EmptyProjectId => tag(&format!("{prefix}.emptyProjectId"), vec![]),
        RenderJobError::MissingArtifact => tag(&format!("{prefix}.missingArtifact"), vec![]),
        RenderJobError::MissingFailureReason => {
            tag(&format!("{prefix}.missingFailureReason"), vec![])
        }
        RenderJobError::InvalidTransition(from, to) => tag(
            &format!("{prefix}.invalidTransition"),
            vec![status_json(*from), status_json(*to)],
        ),
    }
}

fn render_result(result: Result<Job, RenderJobError>) -> Value {
    match result {
        Ok(job) => json!({"ok": job_json(&job)}),
        Err(error) => json!({"error": render_error_json(&error)}),
    }
}

fn track_mix(value: &Value) -> Result<TrackMix, String> {
    let fields = object(value)?;
    Ok(TrackMix {
        gain: coord_value(required(fields, "gain")?)?,
        pan: coord_value(required(fields, "pan")?)?,
        mute: bool_value(required(fields, "mute")?)?,
        solo: bool_value(required(fields, "solo")?)?,
    })
}

fn track_mix_json(mix: &TrackMix) -> Value {
    json!({
        "gain": coord_json(&mix.gain),
        "pan": coord_json(&mix.pan),
        "mute": bool_json(mix.mute),
        "solo": bool_json(mix.solo),
    })
}

fn routable_track(value: &Value) -> Result<RoutableTrack<String>, String> {
    let fields = object(value)?;
    Ok(RoutableTrack {
        track_id: string(required(fields, "trackId")?)?,
        mix: track_mix(required(fields, "mix")?)?,
        payload: string(required(fields, "payload")?)?,
    })
}

fn routable_track_json(track: &RoutableTrack<String>) -> Value {
    json!({
        "trackId": track.track_id,
        "mix": track_mix_json(&track.mix),
        "payload": track.payload,
    })
}

fn routable_tracks(value: &Value) -> Result<Vec<RoutableTrack<String>>, String> {
    array(value)?.iter().map(routable_track).collect()
}

fn global_value(value: &Value) -> Result<GlobalValue, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.GlobalValue.num" => {
            let [inner] = tagged_arguments(value, name)?;
            Ok(GlobalValue::Num(coord_value(inner)?))
        }
        "NeumeCore.GlobalValue.sym" => {
            let [inner] = tagged_arguments(value, name)?;
            Ok(GlobalValue::Sym(string(inner)?))
        }
        _ => Err(format!("unknown GlobalValue constructor: `{name}`")),
    }
}

fn global_value_json(value: &GlobalValue) -> Value {
    match value {
        GlobalValue::Num(inner) => tag("NeumeCore.GlobalValue.num", vec![coord_json(inner)]),
        GlobalValue::Sym(inner) => tag("NeumeCore.GlobalValue.sym", vec![json!(inner)]),
    }
}

fn global_spec(value: &Value) -> Result<GlobalSpec, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.GlobalSpec.range" => {
            let [lo, hi] = tagged_arguments(value, name)?;
            Ok(GlobalSpec::Range(coord_value(lo)?, coord_value(hi)?))
        }
        "NeumeCore.GlobalSpec.enum" => {
            let [allowed] = tagged_arguments(value, name)?;
            Ok(GlobalSpec::Enum(
                array(allowed)?
                    .iter()
                    .map(string)
                    .collect::<Result<Vec<_>, _>>()?,
            ))
        }
        _ => Err(format!("unknown GlobalSpec constructor: `{name}`")),
    }
}

fn global_pair(value: &Value) -> Result<(String, GlobalValue), String> {
    let [key, global] = arguments(value)?;
    Ok((string(key)?, global_value(global)?))
}

fn global_pairs(value: &Value) -> Result<Vec<(String, GlobalValue)>, String> {
    array(value)?.iter().map(global_pair).collect()
}

fn global_pair_json((key, value): &(String, GlobalValue)) -> Value {
    json!([key, global_value_json(value)])
}

fn declared_pair(value: &Value) -> Result<(String, GlobalSpec), String> {
    let [key, spec] = arguments(value)?;
    Ok((string(key)?, global_spec(spec)?))
}

fn declared_pairs(value: &Value) -> Result<Vec<(String, GlobalSpec)>, String> {
    array(value)?.iter().map(declared_pair).collect()
}

fn global_reason_json(reason: &GlobalReason) -> Value {
    let prefix = "NeumeCore.GlobalReason";
    match reason {
        GlobalReason::UnknownGlobal => tag(&format!("{prefix}.unknownGlobal"), vec![]),
        GlobalReason::NotANumber => tag(&format!("{prefix}.notANumber"), vec![]),
        GlobalReason::OutOfRange(lo, hi) => tag(
            &format!("{prefix}.outOfRange"),
            vec![coord_json(lo), coord_json(hi)],
        ),
        GlobalReason::NotInEnum(allowed) => {
            tag(&format!("{prefix}.notInEnum"), vec![json!(allowed)])
        }
    }
}

fn global_entry_json(entry: &GlobalEntry) -> Value {
    json!({"key": entry.key, "reason": global_reason_json(&entry.reason)})
}

fn globals_verdict_json(verdict: &GlobalsVerdict) -> Value {
    match verdict {
        GlobalsVerdict::Passed => tag("NeumeCore.GlobalsVerdict.passed", vec![]),
        GlobalsVerdict::Vetoed(entries) => tag(
            "NeumeCore.GlobalsVerdict.vetoed",
            vec![Value::Array(
                entries.iter().map(global_entry_json).collect(),
            )],
        ),
    }
}

fn update_pair(value: &Value) -> Result<(String, Option<GlobalValue>), String> {
    let [key, update] = arguments(value)?;
    let update = if update.is_null() {
        None
    } else {
        Some(global_value(update)?)
    };
    Ok((string(key)?, update))
}

fn update_pairs(value: &Value) -> Result<Vec<(String, Option<GlobalValue>)>, String> {
    array(value)?.iter().map(update_pair).collect()
}

fn extras(value: &Value) -> Result<NeumeExtras, String> {
    let fields = object(value)?;
    let globals = match required(fields, "globals")? {
        Value::Null => None,
        value => Some(global_pairs(value)?),
    };
    let voicebank = optional_string(required(fields, "voicebank")?)?;
    let mix = match required(fields, "mix")? {
        Value::Null => None,
        value => Some(track_mix(value)?),
    };
    Ok(NeumeExtras {
        globals,
        voicebank,
        mix,
    })
}

fn optional_extras(value: &Value) -> Result<Option<NeumeExtras>, String> {
    if value.is_null() {
        Ok(None)
    } else {
        extras(value).map(Some)
    }
}

fn extras_json(extras: &NeumeExtras) -> Value {
    json!({
        "globals": extras.globals.as_ref().map(|items| {
            items.iter().map(global_pair_json).collect::<Vec<_>>()
        }),
        "voicebank": extras.voicebank.as_deref(),
        "mix": extras.mix.as_ref().map(track_mix_json),
    })
}

fn optional_extras_json(value: &Option<NeumeExtras>) -> Value {
    match value {
        None => Value::Null,
        Some(extras) => extras_json(extras),
    }
}

fn call(op: &str, value: &Value) -> Result<Value, String> {
    match op {
        "NeumeCore.RenderJob.new" => {
            let [id, project_id, source_pin] = arguments(value)?;
            Ok(render_result(RenderJob::<String, String>::new(
                string(id)?,
                string(project_id)?,
                version(source_pin)?,
            )))
        }
        "NeumeCore.RenderJob.start" => Ok(render_result(job(value)?.start())),
        "NeumeCore.RenderJob.complete" => {
            let [job_value, artifact] = arguments(value)?;
            Ok(render_result(
                job(job_value)?.complete(optional_string(artifact)?),
            ))
        }
        "NeumeCore.RenderJob.fail" => {
            let [job_value, reason] = arguments(value)?;
            Ok(render_result(
                job(job_value)?.fail(optional_string(reason)?),
            ))
        }
        "NeumeCore.RenderJob.cancel" => Ok(render_result(job(value)?.cancel())),
        "NeumeCore.TrackMix.validate" => Ok(bool_json(track_mix(value)?.validate())),
        "NeumeCore.MixRouting.mapPayload" => {
            let [track, suffix] = arguments(value)?;
            let suffix = string(suffix)?;
            Ok(routable_track_json(&map_payload(
                routable_track(track)?,
                |payload| format!("{payload}{suffix}"),
            )))
        }
        "NeumeCore.MixRouting.audibleTracks" => {
            let tracks = routable_tracks(value)?;
            let audible = audible_tracks(&tracks);
            Ok(Value::Array(
                audible.iter().map(routable_track_json).collect(),
            ))
        }
        "NeumeCore.GlobalsGate.runGate" => {
            let [declared, globals] = arguments(value)?;
            Ok(globals_verdict_json(&run_gate(
                &declared_pairs(declared)?,
                &global_pairs(globals)?,
            )))
        }
        "NeumeCore.TrackGlobals.mergeKnobs" => {
            let [current, updates] = arguments(value)?;
            let merged = merge_knobs(&global_pairs(current)?, &update_pairs(updates)?);
            Ok(Value::Array(merged.iter().map(global_pair_json).collect()))
        }
        "NeumeCore.TrackGlobals.putNsGlobals" => {
            let [ns, globals] = arguments(value)?;
            Ok(optional_extras_json(&put_ns_globals(
                optional_extras(ns)?,
                &global_pairs(globals)?,
            )))
        }
        "NeumeCore.TrackGlobals.updateGlobalsEdge" => {
            let [ns, updates] = arguments(value)?;
            let result = update_globals_edge(&optional_extras(ns)?, &update_pairs(updates)?);
            Ok(match result {
                None | Some(None) => Value::Null,
                Some(Some(extras)) => extras_json(&extras),
            })
        }
        _ => Err(format!("unknown RuntimeSpec operation `{op}`")),
    }
}

#[test]
fn runtime_spec_vectors_pass() {
    let consumed_ops = RefCell::new(BTreeSet::new());
    let (op_count, trace_count) = replay_suite_with_id("RuntimeSpec", 22, |_, op, args| {
        consumed_ops.borrow_mut().insert(op.to_owned());
        call(op, args)
    });
    assert_eq!((op_count, trace_count), (15, 7));
    let expected_ops = [
        "NeumeCore.GlobalsGate.runGate",
        "NeumeCore.MixRouting.audibleTracks",
        "NeumeCore.MixRouting.mapPayload",
        "NeumeCore.RenderJob.cancel",
        "NeumeCore.RenderJob.complete",
        "NeumeCore.RenderJob.fail",
        "NeumeCore.RenderJob.new",
        "NeumeCore.RenderJob.start",
        "NeumeCore.TrackGlobals.mergeKnobs",
        "NeumeCore.TrackGlobals.putNsGlobals",
        "NeumeCore.TrackGlobals.updateGlobalsEdge",
        "NeumeCore.TrackMix.validate",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect::<BTreeSet<_>>();
    assert_eq!(consumed_ops.into_inner(), expected_ops);
    eprintln!("RuntimeSpec: 22/22 vectors (15 op, 7 trace), 12/12 operations");
}

#[test]
fn malformed_runtime_spec_inputs_fail_loudly() {
    assert!(call("NeumeCore.Unknown", &json!([])).is_err());
    assert!(call("NeumeCore.RenderJob.new", &json!(["j1", "p1"])).is_err());
    assert!(call("NeumeCore.RenderJob.new", &json!(["j1", "p1", "not-a-pin"])).is_err());
    assert!(call("NeumeCore.TrackMix.validate", &json!({"gain": 1})).is_err());
    assert!(
        call(
            "NeumeCore.TrackMix.validate",
            &json!({
                "gain": 1, "pan": 0, "mute": "yes", "solo": false
            })
        )
        .is_err()
    );
    assert!(call("NeumeCore.GlobalsGate.runGate", &json!([[], [["energy"]]])).is_err());
    assert!(call("NeumeCore.RenderJob.cancel", &json!([])).is_err());
    assert!(
        call(
            "NeumeCore.TrackGlobals.updateGlobalsEdge",
            &json!([null, [[1, null]]])
        )
        .is_err()
    );
}
