mod common;

use std::str::FromStr;

use common::{
    arguments, array, big_int, coord_json, coord_value, load_suite, object, replay_suite_with_id,
    required, string,
    svs::{pitch, pitch_json},
    tag, tagged, tagged_arguments, version,
};
use num_bigint::BigInt;
use parhelion::{
    pin::PinNote,
    pin_binding::{
        Adapter, Binding, Decision, Evidence, Report, Review, ScopeReport, ScopeResult,
        check_scope, decide_binding, explain, inspect_binding, inspect_scope, review,
    },
    pitch::Pitch,
    temporal::coord::Coord,
};
use serde_json::{Number, Value, json};

fn nat(value: &Value) -> Result<u64, String> {
    version(value)
}

fn unit(value: &Value) -> Result<(), String> {
    if value.is_null() {
        Ok(())
    } else {
        Err(format!("expected null unit value, got {value}"))
    }
}

fn bool_value(value: &Value) -> Result<bool, String> {
    match tagged(value)? {
        ("true", []) => Ok(true),
        ("false", []) => Ok(false),
        (name, _) => Err(format!("expected Bool, got tag `{name}`")),
    }
}

fn bool_json(value: bool) -> Value {
    tag(if value { "true" } else { "false" }, vec![])
}

fn optional_string(value: &Value) -> Result<Option<String>, String> {
    if value.is_null() {
        Ok(None)
    } else {
        string(value).map(Some)
    }
}

fn integer_json(value: &BigInt) -> Value {
    Value::Number(Number::from_str(&value.to_string()).expect("BigInt must be a JSON integer"))
}

fn string_json(value: &String) -> Value {
    json!(value)
}

fn nat_json(value: &u64) -> Value {
    json!(value)
}

fn unit_json(_: &()) -> Value {
    Value::Null
}

fn pin_note(value: &Value) -> Result<PinNote, String> {
    let fields = object(value)?;
    let explicit_phonemes = match required(fields, "explicitPhonemes")? {
        Value::Null => None,
        value => Some(
            array(value)?
                .iter()
                .map(|entry| {
                    let [syllable, phoneme] = arguments(entry)?;
                    Ok((string(syllable)?, string(phoneme)?))
                })
                .collect::<Result<Vec<_>, String>>()?,
        ),
    };
    Ok(PinNote {
        id: string(required(fields, "id")?)?,
        start_tick: nat(required(fields, "startTick")?)?,
        end_tick: nat(required(fields, "endTick")?)?,
        pitch: pitch(required(fields, "pitch")?)?,
        lyric: optional_string(required(fields, "lyric")?)?,
        explicit_phonemes,
        melisma_flag: bool_value(required(fields, "melismaFlag")?)?,
    })
}

fn pin_note_json(note: &PinNote) -> Value {
    json!({
        "id": note.id,
        "startTick": note.start_tick,
        "endTick": note.end_tick,
        "pitch": pitch_json(&note.pitch),
        "lyric": note.lyric,
        "explicitPhonemes": note.explicit_phonemes,
        "melismaFlag": bool_json(note.melisma_flag),
    })
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum PinPayload {
    ScorePitchV2(Vec<(BigInt, Pitch)>),
}

fn pitch_points(value: &Value) -> Result<Vec<(BigInt, Pitch)>, String> {
    array(value)?
        .iter()
        .map(|entry| {
            let [offset, value] = arguments(entry)?;
            Ok((big_int(offset)?, pitch(value)?))
        })
        .collect()
}

fn pin_payload(value: &Value) -> Result<PinPayload, String> {
    match tagged(value)? {
        ("NeumeCore.PinLifecycle.PinPayload.scorePitchV2", _) => {
            let [points] =
                tagged_arguments(value, "NeumeCore.PinLifecycle.PinPayload.scorePitchV2")?;
            Ok(PinPayload::ScorePitchV2(pitch_points(points)?))
        }
        (name, _) => Err(format!("unsupported PinBinding payload: `{name}`")),
    }
}

fn pin_payload_json(payload: &PinPayload) -> Value {
    match payload {
        PinPayload::ScorePitchV2(points) => tag(
            "NeumeCore.PinLifecycle.PinPayload.scorePitchV2",
            vec![Value::Array(
                points
                    .iter()
                    .map(|(offset, value)| json!([integer_json(offset), pitch_json(value)]))
                    .collect(),
            )],
        ),
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Score {
    note: PinNote,
    frames_per_tick: Coord,
}

type ScoreKey = (PinNote, Coord, PinPayload);
type ScoreBinding = Binding<String, PinPayload, BigInt, String>;
type ScoreAdapter =
    Adapter<'static, String, PinPayload, BigInt, String, Score, ScoreKey, ScoreError>;

#[derive(Clone, Debug, Eq, PartialEq)]
enum ScoreError {
    InvalidPoints,
    PitchOffsetOutOfRange {
        note_id: String,
        offset: BigInt,
        span: BigInt,
    },
}

fn validate_score(note: &PinNote, points: &[(BigInt, Pitch)]) -> Result<(), ScoreError> {
    let offsets = points.iter().map(|(offset, _)| offset).collect::<Vec<_>>();
    if offsets.is_empty() || !offsets.windows(2).all(|pair| pair[0] < pair[1]) {
        return Err(ScoreError::InvalidPoints);
    }
    let span = BigInt::from(note.end_tick) - BigInt::from(note.start_tick);
    for offset in offsets {
        if *offset < BigInt::from(0) || *offset >= span {
            return Err(ScoreError::PitchOffsetOutOfRange {
                note_id: note.id.clone(),
                offset: offset.clone(),
                span,
            });
        }
    }
    Ok(())
}

fn score_adapter() -> ScoreAdapter {
    Adapter {
        align: Box::new(|current, target, position| {
            if current.note.id == *target {
                vec![position.clone()]
            } else {
                Vec::new()
            }
        }),
        project: Box::new(|current, _, _, _| current.note.id.clone()),
        accepts: Box::new(|expected, observed| expected == observed),
        applicable: Box::new(|current, _, payload, _| match payload {
            PinPayload::ScorePitchV2(points) => validate_score(&current.note, points),
        }),
        artifact_key: Box::new(|current, _, payload| {
            (
                current.note.clone(),
                current.frames_per_tick.clone(),
                payload.clone(),
            )
        }),
    }
}

fn score_binding(value: &Value) -> Result<ScoreBinding, String> {
    let fields = object(value)?;
    Ok(Binding {
        target: string(required(fields, "target")?)?,
        payload: pin_payload(required(fields, "payload")?)?,
        position: big_int(required(fields, "position")?)?,
        support: string(required(fields, "support")?)?,
    })
}

fn score(value: &Value) -> Result<Score, String> {
    let fields = object(value)?;
    Ok(Score {
        note: pin_note(required(fields, "note")?)?,
        frames_per_tick: coord_value(required(fields, "framesPerTick")?)?,
    })
}

fn score_key(value: &Value) -> Result<ScoreKey, String> {
    let [note, frames_per_tick, payload] = arguments(value)?;
    Ok((
        pin_note(note)?,
        coord_value(frames_per_tick)?,
        pin_payload(payload)?,
    ))
}

fn score_key_json(key: &ScoreKey) -> Value {
    json!([
        pin_note_json(&key.0),
        coord_json(&key.1),
        pin_payload_json(&key.2)
    ])
}

fn score_error_json(error: &ScoreError) -> Value {
    match error {
        ScoreError::InvalidPoints => tag("NeumeCore.PinTransfer.Error.invalidPoints", vec![]),
        ScoreError::PitchOffsetOutOfRange {
            note_id,
            offset,
            span,
        } => tag(
            "NeumeCore.PinTransfer.Error.pin",
            vec![tag(
                "NeumeCore.PinLifecycle.LifecycleError.pitchOffsetOutOfRange",
                vec![json!(note_id), integer_json(offset), integer_json(span)],
            )],
        ),
    }
}

fn decision_json<Position>(
    decision: &Decision<Position>,
    position_json: fn(&Position) -> Value,
) -> Value {
    let name = "NeumeCore.Generic.PinBinding.Decision";
    match decision {
        Decision::Missing => tag(&format!("{name}.missing"), vec![]),
        Decision::Ambiguous {
            first,
            second,
            rest,
        } => tag(
            &format!("{name}.ambiguous"),
            vec![
                position_json(first),
                position_json(second),
                Value::Array(rest.iter().map(position_json).collect()),
            ],
        ),
        Decision::NeedsRebind => tag(&format!("{name}.needsRebind"), vec![]),
        Decision::Inapplicable => tag(&format!("{name}.inapplicable"), vec![]),
        Decision::Accepted => tag(&format!("{name}.accepted"), vec![]),
        Decision::Transported(position) => tag(
            &format!("{name}.transported"),
            vec![position_json(position)],
        ),
    }
}

fn review_json<Position>(
    review: &Review<Position>,
    position_json: fn(&Position) -> Value,
) -> Value {
    json!({
        "decision": decision_json(&review.decision, position_json),
        "stale": bool_json(review.stale),
    })
}

fn evidence_json<Position, Support, Failure>(
    evidence: &Evidence<Position, Support, Failure>,
    position_json: fn(&Position) -> Value,
    support_json: fn(&Support) -> Value,
    failure_json: fn(&Failure) -> Value,
) -> Value {
    let name = "NeumeCore.Generic.PinBinding.Evidence";
    match evidence {
        Evidence::Missing { original } => {
            tag(&format!("{name}.missing"), vec![position_json(original)])
        }
        Evidence::Ambiguous {
            first,
            second,
            rest,
        } => tag(
            &format!("{name}.ambiguous"),
            vec![
                position_json(first),
                position_json(second),
                Value::Array(rest.iter().map(position_json).collect()),
            ],
        ),
        Evidence::Changed {
            position,
            expected,
            observed,
        } => tag(
            &format!("{name}.changed"),
            vec![
                position_json(position),
                support_json(expected),
                support_json(observed),
            ],
        ),
        Evidence::Rejected { position, reason } => tag(
            &format!("{name}.rejected"),
            vec![position_json(position), failure_json(reason)],
        ),
        Evidence::Matched {
            original,
            position,
            expected,
            observed,
        } => tag(
            &format!("{name}.matched"),
            vec![
                position_json(original),
                position_json(position),
                support_json(expected),
                support_json(observed),
            ],
        ),
    }
}

fn scope_result_json<Conflict>(
    result: &ScopeResult<Conflict>,
    conflict_json: fn(&Conflict) -> Value,
) -> Value {
    let name = "NeumeCore.Generic.PinBinding.ScopeResult";
    match result {
        ScopeResult::Blocked => tag(&format!("{name}.blocked"), vec![]),
        ScopeResult::Conflict(reason) => {
            tag(&format!("{name}.conflict"), vec![conflict_json(reason)])
        }
        ScopeResult::Applicable => tag(&format!("{name}.applicable"), vec![]),
    }
}

fn scope_report_json<Position, Support, Failure, Conflict>(
    report: &ScopeReport<Position, Support, Failure, Conflict>,
    position_json: fn(&Position) -> Value,
    support_json: fn(&Support) -> Value,
    failure_json: fn(&Failure) -> Value,
    conflict_json: fn(&Conflict) -> Value,
) -> Value {
    json!({
        "evidence": report.evidence.iter().map(|evidence| {
            evidence_json(evidence, position_json, support_json, failure_json)
        }).collect::<Vec<_>>(),
        "result": scope_result_json(&report.result, conflict_json),
    })
}

fn score_report(value: &Value) -> Result<Report<BigInt, String, ScoreError, ScoreKey>, String> {
    let [pin, cached, current] = arguments(value)?;
    Ok(explain(
        &score_adapter(),
        &score_binding(pin)?,
        score_key(cached)?,
        &score(current)?,
    ))
}

fn score_report_json(report: &Report<BigInt, String, ScoreError, ScoreKey>) -> Value {
    json!({
        "evidence": evidence_json(&report.evidence, integer_json, string_json, score_error_json),
        "cached": score_key_json(&report.cached),
        "current": score_key_json(&report.current),
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Intent {
    Harmonic(u64),
    Frequency(u64),
}

type OvertoneBinding = Binding<(), Intent, (), ()>;
type OvertoneAdapter = Adapter<'static, (), Intent, (), (), u64, u64, (u64, Intent)>;

fn intent(value: &Value) -> Result<Intent, String> {
    const HARMONIC: &str =
        "_private.NeumeCore.Checks.PinBindingChecks.0.NeumeCore.PinBindingChecks.Intent.harmonic";
    const FREQUENCY: &str =
        "_private.NeumeCore.Checks.PinBindingChecks.0.NeumeCore.PinBindingChecks.Intent.frequency";
    let (name, _) = tagged(value)?;
    match name {
        HARMONIC => {
            let [index] = tagged_arguments(value, name)?;
            Ok(Intent::Harmonic(nat(index)?))
        }
        FREQUENCY => {
            let [hz] = tagged_arguments(value, name)?;
            Ok(Intent::Frequency(nat(hz)?))
        }
        _ => Err(format!("unknown Intent constructor: `{name}`")),
    }
}

fn intent_json(intent: &Intent) -> Value {
    let name = match intent {
        Intent::Harmonic(_) => {
            "_private.NeumeCore.Checks.PinBindingChecks.0.NeumeCore.PinBindingChecks.Intent.harmonic"
        }
        Intent::Frequency(_) => {
            "_private.NeumeCore.Checks.PinBindingChecks.0.NeumeCore.PinBindingChecks.Intent.frequency"
        }
    };
    let value = match intent {
        Intent::Harmonic(index) => index,
        Intent::Frequency(hz) => hz,
    };
    tag(name, vec![json!(value)])
}

fn overtone_binding(value: &Value) -> Result<OvertoneBinding, String> {
    let fields = object(value)?;
    unit(required(fields, "target")?)?;
    unit(required(fields, "position")?)?;
    unit(required(fields, "support")?)?;
    Ok(Binding {
        target: (),
        payload: intent(required(fields, "payload")?)?,
        position: (),
        support: (),
    })
}

fn overtone_bindings(value: &Value) -> Result<Vec<OvertoneBinding>, String> {
    array(value)?.iter().map(overtone_binding).collect()
}

fn overtone_adapter() -> OvertoneAdapter {
    Adapter {
        align: Box::new(|_, _, _| vec![()]),
        project: Box::new(|_, _, _, _| ()),
        accepts: Box::new(|_, _| true),
        applicable: Box::new(|fundamental, _, intent, _| {
            let valid = match intent {
                Intent::Harmonic(index) => *index > 0,
                Intent::Frequency(hz) => *fundamental != 0 && *hz != 0 && *hz % *fundamental == 0,
            };
            if valid {
                Ok(())
            } else {
                Err((*fundamental, *intent))
            }
        }),
        artifact_key: Box::new(|fundamental, _, _| *fundamental),
    }
}

fn overtone_joint(fundamental: &u64, intents: &[((), Intent, ())]) -> Result<(), Vec<u64>> {
    let frequencies = intents
        .iter()
        .map(|(_, intent, _)| match intent {
            Intent::Harmonic(index) => fundamental * index,
            Intent::Frequency(hz) => *hz,
        })
        .collect::<Vec<_>>();
    if frequencies
        .iter()
        .all(|value| frequencies.first() == Some(value))
    {
        Ok(())
    } else {
        Err(frequencies)
    }
}

fn overtone_failure_json(failure: &(u64, Intent)) -> Value {
    json!([failure.0, intent_json(&failure.1)])
}

fn nat_list(value: &Value) -> Result<Vec<u64>, String> {
    array(value)?.iter().map(nat).collect()
}

fn nat_list_json(values: &[u64]) -> Value {
    json!(values)
}

type Span = (u64, u64);
type Frames = (Vec<u64>, Vec<Span>);
type ContentBinding = Binding<(), (), Span, Vec<u64>>;
type ContentAdapter = Adapter<'static, (), (), Span, Vec<u64>, Frames, Frames, u64>;

fn span(value: &Value) -> Result<Span, String> {
    let [start, stop] = arguments(value)?;
    Ok((nat(start)?, nat(stop)?))
}

fn span_json(span: &Span) -> Value {
    json!([span.0, span.1])
}

fn spans(value: &Value) -> Result<Vec<Span>, String> {
    array(value)?.iter().map(span).collect()
}

fn frames(value: &Value) -> Result<Frames, String> {
    let [frames, selections] = arguments(value)?;
    Ok((nat_list(frames)?, spans(selections)?))
}

fn content_binding(value: &Value) -> Result<ContentBinding, String> {
    let fields = object(value)?;
    unit(required(fields, "target")?)?;
    unit(required(fields, "payload")?)?;
    Ok(Binding {
        target: (),
        payload: (),
        position: span(required(fields, "position")?)?,
        support: nat_list(required(fields, "support")?)?,
    })
}

fn content_bindings(value: &Value) -> Result<Vec<ContentBinding>, String> {
    array(value)?.iter().map(content_binding).collect()
}

fn to_index(value: u64) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

fn neighborhood(frames: &[u64], span: &Span) -> Vec<u64> {
    frames
        .iter()
        .take(to_index(span.1.saturating_add(1)))
        .skip(to_index(span.0.saturating_sub(1)))
        .copied()
        .collect()
}

fn content_adapter() -> ContentAdapter {
    Adapter {
        align: Box::new(|current, _, _| current.1.clone()),
        project: Box::new(|current, _, _, span| neighborhood(&current.0, span)),
        accepts: Box::new(|expected, observed| expected == observed),
        applicable: Box::new(|current, _, _, span| {
            let len = u64::try_from(current.0.len()).unwrap_or(u64::MAX);
            if span.0 < span.1 && span.1 <= len {
                Ok(())
            } else {
                Err(len)
            }
        }),
        artifact_key: Box::new(|current, _, _| {
            (
                current
                    .1
                    .iter()
                    .flat_map(|span| neighborhood(&current.0, span))
                    .collect(),
                current.1.clone(),
            )
        }),
    }
}

fn is_score_binding(value: &Value) -> Result<bool, String> {
    let target = required(object(value)?, "target")?;
    if target.is_string() {
        Ok(true)
    } else if target.is_null() {
        Ok(false)
    } else {
        Err(format!("unsupported PinBinding target: {target}"))
    }
}

fn call(op: &str, value: &Value) -> Result<Value, String> {
    match op {
        "NeumeCore.Generic.PinBinding.review" => {
            let args = array(value)?;
            let pin = args
                .first()
                .ok_or_else(|| "review is missing its binding".to_owned())?;
            if is_score_binding(pin)? {
                let [pin, cached, current] = arguments(value)?;
                Ok(review_json(
                    &review(
                        &score_adapter(),
                        &score_binding(pin)?,
                        score_key(cached)?,
                        &score(current)?,
                    ),
                    integer_json,
                ))
            } else {
                let [pin, cached, current_frames, current_spans] = arguments(value)?;
                let cached = frames(cached)?;
                let current = (nat_list(current_frames)?, spans(current_spans)?);
                Ok(review_json(
                    &review(&content_adapter(), &content_binding(pin)?, cached, &current),
                    span_json,
                ))
            }
        }
        "NeumeCore.Generic.PinBinding.decideBinding" => {
            let args = array(value)?;
            let pin = args
                .first()
                .ok_or_else(|| "decideBinding is missing its binding".to_owned())?;
            if is_score_binding(pin)? {
                let [pin, current] = arguments(value)?;
                Ok(decision_json(
                    &decide_binding(&score_adapter(), &score_binding(pin)?, &score(current)?),
                    integer_json,
                ))
            } else {
                let [pin, current_frames, current_spans] = arguments(value)?;
                let current = (nat_list(current_frames)?, spans(current_spans)?);
                Ok(decision_json(
                    &decide_binding(&content_adapter(), &content_binding(pin)?, &current),
                    span_json,
                ))
            }
        }
        "NeumeCore.Generic.PinBinding.inspectBinding" => {
            let args = array(value)?;
            let pin = args
                .first()
                .ok_or_else(|| "inspectBinding is missing its binding".to_owned())?;
            if is_score_binding(pin)? {
                let [pin, current] = arguments(value)?;
                Ok(evidence_json(
                    &inspect_binding(&score_adapter(), &score_binding(pin)?, &score(current)?),
                    integer_json,
                    string_json,
                    score_error_json,
                ))
            } else {
                let [pin, current_frames, current_spans] = arguments(value)?;
                let current = (nat_list(current_frames)?, spans(current_spans)?);
                Ok(evidence_json(
                    &inspect_binding(&content_adapter(), &content_binding(pin)?, &current),
                    span_json,
                    |values| nat_list_json(values),
                    nat_json,
                ))
            }
        }
        "NeumeCore.Generic.PinBinding.explain" => Ok(score_report_json(&score_report(value)?)),
        "NeumeCore.Generic.PinBinding.checkScope" => {
            let [fundamental, pins] = arguments(value)?;
            Ok(bool_json(check_scope(
                &overtone_adapter(),
                &nat(fundamental)?,
                &overtone_bindings(pins)?,
                overtone_joint,
            )))
        }
        "NeumeCore.Generic.PinBinding.inspectScope" => {
            let args = array(value)?;
            match args {
                [fundamental, pins] => Ok(scope_report_json(
                    &inspect_scope(
                        &overtone_adapter(),
                        &nat(fundamental)?,
                        &overtone_bindings(pins)?,
                        overtone_joint,
                    ),
                    unit_json,
                    unit_json,
                    overtone_failure_json,
                    |values| nat_list_json(values),
                )),
                [current, pins, joint_name] => {
                    let joint_name = string(joint_name)?;
                    let report = inspect_scope(
                        &content_adapter(),
                        &frames(current)?,
                        &content_bindings(pins)?,
                        |_, intents| {
                            if joint_name == "transported" && intents == [((), (), (2, 3))] {
                                Ok(())
                            } else {
                                Err(())
                            }
                        },
                    );
                    Ok(scope_report_json(
                        &report,
                        span_json,
                        |values| nat_list_json(values),
                        nat_json,
                        unit_json,
                    ))
                }
                _ => Err(format!("invalid inspectScope arguments: {value}")),
            }
        }
        _ => Err(format!("unsupported op `{op}`")),
    }
}

#[test]
fn pin_binding_vectors_pass() {
    let vectors = load_suite("PinBinding");
    for vector in &vectors {
        assert_eq!(
            vector.get("fixtures").and_then(Value::as_array),
            Some(&vec![json!("joint")]),
            "unknown PinBinding fixture set"
        );
    }
    let (op_count, trace_count) =
        replay_suite_with_id("PinBinding", 17, |_, op, args| call(op, args));
    assert_eq!((op_count, trace_count), (0, 17));
    for vector in &vectors {
        assert_eq!(vector.get("expect"), Some(&json!(true)));
    }

    let stale = vectors
        .iter()
        .find(|vector| vector.get("id").and_then(Value::as_str) == Some("NB10"))
        .expect("NB10 must exist");
    let report = score_report(stale["steps"][0].get("args").unwrap()).unwrap();
    assert_eq!(
        report.cached.1,
        coord_value(&json!({"num": 1, "den": 2})).unwrap()
    );
    assert_eq!(
        report.current.1,
        coord_value(&json!({"num": 1, "den": 4})).unwrap()
    );
    assert_eq!(
        report.summary(),
        Review {
            decision: Decision::Accepted,
            stale: true,
        }
    );
    eprintln!("PinBinding: 17/17 vectors passed (0 op, 17 trace)");
}
