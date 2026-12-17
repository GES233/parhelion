mod common;

use common::{
    load_suite,
    phonology::{memberships_json, syllable_items},
    replay_suite,
};
use parhelion::phonology::syllable::derive_groups;
use serde_json::Value;

fn call(op: &str, value: &Value) -> Result<Value, String> {
    match op {
        "NeumeCore.deriveGroups" => Ok(memberships_json(&derive_groups(&syllable_items(value)?))),
        _ => Err(format!("unsupported op `{op}`")),
    }
}

#[test]
fn syllable_vectors_pass() {
    for vector in load_suite("Syllable") {
        assert!(
            vector.get("fixtures").is_none_or(|fixtures| {
                fixtures
                    .as_array()
                    .is_some_and(|fixtures| fixtures.is_empty())
            }),
            "Syllable does not accept host fixtures"
        );
    }
    let (op_count, trace_count) = replay_suite("Syllable", 10, call);
    assert_eq!((op_count, trace_count), (10, 0));
    eprintln!("Syllable: 10/10 vectors passed (10 op, 0 trace)");
}
