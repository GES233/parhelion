mod common;

use std::{cell::RefCell, collections::BTreeSet};

use common::svs::*;
use common::{
    arguments, array, id_list, load_suite, replay_suite_with_id, string, tag, tagged,
    tagged_arguments, version,
};
use parhelion::{
    editing::{command::execute_replay_default, workspace::WorkspaceError},
    gestures::*,
    history::HistoryError,
    pin_lifecycle::*,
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

fn lifecycle_result<T>(
    result: Result<T, LifecycleError>,
    encode: impl FnOnce(T) -> Value,
) -> Value {
    match result {
        Ok(value) => json!({"ok": encode(value)}),
        Err(error) => json!({"error": lifecycle_error_json(&error)}),
    }
}

fn history_result(result: Result<SvsHistory, HistoryError<WorkspaceError>>) -> Value {
    match result {
        Ok(history) => json!({"ok": history_json(&history)}),
        Err(error) => json!({"error": history_error_json(&error)}),
    }
}

fn gesture_error_json(error: &GestureError) -> Value {
    let prefix = "NeumeCore.Gestures.GestureError";
    match error {
        GestureError::UnknownTrack(track_id) => {
            tag(&format!("{prefix}.unknownTrack"), vec![json!(track_id)])
        }
        GestureError::SameTrack(track_id) => {
            tag(&format!("{prefix}.sameTrack"), vec![json!(track_id)])
        }
        GestureError::UnknownNote(note_id) => {
            tag(&format!("{prefix}.unknownNote"), vec![json!(note_id)])
        }
        GestureError::DuplicateId(note_id) => {
            tag(&format!("{prefix}.duplicateId"), vec![json!(note_id)])
        }
        GestureError::InvalidSplitPoint(at_tick, start_tick, end_tick) => tag(
            &format!("{prefix}.invalidSplitPoint"),
            vec![json!(at_tick), json!(start_tick), json!(end_tick)],
        ),
        GestureError::EmptySelection => tag(&format!("{prefix}.emptySelection"), vec![]),
        GestureError::IdsNotAdjacent(ids) => {
            tag(&format!("{prefix}.idsNotAdjacent"), vec![json!(ids)])
        }
        GestureError::InvalidSpan(start_tick, end_tick) => tag(
            &format!("{prefix}.invalidSpan"),
            vec![json!(start_tick), json!(end_tick)],
        ),
        GestureError::NoteOverlap(start_tick, end_tick) => tag(
            &format!("{prefix}.noteOverlap"),
            vec![json!(start_tick), json!(end_tick)],
        ),
    }
}

fn gesture_failure_json(failure: &GestureFailure) -> Value {
    match failure {
        GestureFailure::Gesture(error) => tag(
            "NeumeCore.Gestures.GestureFailure.gesture",
            vec![gesture_error_json(error)],
        ),
        GestureFailure::History(error) => tag(
            "NeumeCore.Gestures.GestureFailure.history",
            vec![history_error_json(error)],
        ),
    }
}

fn gesture(value: &Value) -> Result<Gesture, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.Gestures.Gesture.splitNote" => {
            let [track_id, note_id, new_id, at_tick] = tagged_arguments(value, name)?;
            Ok(Gesture::SplitNote {
                track_id: string(track_id)?,
                note_id: string(note_id)?,
                new_id: string(new_id)?,
                at_tick: version(at_tick)?,
            })
        }
        "NeumeCore.Gestures.Gesture.mergeNotes" => {
            let [track_id, note_ids] = tagged_arguments(value, name)?;
            Ok(Gesture::MergeNotes {
                track_id: string(track_id)?,
                note_ids: id_list(note_ids)?,
            })
        }
        "NeumeCore.Gestures.Gesture.dragAcross" => {
            let [
                from_track_id,
                note_id,
                to_track_id,
                new_id,
                span_start,
                span_end,
            ] = tagged_arguments(value, name)?;
            Ok(Gesture::DragAcross {
                from_track_id: string(from_track_id)?,
                note_id: string(note_id)?,
                to_track_id: string(to_track_id)?,
                new_id: string(new_id)?,
                span_start: version(span_start)?,
                span_end: version(span_end)?,
            })
        }
        _ => Err(format!("unknown Gesture constructor: `{name}`")),
    }
}

fn report_json(report: &GestureReport) -> Value {
    match report {
        GestureReport::Split => tag("NeumeCore.Gestures.GestureReport.split", vec![]),
        GestureReport::Merge(report) => tag(
            "NeumeCore.Gestures.GestureReport.merge",
            vec![json!({
                "movedPins": report.moved_pins.iter().map(|pin| json!({
                    "patchId": pin.patch_id,
                    "channel": pin_channel_json(&pin.channel),
                    "fromNoteId": pin.from_note_id,
                    "noteId": pin.note_id,
                })).collect::<Vec<_>>()
            })],
        ),
        GestureReport::Drag => tag("NeumeCore.Gestures.GestureReport.drag", vec![]),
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

fn patches(value: &Value) -> Result<Vec<SvsPatch>, String> {
    array(value)?.iter().map(patch).collect()
}

fn call(op: &str, value: &Value) -> Result<Value, String> {
    match op {
        "NeumeCore.Gestures.applyGesture" => {
            let [workspace_value, gesture_value] = arguments(value)?;
            let workspace = workspace(workspace_value)?;
            let gesture = gesture(gesture_value)?;
            match apply_gesture(&workspace, &gesture) {
                Ok((workspace, report)) => {
                    Ok(json!({"ok": [workspace_json(&workspace), report_json(&report)]}))
                }
                Err(failure) => Ok(json!({"error": gesture_failure_json(&failure)})),
            }
        }
        "NeumeCore.Gestures.runGesture" => {
            let [history_value, gesture_value, pin] = arguments(value)?;
            let history = history(history_value)?;
            let gesture = gesture(gesture_value)?;
            match run_gesture(&history, &gesture, optional_node(pin)?) {
                Ok(history) => Ok(json!({"ok": history_json(&history)})),
                Err(failure) => Ok(json!({"error": gesture_failure_json(&failure)})),
            }
        }
        "NeumeCore.History.undo" => {
            Ok(history_result(history(value)?.undo(execute_replay_default)))
        }
        "NeumeCore.Workspace.fetchTrack" => {
            let [workspace_value, track_id] = arguments(value)?;
            match workspace(workspace_value)?.fetch_track(&string(track_id)?) {
                Ok(track) => Ok(json!({"ok": track_json(track)})),
                Err(error) => Ok(json!({"error": workspace_error_json(&error)})),
            }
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
        "NeumeCore.PinLifecycle.adjudicate" => {
            let [track_id, notes, voicebank, phonology, patches_value] = arguments(value)?;
            let voicebank = optional_digest(voicebank)?;
            let phonology = optional_digest(phonology)?;
            Ok(check_issues_json(&adjudicate(
                &test_digest,
                &string(track_id)?,
                &pin_notes(notes)?,
                voicebank.as_deref(),
                phonology.as_deref(),
                &patches(patches_value)?,
                &SvsExtras::default(),
            )))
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
        _ => Err(format!("unknown Gestures test operation `{op}`")),
    }
}

#[test]
fn gestures_vectors_pass() {
    let consumed_ops = RefCell::new(BTreeSet::new());
    let (op_count, trace_count) = replay_suite_with_id("Gestures", 15, |_, op, args| {
        consumed_ops.borrow_mut().insert(op.to_owned());
        call(op, args)
    });
    assert_eq!((op_count, trace_count), (0, 15));
    let expected_ops = [
        "NeumeCore.Gestures.applyGesture",
        "NeumeCore.Gestures.runGesture",
        "NeumeCore.History.undo",
        "NeumeCore.PinLifecycle.adjudicate",
        "NeumeCore.PinLifecycle.expressible",
        "NeumeCore.PinLifecycle.lower",
        "NeumeCore.Workspace.fetchTrack",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect::<BTreeSet<_>>();
    assert_eq!(consumed_ops.into_inner(), expected_ops);

    let step_count = load_suite("Gestures")
        .iter()
        .map(|vector| {
            vector
                .get("steps")
                .and_then(Value::as_array)
                .map_or(0, Vec::len)
        })
        .sum::<usize>();
    assert_eq!(step_count, 22);
    eprintln!("Gestures: 15/15 vectors, 22/22 steps, 7/7 operations");
}

#[test]
fn malformed_gesture_inputs_fail_loudly() {
    assert!(call("NeumeCore.Unknown", &json!([])).is_err());
    assert!(call("NeumeCore.Gestures.applyGesture", &json!([])).is_err());
    assert!(call("NeumeCore.Gestures.applyGesture", &json!([null, null])).is_err());
    assert!(
        call(
            "NeumeCore.Gestures.applyGesture",
            &json!([null, {"$tag": "NeumeCore.Gestures.Gesture.splitNote", "$args": ["lead"]}]),
        )
        .is_err()
    );
    assert!(call("NeumeCore.Gestures.runGesture", &json!([])).is_err());
    assert!(call("NeumeCore.History.undo", &json!([])).is_err());
    assert!(
        call(
            "NeumeCore.Workspace.fetchTrack",
            &json!([{"id": "bad"}, "lead"]),
        )
        .is_err()
    );
    assert!(call("NeumeCore.Gestures.GestureError.unknownTrack", &json!([])).is_err());
}
