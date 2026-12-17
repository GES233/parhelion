mod common;

use common::{
    load_suite,
    phonology::{
        memberships, memberships_json, segment_ref, segment_ref_json, syllable_items, units,
        units_json,
    },
    replay_suite_with_id,
};
use parhelion::phonology::{
    phonology_ref::{SegmentRef, redirect, resolve, segment_of, units_from_groups},
    syllable::derive_groups,
};
use serde_json::{Value, json};

fn phonemes(values: &[&str]) -> Option<Vec<String>> {
    Some(values.iter().map(|value| (*value).to_owned()).collect())
}

fn oracle(note_id: &str) -> Option<Vec<String>> {
    match note_id {
        "a" => phonemes(&["l", "a"]),
        "b" | "c" => phonemes(&["a"]),
        "d" => phonemes(&["m", "i"]),
        _ => None,
    }
}

fn missing_d(note_id: &str) -> Option<Vec<String>> {
    if note_id == "d" {
        None
    } else {
        oracle(note_id)
    }
}

fn shortened_c(note_id: &str) -> Option<Vec<String>> {
    if note_id == "c" {
        phonemes(&[])
    } else {
        oracle(note_id)
    }
}

fn resolve_json(result: Result<String, SegmentRef>) -> Value {
    match result {
        Ok(phoneme) => json!({ "ok": phoneme }),
        Err(reference) => json!({ "error": segment_ref_json(&reference) }),
    }
}

fn call(vector_id: &str, op: &str, value: &Value) -> Result<Value, String> {
    match op {
        "NeumeCore.deriveGroups" => Ok(memberships_json(&derive_groups(&syllable_items(value)?))),
        "NeumeCore.unitsFromGroups" => Ok(units_json(&units_from_groups(&memberships(value)?))),
        "NeumeCore.segmentOf" => {
            let [membership, index] = common::arguments(value)?;
            let membership = common::phonology::membership(membership)?;
            Ok(segment_ref_json(&segment_of(
                &membership,
                common::version(index)?,
            )))
        }
        "NeumeCore.resolve" => {
            let [reference, units] = common::arguments(value)?;
            let reference = segment_ref(reference)?;
            let units = self::units(units)?;
            let result = match vector_id {
                "D03h" => resolve(&reference, &units, missing_d),
                "D03m" => resolve(&reference, &units, shortened_c),
                _ => resolve(&reference, &units, oracle),
            };
            Ok(resolve_json(result))
        }
        "NeumeCore.redirect" => {
            let [anchor, memberships, reference] = common::arguments(value)?;
            let result = redirect(
                &common::string(anchor)?,
                &self::memberships(memberships)?,
                &segment_ref(reference)?,
            );
            Ok(result.as_ref().map_or(Value::Null, segment_ref_json))
        }
        _ => Err(format!("unsupported op `{op}`")),
    }
}

#[test]
fn phonology_ref_vectors_pass() {
    let expected_fixtures = vec![json!("oracle"), json!("missingD"), json!("shortenedC")];
    for vector in load_suite("PhonologyRef") {
        let fixtures = vector
            .get("fixtures")
            .and_then(Value::as_array)
            .expect("PhonologyRef vector must declare fixtures");
        assert_eq!(
            fixtures, &expected_fixtures,
            "unknown PhonologyRef fixture set"
        );
    }
    let (op_count, trace_count) = replay_suite_with_id("PhonologyRef", 13, call);
    assert_eq!((op_count, trace_count), (9, 4));
    eprintln!("PhonologyRef: 13/13 vectors passed (9 op, 4 trace)");
}
