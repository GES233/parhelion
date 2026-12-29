mod common;

use common::{
    arguments, big_int, coord_json, coord_value, load_suite, replay_suite,
    svs::{pitch, pitch_json, pitch_projection_json},
    tag, version,
};
use parhelion::pitch::{Pitch, PitchError};
use serde_json::Value;

fn result_json(result: Result<Pitch, PitchError>) -> Value {
    match result {
        Ok(pitch) => serde_json::json!({"ok": pitch_json(&pitch)}),
        Err(PitchError::NonPositiveRatio(value)) => serde_json::json!({
            "error": tag(
                "NeumeCore.PitchError.nonPositiveRatio",
                vec![coord_json(&value)],
            ),
        }),
        Err(PitchError::ZeroDivisions) => serde_json::json!({
            "error": tag("NeumeCore.PitchError.zeroDivisions", vec![]),
        }),
    }
}

fn call(op: &str, value: &Value) -> Result<Value, String> {
    match op {
        "NeumeCore.Pitch.ofRatio" => Ok(result_json(Pitch::of_ratio(coord_value(value)?))),
        "NeumeCore.Pitch.ofEdo" => {
            let [divisions, step] = arguments(value)?;
            Ok(result_json(Pitch::of_edo(
                version(divisions)?,
                big_int(step)?,
            )))
        }
        "NeumeCore.Pitch.ofCents" => Ok(pitch_json(&Pitch::of_cents(coord_value(value)?))),
        "NeumeCore.Pitch.exact" => Ok(pitch_projection_json(&pitch(value)?.exact())),
        "NeumeCore.Pitch.toMidi?" => Ok(pitch(value)?
            .to_midi()
            .as_ref()
            .map_or(Value::Null, coord_json)),
        "NeumeCore.Pitch.toFrequencyRatio?" => Ok(pitch(value)?
            .to_frequency_ratio()
            .as_ref()
            .map_or(Value::Null, coord_json)),
        _ => Err(format!("unsupported Pitch op `{op}`")),
    }
}

#[test]
fn pitch_vectors_pass() {
    let vectors = load_suite("Pitch");
    for vector in &vectors {
        assert!(
            vector.get("fixtures").is_none(),
            "Pitch vectors must not require fixtures"
        );
    }
    let (op_count, trace_count) = replay_suite("Pitch", 14, call);
    assert_eq!((op_count, trace_count), (14, 0));
    eprintln!("Pitch: 14/14 vectors passed (14 op)");
}
