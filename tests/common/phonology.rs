use parhelion::phonology::{
    phonology_ref::SegmentRef,
    syllable::{Membership, SyllableItem},
};
use serde_json::{Value, json};

use super::{arguments, array, id_list, object, required, string, tag, tagged, version};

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

fn bool_json(value: bool) -> Value {
    tag(if value { "true" } else { "false" }, vec![])
}

pub fn syllable_item(value: &Value) -> Result<SyllableItem, String> {
    let fields = object(value)?;
    Ok(SyllableItem {
        id: string(required(fields, "id")?)?,
        start_tick: version(required(fields, "startTick")?)?,
        end_tick: version(required(fields, "endTick")?)?,
        flagged: bool_value(required(fields, "flagged")?)?,
    })
}

pub fn syllable_items(value: &Value) -> Result<Vec<SyllableItem>, String> {
    array(value)?.iter().map(syllable_item).collect()
}

pub fn membership(value: &Value) -> Result<Membership, String> {
    let fields = object(value)?;
    Ok(Membership {
        id: string(required(fields, "id")?)?,
        head_id: string(required(fields, "headId")?)?,
        member_index: version(required(fields, "memberIndex")?)?,
        is_continuation: bool_value(required(fields, "isContinuation")?)?,
    })
}

pub fn memberships(value: &Value) -> Result<Vec<Membership>, String> {
    array(value)?.iter().map(membership).collect()
}

pub fn membership_json(membership: &Membership) -> Value {
    json!({
        "id": membership.id,
        "headId": membership.head_id,
        "memberIndex": membership.member_index,
        "isContinuation": bool_json(membership.is_continuation),
    })
}

pub fn memberships_json(memberships: &[Membership]) -> Value {
    Value::Array(memberships.iter().map(membership_json).collect())
}

pub fn segment_ref(value: &Value) -> Result<SegmentRef, String> {
    let fields = object(value)?;
    Ok(SegmentRef {
        unit: string(required(fields, "unit")?)?,
        member: version(required(fields, "member")?)?,
        index: version(required(fields, "index")?)?,
    })
}

pub fn segment_ref_json(reference: &SegmentRef) -> Value {
    json!({
        "unit": reference.unit,
        "member": reference.member,
        "index": reference.index,
    })
}

pub fn units(value: &Value) -> Result<Vec<(String, Vec<String>)>, String> {
    array(value)?
        .iter()
        .map(|entry| {
            let [unit, members] = arguments(entry)?;
            Ok((string(unit)?, id_list(members)?))
        })
        .collect()
}

pub fn units_json(units: &[(String, Vec<String>)]) -> Value {
    Value::Array(units.iter().map(|entry| json!(entry)).collect())
}
