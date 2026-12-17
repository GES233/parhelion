mod common;

use std::collections::BTreeSet;

use common::svs::{integer_json, pin_note, pin_payload, unit};
use common::transfer::transfer_error_json;
use common::{
    arguments, array, big_int, coord_value, load_suite, object, replay_suite_with_id, required,
    string, tag, tagged, tagged_arguments, version,
};
use num_bigint::BigInt;
use parhelion::{
    generic::anchor::{self, Condition, Description, Error, Gate, Guarded, Verdict},
    pin::PinNote,
    pin_binding::{Adapter, Binding, Evidence, inspect_binding},
    pin_lifecycle::PinPayload,
    pin_transfer::{self, TransferError},
    temporal::coord::Coord,
};
use serde_json::{Value, json};

type ScoreCapture = Binding<String, PinPayload, BigInt, String>;
type ScoreEvidence = Evidence<BigInt, String, TransferError>;
type ScoreKey = (PinNote, Coord, PinPayload);
type ScoreAdapter =
    Adapter<'static, String, PinPayload, BigInt, String, Score, ScoreKey, TransferError>;
type ScoreInterpreter = anchor::Interpreter<ScoreCapture, Score, ScoreEvidence>;

type Frames = (Vec<u64>, Vec<(u64, u64)>);
type ContentCapture = Binding<(), (), (u64, u64), Vec<u64>>;
type ContentEvidence = Evidence<(u64, u64), Vec<u64>, u64>;
type ContentAdapter = Adapter<'static, (), (), (u64, u64), Vec<u64>, Frames, Frames, u64>;
type ContentInterpreter = anchor::Interpreter<ContentCapture, Frames, ContentEvidence>;

type TestEvidence = Evidence<u64, (), String>;
type TestCondition = Condition<u64, (), String>;
type TestGate = Gate<u64, (), String>;
type TestGuarded = Guarded<u64, (), String>;

#[derive(Clone, Debug, Eq, PartialEq)]
struct Score {
    note: PinNote,
    frames_per_tick: Coord,
}

fn nat(value: &Value) -> Result<u64, String> {
    version(value)
}

fn score(value: &Value) -> Result<Score, String> {
    let fields = object(value)?;
    Ok(Score {
        note: pin_note(required(fields, "note")?)?,
        frames_per_tick: coord_value(required(fields, "framesPerTick")?)?,
    })
}

fn score_adapter() -> ScoreAdapter {
    Adapter {
        align: Box::new(|current: &Score, target: &String, position: &BigInt| {
            if current.note.id == *target {
                vec![position.clone()]
            } else {
                Vec::new()
            }
        }),
        project: Box::new(
            |current: &Score, _target: &String, _payload: &PinPayload, _position: &BigInt| {
                current.note.id.clone()
            },
        ),
        accepts: Box::new(|expected: &String, observed: &String| expected == observed),
        applicable: Box::new(
            |current: &Score, _target: &String, payload: &PinPayload, _position: &BigInt| {
                match payload {
                    PinPayload::ScorePitchV2(points) => {
                        pin_transfer::validate(&current.note, points)
                    }
                    _ => Err(TransferError::InvalidPoints),
                }
            },
        ),
        artifact_key: Box::new(|current: &Score, _target: &String, payload: &PinPayload| {
            (
                current.note.clone(),
                current.frames_per_tick.clone(),
                payload.clone(),
            )
        }),
    }
}

fn neighborhood(frames: &[u64], span: &(u64, u64)) -> Vec<u64> {
    frames
        .iter()
        .take(span.1.saturating_add(1) as usize)
        .skip(span.0.saturating_sub(1) as usize)
        .cloned()
        .collect()
}

fn content_adapter() -> ContentAdapter {
    Adapter {
        align: Box::new(|current: &Frames, _target: &(), _position: &(u64, u64)| current.1.clone()),
        project: Box::new(
            |current: &Frames, _target: &(), _payload: &(), span: &(u64, u64)| {
                neighborhood(&current.0, span)
            },
        ),
        accepts: Box::new(|expected: &Vec<u64>, observed: &Vec<u64>| expected == observed),
        applicable: Box::new(
            |current: &Frames, _target: &(), _payload: &(), span: &(u64, u64)| {
                if span.0 < span.1 && span.1 <= current.0.len() as u64 {
                    Ok(())
                } else {
                    Err(current.0.len() as u64)
                }
            },
        ),
        artifact_key: Box::new(|current: &Frames, _target: &(), _payload: &()| {
            let flat = current
                .1
                .iter()
                .flat_map(|span| neighborhood(&current.0, span))
                .collect::<Vec<_>>();
            (flat, current.1.clone())
        }),
    }
}

fn score_interpreter() -> ScoreInterpreter {
    ScoreInterpreter {
        key: "check.scoreRegionV1".to_owned(),
        version: 1,
        validate: Box::new(|_| Ok(())),
        evaluate: Box::new(|pin: &ScoreCapture, current: &Score| {
            inspect_binding(&score_adapter(), pin, current)
        }),
    }
}

fn content_interpreter() -> ContentInterpreter {
    ContentInterpreter {
        key: "check.localFeatureV1".to_owned(),
        version: 1,
        validate: Box::new(|pin: &ContentCapture| {
            if pin.support.is_empty() {
                Err("empty support".to_owned())
            } else {
                Ok(())
            }
        }),
        evaluate: Box::new(|pin: &ContentCapture, current: &Frames| {
            inspect_binding(&content_adapter(), pin, current)
        }),
    }
}

fn other_anchor() -> ContentInterpreter {
    let mut anchor = content_interpreter();
    anchor.validate = Box::new(|_| Err("conflicting registration".to_owned()));
    anchor
}

fn score_registry_of(name: &str) -> Vec<ScoreInterpreter> {
    match name {
        "score" => vec![score_interpreter()],
        _ => Vec::new(),
    }
}

fn content_registry_of(name: &str) -> Vec<ContentInterpreter> {
    match name {
        "content" => vec![content_interpreter()],
        "none" => Vec::new(),
        "duplicate" => vec![content_interpreter(), other_anchor()],
        "duplicateRev" => vec![other_anchor(), content_interpreter()],
        "newerVersion" => {
            let mut newer = other_anchor();
            newer.version = 2;
            vec![newer, content_interpreter()]
        }
        _ => Vec::new(),
    }
}

fn score_binding(value: &Value) -> Result<ScoreCapture, String> {
    let fields = object(value)?;
    Ok(Binding {
        target: string(required(fields, "target")?)?,
        payload: pin_payload(required(fields, "payload")?)?,
        position: big_int(required(fields, "position")?)?,
        support: string(required(fields, "support")?)?,
    })
}

fn content_binding(value: &Value) -> Result<ContentCapture, String> {
    let fields = object(value)?;
    unit(required(fields, "target")?)?;
    unit(required(fields, "payload")?)?;
    let [row, col] = arguments::<2>(required(fields, "position")?)?;
    Ok(Binding {
        target: (),
        payload: (),
        position: (nat(row)?, nat(col)?),
        support: array(required(fields, "support")?)?
            .iter()
            .map(nat)
            .collect::<Result<Vec<_>, String>>()?,
    })
}

fn score_description(value: &Value) -> Result<Description<ScoreCapture>, String> {
    let fields = object(value)?;
    Ok(Description {
        interpreter: string(required(fields, "interpreter")?)?,
        version: nat(required(fields, "version")?)?,
        capture: score_binding(required(fields, "capture")?)?,
    })
}

fn content_description(value: &Value) -> Result<Description<ContentCapture>, String> {
    let fields = object(value)?;
    Ok(Description {
        interpreter: string(required(fields, "interpreter")?)?,
        version: nat(required(fields, "version")?)?,
        capture: content_binding(required(fields, "capture")?)?,
    })
}

fn frames_pair(frames: &Value, spans: &Value) -> Result<Frames, String> {
    let frames = array(frames)?
        .iter()
        .map(nat)
        .collect::<Result<Vec<_>, String>>()?;
    let spans = array(spans)?
        .iter()
        .map(|span| {
            let [start, end] = arguments::<2>(span)?;
            Ok((nat(start)?, nat(end)?))
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok((frames, spans))
}

fn evidence_json<Position, Support, Failure>(
    evidence: &Evidence<Position, Support, Failure>,
    position_json: impl Fn(&Position) -> Value,
    support_json: impl Fn(&Support) -> Value,
    failure_json: impl Fn(&Failure) -> Value,
) -> Value {
    let prefix = "NeumeCore.Generic.PinBinding.Evidence";
    match evidence {
        Evidence::Missing { original } => {
            tag(&format!("{prefix}.missing"), vec![position_json(original)])
        }
        Evidence::Ambiguous {
            first,
            second,
            rest,
        } => tag(
            &format!("{prefix}.ambiguous"),
            vec![
                position_json(first),
                position_json(second),
                Value::Array(rest.iter().map(&position_json).collect()),
            ],
        ),
        Evidence::Changed {
            position,
            expected,
            observed,
        } => tag(
            &format!("{prefix}.changed"),
            vec![
                position_json(position),
                support_json(expected),
                support_json(observed),
            ],
        ),
        Evidence::Rejected { position, reason } => tag(
            &format!("{prefix}.rejected"),
            vec![position_json(position), failure_json(reason)],
        ),
        Evidence::Matched {
            original,
            position,
            expected,
            observed,
        } => tag(
            &format!("{prefix}.matched"),
            vec![
                position_json(original),
                position_json(position),
                support_json(expected),
                support_json(observed),
            ],
        ),
    }
}

fn score_evidence_json(evidence: &ScoreEvidence) -> Value {
    evidence_json(
        evidence,
        integer_json,
        |support| json!(support),
        transfer_error_json,
    )
}

fn content_evidence_json(evidence: &ContentEvidence) -> Value {
    evidence_json(
        evidence,
        |position| json!([position.0, position.1]),
        |support| json!(support),
        |failure| json!(failure),
    )
}

fn anchor_error_json(error: &Error) -> Value {
    let prefix = "NeumeCore.Generic.Anchor.Error";
    match error {
        Error::MissingInterpreter(key) => {
            tag(&format!("{prefix}.missingInterpreter"), vec![json!(key)])
        }
        Error::DuplicateInterpreter(key, version) => tag(
            &format!("{prefix}.duplicateInterpreter"),
            vec![json!(key), json!(version)],
        ),
        Error::UnsupportedVersion(key, version) => tag(
            &format!("{prefix}.unsupportedVersion"),
            vec![json!(key), json!(version)],
        ),
        Error::InvalidCapture(key, version, detail) => tag(
            &format!("{prefix}.invalidCapture"),
            vec![json!(key), json!(version), json!(detail)],
        ),
    }
}

fn anchor_evidence_result_json<T>(
    result: Result<T, Error>,
    encode: impl FnOnce(&T) -> Value,
) -> Value {
    match result {
        Ok(evidence) => json!({ "ok": encode(&evidence) }),
        Err(error) => json!({ "error": anchor_error_json(&error) }),
    }
}

fn test_evidence(value: &Value) -> Result<TestEvidence, String> {
    let (name, _) = tagged(value)?;
    let prefix = "NeumeCore.Generic.PinBinding.Evidence";
    match name {
        "NeumeCore.Generic.PinBinding.Evidence.missing" => {
            let [original] = tagged_arguments(value, name)?;
            Ok(Evidence::Missing {
                original: nat(original)?,
            })
        }
        "NeumeCore.Generic.PinBinding.Evidence.ambiguous" => {
            let [first, second, rest] = tagged_arguments(value, name)?;
            Ok(Evidence::Ambiguous {
                first: nat(first)?,
                second: nat(second)?,
                rest: array(rest)?
                    .iter()
                    .map(nat)
                    .collect::<Result<Vec<_>, String>>()?,
            })
        }
        "NeumeCore.Generic.PinBinding.Evidence.changed" => {
            let [position, expected, observed] = tagged_arguments(value, name)?;
            unit(expected)?;
            unit(observed)?;
            Ok(Evidence::Changed {
                position: nat(position)?,
                expected: (),
                observed: (),
            })
        }
        "NeumeCore.Generic.PinBinding.Evidence.rejected" => {
            let [position, reason] = tagged_arguments(value, name)?;
            Ok(Evidence::Rejected {
                position: nat(position)?,
                reason: string(reason)?,
            })
        }
        "NeumeCore.Generic.PinBinding.Evidence.matched" => {
            let [original, position, expected, observed] = tagged_arguments(value, name)?;
            unit(expected)?;
            unit(observed)?;
            Ok(Evidence::Matched {
                original: nat(original)?,
                position: nat(position)?,
                expected: (),
                observed: (),
            })
        }
        other => Err(format!(
            "unknown evidence constructor: `{other}` (prefix {prefix})"
        )),
    }
}

fn test_evidence_json(evidence: &TestEvidence) -> Value {
    evidence_json(
        evidence,
        |position| json!(position),
        |_| Value::Null,
        |reason| json!(reason),
    )
}

fn condition_value(value: &Value) -> Result<TestCondition, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.Generic.Anchor.Condition.leaf" => {
            let [evidence] = tagged_arguments(value, name)?;
            Ok(Condition::Leaf(test_evidence(evidence)?))
        }
        "NeumeCore.Generic.Anchor.Condition.allOf" => {
            let [first, rest] = tagged_arguments(value, name)?;
            Ok(Condition::AllOf {
                first: Box::new(condition_value(first)?),
                rest: array(rest)?
                    .iter()
                    .map(condition_value)
                    .collect::<Result<Vec<_>, String>>()?,
            })
        }
        "NeumeCore.Generic.Anchor.Condition.anyOf" => {
            let [first, rest] = tagged_arguments(value, name)?;
            Ok(Condition::AnyOf {
                first: Box::new(condition_value(first)?),
                rest: array(rest)?
                    .iter()
                    .map(condition_value)
                    .collect::<Result<Vec<_>, String>>()?,
            })
        }
        other => Err(format!("unknown Condition constructor: `{other}`")),
    }
}

fn gate_value(value: &Value) -> Result<TestGate, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.Generic.Anchor.Gate.leaf" => {
            let [evidence] = tagged_arguments(value, name)?;
            Ok(Gate::Leaf(test_evidence(evidence)?))
        }
        "NeumeCore.Generic.Anchor.Gate.allOf" => {
            let [first, rest] = tagged_arguments(value, name)?;
            Ok(Gate::AllOf {
                first: Box::new(gate_value(first)?),
                rest: array(rest)?
                    .iter()
                    .map(gate_value)
                    .collect::<Result<Vec<_>, String>>()?,
            })
        }
        other => Err(format!("unknown Gate constructor: `{other}`")),
    }
}

fn guarded_value(value: &Value) -> Result<TestGuarded, String> {
    let fields = object(value)?;
    let gate = gate_value(required(fields, "gate")?)?;
    let choice = match fields.get("choice") {
        None | Some(Value::Null) => None,
        Some(value) => Some(condition_value(value)?),
    };
    Ok(Guarded { gate, choice })
}

fn verdict_json(verdict: &Verdict<u64>) -> Value {
    let prefix = "NeumeCore.Generic.Anchor.Verdict";
    match verdict {
        Verdict::Missing { position } => tag(&format!("{prefix}.missing"), vec![json!(position)]),
        Verdict::Ambiguous {
            first,
            second,
            rest,
        } => tag(
            &format!("{prefix}.ambiguous"),
            vec![json!(first), json!(second), json!(rest)],
        ),
        Verdict::NeedsRebind { position } => {
            tag(&format!("{prefix}.needsRebind"), vec![json!(position)])
        }
        Verdict::Inapplicable { position } => {
            tag(&format!("{prefix}.inapplicable"), vec![json!(position)])
        }
        Verdict::Matched { original, position } => tag(
            &format!("{prefix}.matched"),
            vec![json!(original), json!(position)],
        ),
    }
}

fn inspect_binding_call(value: &Value) -> Result<Value, String> {
    let items = array(value)?;
    match items.len() {
        2 => {
            let pin = score_binding(&items[0])?;
            let current = score(&items[1])?;
            let evidence = inspect_binding(&score_adapter(), &pin, &current);
            Ok(score_evidence_json(&evidence))
        }
        3 => {
            let pin = content_binding(&items[0])?;
            let current = frames_pair(&items[1], &items[2])?;
            let evidence = inspect_binding(&content_adapter(), &pin, &current);
            Ok(content_evidence_json(&evidence))
        }
        count => Err(format!(
            "PinBinding.inspectBinding expects 2 (score) or 3 (content) arguments, got {count}"
        )),
    }
}

fn evaluate_call(value: &Value) -> Result<Value, String> {
    let items = array(value)?;
    match items.len() {
        3 => {
            let registry = score_registry_of(&string(&items[0])?);
            let saved = score_description(&items[1])?;
            let context = score(&items[2])?;
            let result = anchor::evaluate(&registry, &saved, &context);
            Ok(match result {
                Ok(evidence) => json!({ "ok": score_evidence_json(&evidence) }),
                Err(error) => json!({ "error": anchor_error_json(&error) }),
            })
        }
        4 => {
            let registry = content_registry_of(&string(&items[0])?);
            let saved = content_description(&items[1])?;
            let context = frames_pair(&items[2], &items[3])?;
            let result = anchor::evaluate(&registry, &saved, &context);
            Ok(anchor_evidence_result_json(result, content_evidence_json))
        }
        count => Err(format!(
            "Anchor.evaluate expects 3 (score) or 4 (content) arguments, got {count}"
        )),
    }
}

fn call(op: &str, value: &Value) -> Result<Value, String> {
    match op {
        "NeumeCore.Generic.PinBinding.inspectBinding" => inspect_binding_call(value),
        "NeumeCore.Generic.Anchor.evaluate" => evaluate_call(value),
        "NeumeCore.Generic.Anchor.Condition.evidence" => {
            let condition = condition_value(value)?;
            Ok(Value::Array(
                condition
                    .evidence()
                    .iter()
                    .map(test_evidence_json)
                    .collect(),
            ))
        }
        "NeumeCore.Generic.Anchor.Condition.summary" => {
            Ok(verdict_json(&condition_value(value)?.summary()))
        }
        "NeumeCore.Generic.Anchor.Guarded.evidence" => {
            let guarded = guarded_value(value)?;
            Ok(Value::Array(
                guarded.evidence().iter().map(test_evidence_json).collect(),
            ))
        }
        "NeumeCore.Generic.Anchor.Guarded.summary" => {
            Ok(verdict_json(&guarded_value(value)?.summary()))
        }
        other => Err(format!("unknown Anchor op `{other}`")),
    }
}

#[test]
fn anchor_suite_replays_all_traces() {
    let (op_count, trace_count) = replay_suite_with_id("Anchor", 25, |_, op, args| call(op, args));
    assert_eq!(op_count, 0, "Anchor suite has only trace vectors");
    assert_eq!(trace_count, 25, "every Anchor trace must be consumed");

    let vectors = load_suite("Anchor");
    let mut steps = 0;
    let mut unique = BTreeSet::new();
    for vector in &vectors {
        assert_eq!(
            vector.get("level").and_then(Value::as_str),
            Some("trace"),
            "Anchor vector must be a trace: {vector}"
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
    assert_eq!(steps, 37, "unexpected Anchor step count");
    let expected: BTreeSet<String> = [
        "NeumeCore.Generic.Anchor.Condition.evidence",
        "NeumeCore.Generic.Anchor.Condition.summary",
        "NeumeCore.Generic.Anchor.evaluate",
        "NeumeCore.Generic.Anchor.Guarded.evidence",
        "NeumeCore.Generic.Anchor.Guarded.summary",
        "NeumeCore.Generic.PinBinding.inspectBinding",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    assert_eq!(unique, expected, "unexpected Anchor operation coverage");
}

#[test]
fn malformed_anchor_inputs_are_explicit_errors() {
    let cases = [
        (
            "NeumeCore.Generic.Anchor.evaluate",
            json!("not an argument array"),
        ),
        (
            "NeumeCore.Generic.Anchor.evaluate",
            json!(["score", { "interpreter": "check.scoreRegionV1" }]),
        ),
        ("NeumeCore.Generic.Anchor.evaluate", json!([17, {}, {}])),
        (
            "NeumeCore.Generic.Anchor.evaluate",
            json!([
                "content",
                {
                    "interpreter": "check.localFeatureV1",
                    "version": 1,
                    "capture": { "target": null, "payload": null, "position": [1, 2], "support": [1] }
                },
                [1, "bad"],
                [[1, 2]]
            ]),
        ),
        (
            "NeumeCore.Generic.PinBinding.inspectBinding",
            json!([{ "target": "note" }, {}]),
        ),
        (
            "NeumeCore.Generic.PinBinding.inspectBinding",
            json!([
                { "target": null, "payload": null, "position": [1, 2], "support": [1] },
                [1, 2],
                [[1, 2, 3]]
            ]),
        ),
        ("NeumeCore.Generic.PinBinding.inspectBinding", json!([])),
        (
            "NeumeCore.Generic.Anchor.Condition.evidence",
            json!({ "$tag": "NeumeCore.Generic.Anchor.Condition.unknown" }),
        ),
        (
            "NeumeCore.Generic.Anchor.Condition.summary",
            json!({
                "$tag": "NeumeCore.Generic.Anchor.Condition.leaf",
                "$args": []
            }),
        ),
        (
            "NeumeCore.Generic.Anchor.Condition.summary",
            json!({
                "$tag": "NeumeCore.Generic.Anchor.Condition.allOf",
                "$args": [
                    { "$tag": "NeumeCore.Generic.Anchor.Condition.leaf",
                      "$args": [{ "$tag": "NeumeCore.Generic.PinBinding.Evidence.missing", "$args": [1] }] },
                    "not a rest list"
                ]
            }),
        ),
        (
            "NeumeCore.Generic.Anchor.Guarded.summary",
            json!({ "choice": null }),
        ),
        (
            "NeumeCore.Generic.Anchor.Guarded.summary",
            json!({
                "gate": { "$tag": "NeumeCore.Generic.Anchor.Gate.allOf",
                          "$args": [{ "$tag": "NeumeCore.Generic.Anchor.Gate.leaf", "$args": [] }, []] },
                "choice": null
            }),
        ),
        ("NeumeCore.Generic.Anchor.notAnOp", json!([])),
    ];
    for (op, args) in cases {
        assert!(
            call(op, &args).is_err(),
            "malformed input must be rejected explicitly: {op} {args}"
        );
    }
}
