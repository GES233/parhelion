mod common;

use std::{cell::RefCell, collections::BTreeSet};

use common::{
    arguments, array, load_suite, object, replay_suite_with_id, required, string, svs::*, tag,
    version, warp,
};
use parhelion::{
    editing::command::execute_replay_default, phonology::phonology_ref::SegmentRef,
    pin_lifecycle::*, temporal::coord::Coord,
};
use serde_json::{Value, json};

fn test_digest(base: &PinBase) -> String {
    match base {
        PinBase::ScoreRegionV1(base) => format!("sr:{}:{}", base.track_id, base.note_id),
        PinBase::PhonemeCorrespondenceV1(base) => format!(
            "co:{}:{}:{}:{}:{}",
            base.track_id,
            base.note_id,
            base.unit_head,
            base.members.len(),
            base.phonology_digest.as_deref().unwrap_or("")
        ),
    }
}

fn np_two(note_id: &str) -> Option<Vec<String>> {
    match note_id {
        "n1" => Some(vec!["l".to_owned(), "a".to_owned()]),
        "n1b" => Some(vec!["a".to_owned()]),
        _ => None,
    }
}

fn np_short(note_id: &str) -> Option<Vec<String>> {
    match note_id {
        "n1" | "n1b" => Some(vec!["a".to_owned()]),
        _ => None,
    }
}

fn lifecycle_result<T>(
    result: Result<T, LifecycleError>,
    encode: impl FnOnce(T) -> Value,
) -> Value {
    match result {
        Ok(value) => json!({"ok": encode(value)}),
        Err(error) => json!({"error": lifecycle_error_json(&error)}),
    }
}

fn projection_result<T>(
    result: Result<T, ProjectionFailure>,
    encode: impl FnOnce(T) -> Value,
) -> Value {
    match result {
        Ok(value) => json!({"ok": encode(value)}),
        Err(error) => json!({"error": projection_failure_json(&error)}),
    }
}

fn optional_node(value: &Value) -> Result<Option<u64>, String> {
    if value.is_null() {
        Ok(None)
    } else {
        version(value).map(Some)
    }
}

fn optional_digest(value: &Value) -> Result<Option<String>, String> {
    optional_string(value)
}

fn start_of(name: &str, segment: &SegmentRef) -> Option<Coord> {
    let integer = |value: i64| Some(Coord::from_integer(value.into()));
    match name {
        "432" => integer(432),
        "528" => integer(528),
        "n1b528" if segment.unit == "n1b" => integer(528),
        _ => None,
    }
}

fn validate_start_of(name: &str) -> Result<(), String> {
    if matches!(name, "none" | "432" | "528" | "n1b528") {
        Ok(())
    } else {
        Err(format!("unknown startOf fixture `{name}`"))
    }
}

fn patches(value: &Value) -> Result<Vec<SvsPatch>, String> {
    array(value)?.iter().map(patch).collect()
}

fn call(id: &str, op: &str, value: &Value) -> Result<Value, String> {
    match op {
        "NeumeCore.PinLifecycle.describePayload" => {
            let [channel, payload] = arguments(value)?;
            Ok(lifecycle_result(
                describe_payload(pin_channel(channel)?, &pin_payload(payload)?),
                |descriptor| descriptor_json(&descriptor),
            ))
        }
        "NeumeCore.PinLifecycle.deriveBase" => {
            let [track_id, notes, voicebank, phonology, note_id, descriptor] = arguments(value)?;
            let voicebank = optional_digest(voicebank)?;
            let phonology = optional_digest(phonology)?;
            Ok(lifecycle_result(
                derive_base(
                    &string(track_id)?,
                    &pin_notes(notes)?,
                    voicebank.as_deref(),
                    phonology.as_deref(),
                    &string(note_id)?,
                    &common::svs::descriptor(descriptor)?,
                ),
                |base| pin_base_json(&base),
            ))
        }
        "NeumeCore.PinLifecycle.mountBase" => {
            let [
                track_id,
                notes,
                voicebank,
                phonology,
                note_id,
                descriptor,
                base,
            ] = arguments(value)?;
            let voicebank = optional_digest(voicebank)?;
            let phonology = optional_digest(phonology)?;
            let explicit_base = optional_pin_base(base)?;
            Ok(lifecycle_result(
                mount_base(
                    &string(track_id)?,
                    &pin_notes(notes)?,
                    voicebank.as_deref(),
                    phonology.as_deref(),
                    &string(note_id)?,
                    &common::svs::descriptor(descriptor)?,
                    explicit_base.as_ref(),
                ),
                |base| pin_base_json(&base),
            ))
        }
        "NeumeCore.PinLifecycle.expressible" => {
            let [notes, note_id, payload] = arguments(value)?;
            Ok(lifecycle_result(
                expressible(
                    &pin_notes(notes)?,
                    &np_two,
                    &string(note_id)?,
                    &pin_payload(payload)?,
                ),
                |()| Value::Null,
            ))
        }
        "NeumeCore.PinLifecycle.expressibleOrRedirect" => {
            let [notes, note_id, payload] = arguments(value)?;
            let probe: &NotePhonemes<'_, String> = if id == "PL12" { &np_short } else { &np_two };
            Ok(lifecycle_result(
                expressible_or_redirect(
                    &pin_notes(notes)?,
                    probe,
                    &string(note_id)?,
                    &pin_payload(payload)?,
                ),
                |(payload, redirected)| json!([pin_payload_json(&payload), bool_json(redirected)]),
            ))
        }
        "NeumeCore.PinLifecycle.lower" => {
            let [pins, notes] = arguments(value)?;
            let pins = array(pins)?
                .iter()
                .map(resolved_pin)
                .collect::<Result<Vec<_>, _>>()?;
            Ok(lifecycle_result(lower(&pins, &pin_notes(notes)?), |pins| {
                lowered_pins_json(&pins)
            }))
        }
        "NeumeCore.PinLifecycle.adjudicate" => {
            let [track_id, notes, voicebank, phonology, patches, extras] = arguments(value)?;
            let voicebank = optional_digest(voicebank)?;
            let phonology = optional_digest(phonology)?;
            Ok(check_issues_json(&adjudicate(
                &test_digest,
                &string(track_id)?,
                &pin_notes(notes)?,
                voicebank.as_deref(),
                phonology.as_deref(),
                &self::patches(patches)?,
                &common::svs::extras(extras)?,
            )))
        }
        "NeumeCore.PinLifecycle.inspectSupport" => {
            let [track_id, notes, voicebank, phonology, patch] = arguments(value)?;
            let voicebank = optional_digest(voicebank)?;
            let phonology = optional_digest(phonology)?;
            Ok(lifecycle_result(
                inspect_support(
                    &test_digest,
                    &string(track_id)?,
                    &pin_notes(notes)?,
                    voicebank.as_deref(),
                    phonology.as_deref(),
                    &self::patch(patch)?,
                ),
                |evidence| support_evidence_json(&evidence),
            ))
        }
        "NeumeCore.PinLifecycle.checkedProbe" => {
            let [
                track_id,
                notes,
                voicebank,
                phonology,
                patches,
                probe,
                space,
                extras,
            ] = arguments(value)?;
            let voicebank = optional_digest(voicebank)?;
            let phonology = optional_digest(phonology)?;
            Ok(check_outcome_json(&checked_probe(
                &test_digest,
                &string(track_id)?,
                &pin_notes(notes)?,
                voicebank.as_deref(),
                phonology.as_deref(),
                &self::patches(patches)?,
                &probe_input(probe)?,
                &common::space(space)?,
                &common::svs::extras(extras)?,
            )))
        }
        "NeumeCore.PinLifecycle.planRepatch" => {
            let [track_id, notes, voicebank, phonology, targets, extras] = arguments(value)?;
            let voicebank = optional_digest(voicebank)?;
            let phonology = optional_digest(phonology)?;
            Ok(repatch_plan_json(&plan_repatch(
                &test_digest,
                &string(track_id)?,
                &pin_notes(notes)?,
                voicebank.as_deref(),
                phonology.as_deref(),
                &np_two,
                &patch_id_pairs(targets)?,
                &common::svs::extras(extras)?,
            )))
        }
        "NeumeCore.PinLifecycle.runRepatch" => {
            let [history_value, track_id, voicebank, phonology, targets, pin] = arguments(value)?;
            let voicebank = optional_digest(voicebank)?;
            let phonology = optional_digest(phonology)?;
            Ok(lifecycle_result(
                run_repatch(
                    &test_digest,
                    &history(history_value)?,
                    &string(track_id)?,
                    voicebank.as_deref(),
                    phonology.as_deref(),
                    &np_two,
                    &id_pairs(targets)?,
                    version(pin)?,
                ),
                |(history, plan)| json!([history_json(&history), repatch_plan_json(&plan)]),
            ))
        }
        "NeumeCore.PinLifecycle.replacePin" => {
            let [
                history_value,
                track_id,
                voicebank,
                phonology,
                old,
                new,
                payload,
                pin,
            ] = arguments(value)?;
            let voicebank = optional_digest(voicebank)?;
            let phonology = optional_digest(phonology)?;
            Ok(lifecycle_result(
                replace_pin(
                    &test_digest,
                    &history(history_value)?,
                    &string(track_id)?,
                    voicebank.as_deref(),
                    phonology.as_deref(),
                    &np_two,
                    &string(old)?,
                    &string(new)?,
                    &pin_payload(payload)?,
                    optional_node(pin)?,
                ),
                |(history, new_id, schema)| {
                    json!([history_json(&history), new_id, payload_schema_json(schema),])
                },
            ))
        }
        "NeumeCore.PinLifecycle.projectIntent" => {
            let [warp_value, notes, note_id, payload, start] = arguments(value)?;
            let start = string(start)?;
            validate_start_of(&start)?;
            Ok(projection_result(
                project_intent(
                    &warp(warp_value)?,
                    &pin_notes(notes)?,
                    &np_two,
                    &|segment| start_of(&start, segment),
                    &string(note_id)?,
                    &pin_payload(payload)?,
                ),
                |intents| frame_intents_json(&intents),
            ))
        }
        "NeumeCore.PinLifecycle.projectPatch" => {
            let [track, voicebank, phonology, warp_value, start, patch_id] = arguments(value)?;
            let voicebank = optional_digest(voicebank)?;
            let phonology = optional_digest(phonology)?;
            let start = string(start)?;
            validate_start_of(&start)?;
            Ok(projection_result(
                project_patch(
                    &test_digest,
                    &self::track(track)?,
                    voicebank.as_deref(),
                    phonology.as_deref(),
                    &np_two,
                    &warp(warp_value)?,
                    &|segment| start_of(&start, segment),
                    &string(patch_id)?,
                ),
                |intents| frame_intents_json(&intents),
            ))
        }
        _ => Err(format!("unsupported op `{op}`")),
    }
}

fn step(vector: &Value, index: usize) -> Result<&Value, String> {
    vector
        .get("steps")
        .and_then(Value::as_array)
        .and_then(|steps| steps.get(index))
        .ok_or_else(|| format!("missing trace step {index}"))
}

fn call_step(vector: &Value, index: usize) -> Result<Value, String> {
    let id = vector
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| "trace is missing `id`".to_owned())?;
    let step = self::step(vector, index)?;
    let op = step
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| "trace step is missing `op`".to_owned())?;
    let args = step
        .get("args")
        .ok_or_else(|| "trace step is missing `args`".to_owned())?;
    call(id, op, args)
}

fn all_steps(vector: &Value) -> Result<Value, String> {
    let steps = vector
        .get("steps")
        .and_then(Value::as_array)
        .ok_or_else(|| "trace is missing `steps`".to_owned())?;
    Ok(Value::Array(
        (0..steps.len())
            .map(|index| call_step(vector, index))
            .collect::<Result<Vec<_>, _>>()?,
    ))
}

fn to_option(result: &Value) -> Value {
    result.get("ok").cloned().unwrap_or(Value::Null)
}

fn error_option(result: &Value) -> Value {
    result.get("error").cloned().unwrap_or(Value::Null)
}

fn ok_pair(result: &Value) -> Result<(&Value, &Value), String> {
    let [first, second] = arguments(required(object(result)?, "ok")?)?;
    Ok((first, second))
}

fn trace_final(vector: &Value) -> Result<Value, String> {
    let id = vector
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| "trace is missing `id`".to_owned())?;
    match id {
        "PL01" | "PL02" | "PL05" | "PL06" | "PL08" | "PL13" | "PL15" => all_steps(vector),
        "PL07" | "PL10" | "PL11" | "PL12" | "PL14" | "PL17" | "PL18" | "PL19" | "PL24" => {
            call_step(vector, 0)
        }
        "PL17a" => {
            let actual = call_step(vector, 0)?;
            let expected = json!({
                "error": lifecycle_error_json(&LifecycleError::AnchorFailed(
                    AnchorError::UnsupportedVersion(SCORE_REGION_ANCHOR_KEY.to_owned(), 99),
                ))
            });
            Ok(bool_json(actual == expected))
        }
        "PL20" => {
            let actual = call_step(vector, 0)?;
            let (next, plan) = ok_pair(&actual)?;
            let original = &step(vector, 0)?["args"][0];
            let fields = object(plan)?;
            Ok(bool_json(
                next == original
                    && array(required(fields, "discards")?)?.is_empty()
                    && array(required(fields, "attaches")?)?.is_empty(),
            ))
        }
        "PL21" => {
            let actual = call_step(vector, 0)?;
            let (next, plan) = ok_pair(&actual)?;
            let next = history(next)?;
            let original = history(&step(vector, 0)?["args"][0])?;
            let undone = next
                .undo(execute_replay_default)
                .map_err(|error| format!("PL21 undo failed: {error:?}"))?;
            Ok(json!([
                next.seq,
                required(object(plan)?, "results")?,
                bool_json(undone.present == original.present),
            ]))
        }
        "PL22" => {
            let actual = call_step(vector, 0)?;
            let [next, new_id, schema] = arguments(required(object(&actual)?, "ok")?)?;
            let next = history(next)?;
            let original = history(&step(vector, 0)?["args"][0])?;
            let undone = next
                .undo(execute_replay_default)
                .map_err(|error| format!("PL22 undo failed: {error:?}"))?;
            Ok(json!([
                next.seq,
                new_id,
                schema,
                bool_json(undone.present == original.present),
            ]))
        }
        "PL23" => Ok(Value::Array(vec![
            error_option(&call_step(vector, 0)?),
            error_option(&call_step(vector, 1)?),
        ])),
        "PL25" | "PL26" | "PL27" => Ok(error_option(&call_step(vector, 0)?)),
        "PL28" => {
            let actual = call_step(vector, 0)?;
            let (next, _) = ok_pair(&actual)?;
            let next = history(next)?;
            let original = history(&step(vector, 0)?["args"][0])?;
            let other_next = next
                .present
                .fetch_track("other")
                .map_err(|error| format!("PL28 next track lookup failed: {error:?}"))?;
            let other_original = original
                .present
                .fetch_track("other")
                .map_err(|error| format!("PL28 original track lookup failed: {error:?}"))?;
            let other_equal = other_next == other_original;
            let vocal_ids = next
                .present
                .fetch_track("vocal")
                .map_err(|error| format!("PL28 vocal track lookup failed: {error:?}"))?
                .patches
                .iter()
                .map(SvsPatch::pid)
                .collect::<Vec<_>>();
            Ok(bool_json(other_equal && vocal_ids == ["fresh"]))
        }
        "PL29" => {
            let actual = call_step(vector, 0)?;
            let evidence = required(object(&actual)?, "ok")?;
            let (name, args) = common::tagged(evidence)?;
            let expected = &step(vector, 0)?["args"][4]["baseDigest"];
            let valid = name == "NeumeCore.Generic.PinBinding.Evidence.changed"
                && args.len() == 3
                && args[0] == json!("n1b")
                && args[1] == *expected
                && args[2] != *expected;
            Ok(bool_json(valid))
        }
        "PL30" => Ok(Value::Array(vec![
            to_option(&call_step(vector, 0)?),
            to_option(&call_step(vector, 1)?),
        ])),
        "PL31" | "PL33" => Ok(to_option(&call_step(vector, 0)?)),
        "PL32" => {
            let actual = call_step(vector, 0)?;
            let error = required(object(&actual)?, "error")?;
            Ok(bool_json(
                common::tagged(error)?.0 == "NeumeCore.PinLifecycle.ProjectionFailure.missingStart",
            ))
        }
        "PL34" => {
            let first = call_step(vector, 0)?;
            let second = call_step(vector, 1)?;
            let third = call_step(vector, 2)?;
            let blocked = second
                .get("error")
                .and_then(|error| error.get("$args"))
                .and_then(Value::as_array)
                .and_then(|args| args.first())
                .and_then(|reason| reason.get("$tag"))
                .and_then(Value::as_str)
                == Some("NeumeCore.PinLifecycle.LifecycleError.baseChanged")
                && second
                    .get("error")
                    .and_then(|error| error.get("$tag"))
                    .and_then(Value::as_str)
                    == Some("NeumeCore.PinLifecycle.ProjectionFailure.invalid");
            Ok(json!([
                to_option(&first),
                bool_json(blocked),
                to_option(&third),
            ]))
        }
        _ => Err(format!("unsupported PinLifecycle trace `{id}`")),
    }
}

fn validate_fixtures(vector: &Value) -> Result<(), String> {
    let expected = [
        "testDigest",
        "npTwo",
        "npShort",
        "defaultPatchIdMinter",
        "replay",
    ];
    let fixtures = vector
        .get("fixtures")
        .and_then(Value::as_array)
        .ok_or_else(|| "PinLifecycle vector must declare fixtures".to_owned())?;
    if fixtures.iter().filter_map(Value::as_str).eq(expected) && fixtures.len() == expected.len() {
        Ok(())
    } else {
        Err(format!("unknown PinLifecycle fixture set: {fixtures:?}"))
    }
}

#[test]
fn pin_lifecycle_vectors_pass() {
    let vectors = load_suite("PinLifecycle");
    for vector in &vectors {
        validate_fixtures(vector).unwrap();
    }
    let consumed_ops = RefCell::new(BTreeSet::new());
    let (op_count, trace_count) = replay_suite_with_id("PinLifecycle", 33, |id, op, args| {
        consumed_ops.borrow_mut().insert(op.to_owned());
        call(id, op, args)
    });
    assert_eq!((op_count, trace_count), (2, 31));
    let expected_ops = [
        "NeumeCore.PinLifecycle.describePayload",
        "NeumeCore.PinLifecycle.deriveBase",
        "NeumeCore.PinLifecycle.mountBase",
        "NeumeCore.PinLifecycle.expressible",
        "NeumeCore.PinLifecycle.expressibleOrRedirect",
        "NeumeCore.PinLifecycle.lower",
        "NeumeCore.PinLifecycle.adjudicate",
        "NeumeCore.PinLifecycle.inspectSupport",
        "NeumeCore.PinLifecycle.checkedProbe",
        "NeumeCore.PinLifecycle.planRepatch",
        "NeumeCore.PinLifecycle.runRepatch",
        "NeumeCore.PinLifecycle.replacePin",
        "NeumeCore.PinLifecycle.projectIntent",
        "NeumeCore.PinLifecycle.projectPatch",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect::<BTreeSet<_>>();
    assert_eq!(consumed_ops.into_inner(), expected_ops);

    for vector in vectors
        .iter()
        .filter(|vector| vector.get("level").and_then(Value::as_str) == Some("trace"))
    {
        let actual = trace_final(vector)
            .unwrap_or_else(|error| panic!("PinLifecycle trace final check failed: {error}"));
        assert_eq!(
            vector.get("expect"),
            Some(&actual),
            "PinLifecycle trace final check"
        );
    }
    eprintln!("PinLifecycle: 33/33 vectors passed (2 op, 31 trace)");
}

#[test]
fn malformed_dispatch_inputs_fail_loudly() {
    assert!(call("test", "unknown", &json!([])).is_err());
    assert!(call("test", "NeumeCore.PinLifecycle.describePayload", &json!([])).is_err());
    assert!(
        call(
            "test",
            "NeumeCore.PinLifecycle.describePayload",
            &json!([tag("unknownChannel", vec![]), tag("unknownPayload", vec![])]),
        )
        .is_err()
    );
    assert!(validate_fixtures(&json!({"fixtures": ["unknown"]})).is_err());
}
