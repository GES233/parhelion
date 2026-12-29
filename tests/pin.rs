mod common;

use std::str::FromStr;

use common::{
    arguments, array, big_int, coord_json, coord_value, id_list, load_suite, object,
    phonology::membership, replay_suite_with_id, required, string, svs::pitch, tag, tagged,
    tagged_arguments, version,
};
use num_bigint::BigInt;
use parhelion::{
    editing::{
        check_engine::{PortRef, resolve_one},
        track::EditPatch,
        workspace::Workspace,
    },
    pin::{
        BaseSchema, Carrier, Descriptor, PayloadSchema, PhonemeCorrespondenceV1, PinNote,
        ScoreRegionV1, batch_requires_probe, can_replace, derive_phoneme_correspondence_v1,
        derive_score_region_v1, describe, lower_pitch_v2, pin_channel_spec,
    },
    temporal::{
        anchor::{Anchor, Ordinal},
        coord::Coord,
    },
};
use serde_json::{Number, Value, json};

type TestWorkspace = Workspace<String, String, String, String>;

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

fn optional_string(value: &Value) -> Result<Option<String>, String> {
    if value.is_null() {
        Ok(None)
    } else {
        string(value).map(Some)
    }
}

fn phoneme_pair(value: &Value) -> Result<(String, String), String> {
    let [syllable, phoneme] = arguments(value)?;
    Ok((string(syllable)?, string(phoneme)?))
}

fn pin_note(value: &Value) -> Result<PinNote, String> {
    let fields = object(value)?;
    let explicit_phonemes = match required(fields, "explicitPhonemes")? {
        Value::Null => None,
        value => Some(
            array(value)?
                .iter()
                .map(phoneme_pair)
                .collect::<Result<Vec<_>, _>>()?,
        ),
    };
    Ok(PinNote {
        id: string(required(fields, "id")?)?,
        start_tick: version(required(fields, "startTick")?)?,
        end_tick: version(required(fields, "endTick")?)?,
        pitch: pitch(required(fields, "pitch")?)?,
        lyric: optional_string(required(fields, "lyric")?)?,
        explicit_phonemes,
        melisma_flag: bool_value(required(fields, "melismaFlag")?)?,
    })
}

fn pin_notes(value: &Value) -> Result<Vec<PinNote>, String> {
    array(value)?.iter().map(pin_note).collect()
}

fn payload_schema(value: &Value) -> Result<PayloadSchema, String> {
    match tagged(value)? {
        ("NeumeCore.PayloadSchema.scorePitchV2", []) => Ok(PayloadSchema::ScorePitchV2),
        ("NeumeCore.PayloadSchema.pitchOffsetV2", []) => Ok(PayloadSchema::PitchOffsetV2),
        ("NeumeCore.PayloadSchema.phonemeDurationV2", []) => Ok(PayloadSchema::PhonemeDurationV2),
        ("NeumeCore.PayloadSchema.pitchCurveV2", []) => Ok(PayloadSchema::PitchCurveV2),
        ("NeumeCore.PayloadSchema.modelOutputV1", []) => Ok(PayloadSchema::ModelOutputV1),
        (name, _) => Err(format!("unknown PayloadSchema constructor: `{name}`")),
    }
}

fn payload_schema_json(schema: PayloadSchema) -> Value {
    let name = match schema {
        PayloadSchema::ScorePitchV2 => "scorePitchV2",
        PayloadSchema::PitchOffsetV2 => "pitchOffsetV2",
        PayloadSchema::PhonemeDurationV2 => "phonemeDurationV2",
        PayloadSchema::PitchCurveV2 => "pitchCurveV2",
        PayloadSchema::ModelOutputV1 => "modelOutputV1",
    };
    tag(&format!("NeumeCore.PayloadSchema.{name}"), vec![])
}

fn descriptor_json(descriptor: &Descriptor) -> Value {
    let base_schema = match descriptor.base_schema {
        BaseSchema::ScoreRegionV1 => "scoreRegionV1",
        BaseSchema::PhonemeCorrespondenceV1 => "phonemeCorrespondenceV1",
        BaseSchema::ModelOutputBaseV1 => "modelOutputBaseV1",
    };
    let carrier = match descriptor.carrier {
        Carrier::Score => "score",
        Carrier::Phonology => "phonology",
        Carrier::Correspondence => "correspondence",
        Carrier::ModelOutput => "modelOutput",
    };
    json!({
        "payloadSchema": payload_schema_json(descriptor.payload_schema),
        "baseSchema": tag(&format!("NeumeCore.BaseSchema.{base_schema}"), vec![]),
        "carrier": tag(&format!("NeumeCore.Carrier.{carrier}"), vec![]),
    })
}

fn score_region_json(region: &ScoreRegionV1) -> Value {
    json!({
        "trackId": region.track_id,
        "noteId": region.note_id,
        "coordinates": region.coordinates,
    })
}

fn correspondence_json(correspondence: &PhonemeCorrespondenceV1) -> Value {
    json!({
        "trackId": correspondence.track_id,
        "noteId": correspondence.note_id,
        "unitHead": correspondence.unit_head,
        "members": correspondence.members.iter().map(|member| json!({
            "noteId": member.note_id,
            "lyric": member.lyric,
            "phonemes": member.phonemes,
        })).collect::<Vec<_>>(),
        "phonologyDigest": correspondence.phonology_digest,
    })
}

fn integer_json(value: &BigInt) -> Value {
    Value::Number(Number::from_str(&value.to_string()).expect("BigInt must be a JSON integer"))
}

fn pitch_offsets(value: &Value) -> Result<Vec<(BigInt, Coord)>, String> {
    array(value)?
        .iter()
        .map(|entry| {
            let [offset, value] = arguments(entry)?;
            Ok((big_int(offset)?, coord_value(value)?))
        })
        .collect()
}

fn lowered_pitch_json(values: &[(BigInt, Coord)]) -> Value {
    Value::Array(
        values
            .iter()
            .map(|(offset, value)| json!([integer_json(offset), coord_json(value)]))
            .collect(),
    )
}

fn test_workspace(value: &Value) -> Result<TestWorkspace, String> {
    let expected = json!({
        "id": "ws",
        "editVersion": 0,
        "tracks": [],
        "globals": [["global:tempo", {
            "id": "global:tempo",
            "kind": {"$tag": "NeumeCore.TrackKind.tempo"},
            "name": null,
            "metadata": "",
            "extras": "",
            "space": {"ids": [], "version": 0, "log": [], "baseVersion": 0, "seen": []},
            "spansByVersion": [],
            "versionClock": [],
            "elementsById": [],
            "patches": [],
            "deadPatches": [],
            "seenPatchIds": [],
        }]],
        "seenTrackIds": ["global:tempo"],
        "nextPatchSeq": 0,
        "tempoStepsByEditVersion": [[0, []]],
        "tpqn": 480,
        "frameRate": null,
        "timeSigs": [[1, 4, 4]],
    });
    if value != &expected {
        return Err("unsupported Pin testWorkspace fixture".to_owned());
    }
    Ok(TestWorkspace::empty(
        "ws".to_owned(),
        String::new(),
        String::new(),
        480,
        None,
    ))
}

fn test_patch(value: &Value) -> Result<EditPatch<String>, String> {
    let fields = object(value)?;
    let anchor = required(fields, "anchor")?;
    let [ordinal] = tagged_arguments(anchor, "NeumeCore.Anchor.ordinal")?;
    let ordinal = object(ordinal)?;
    Ok(EditPatch {
        id: optional_string(required(fields, "id")?)?,
        track_id: string(required(fields, "trackId")?)?,
        anchor: Anchor::Ordinal(Ordinal {
            refs: id_list(required(ordinal, "refs")?)?,
            adjacent: bool_value(required(ordinal, "adjacent")?)?,
            at_version: version(required(ordinal, "atVersion")?)?,
        }),
        channel: string(required(fields, "channel")?)?,
        base_digest: string(required(fields, "baseDigest")?)?,
        anchor_version: version(required(fields, "anchorVersion")?)?,
        payload: string(required(fields, "payload")?)?,
    })
}

fn call(op: &str, value: &Value) -> Result<Value, String> {
    match op {
        "NeumeCore.describe" => Ok(descriptor_json(&describe(payload_schema(value)?))),
        "NeumeCore.deriveScoreRegionV1" => {
            let [track_id, note] = arguments(value)?;
            Ok(score_region_json(&derive_score_region_v1(
                &string(track_id)?,
                &pin_note(note)?,
            )))
        }
        "NeumeCore.derivePhonemeCorrespondenceV1" => {
            let [track_id, note, membership_value, members, digest] = arguments(value)?;
            Ok(correspondence_json(&derive_phoneme_correspondence_v1(
                &string(track_id)?,
                &pin_note(note)?,
                &membership(membership_value)?,
                &pin_notes(members)?,
                optional_string(digest)?,
            )))
        }
        "NeumeCore.canReplace" => {
            let [old, new] = arguments(value)?;
            Ok(bool_json(can_replace(
                payload_schema(old)?,
                payload_schema(new)?,
            )))
        }
        "NeumeCore.batchRequiresProbe" => {
            let schemas = array(value)?
                .iter()
                .map(payload_schema)
                .collect::<Result<Vec<_>, _>>()?;
            Ok(bool_json(batch_requires_probe(&schemas)))
        }
        "NeumeCore.lowerPitchV2" => {
            let [note_start, offsets] = arguments(value)?;
            Ok(lowered_pitch_json(&lower_pitch_v2(
                version(note_start)?,
                &pitch_offsets(offsets)?,
            )))
        }
        "NeumeCore.Resolve.resolveOne" => {
            let [workspace, patch] = arguments(value)?;
            let workspace = test_workspace(workspace)?;
            let patch = test_patch(patch)?;
            let spec = pin_channel_spec(
                |_: &TestWorkspace, _: &EditPatch<String>| -> Result<String, String> {
                    Err("projection must not run".to_owned())
                },
                |_: &EditPatch<String>, payload: &String| {
                    vec![(
                        PortRef {
                            node: "a".to_owned(),
                            port: "pitch".to_owned(),
                        },
                        payload.clone(),
                    )]
                },
            );
            resolve_one(&|_: &String| "fresh".to_owned(), &workspace, &patch, &spec)
                .map(|payload| json!({ "ok": payload }))
                .map_err(|entry| format!("Pin probe unexpectedly failed: {entry:?}"))
        }
        _ => Err(format!("unsupported op `{op}`")),
    }
}

fn call_step(vector: &Value, index: usize) -> Result<Value, String> {
    let step = vector
        .get("steps")
        .and_then(Value::as_array)
        .and_then(|steps| steps.get(index))
        .ok_or_else(|| format!("missing trace step {index}"))?;
    let op = step
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| "trace step is missing `op`".to_owned())?;
    let args = step
        .get("args")
        .ok_or_else(|| "trace step is missing `args`".to_owned())?;
    call(op, args)
}

fn trace_final(
    vector: &Value,
    score_base: &Value,
    correspondence_base: &Value,
) -> Result<Value, String> {
    let id = vector
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| "trace is missing `id`".to_owned())?;
    match id {
        "D04g" => Ok(Value::Array(vec![
            bool_json(call_step(vector, 0)? != *score_base),
            bool_json(call_step(vector, 1)? != *score_base),
        ])),
        "D04h" | "D04i" => Ok(correspondence_base.clone()),
        "D04j" | "D04k" | "D04l" | "D04m" => {
            Ok(bool_json(call_step(vector, 0)? != *correspondence_base))
        }
        "D04t" | "D04p" => {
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
        "D04s" => call_step(vector, 0),
        _ => Err(format!("unsupported Pin trace `{id}`")),
    }
}

#[test]
fn pin_vectors_pass() {
    let vectors = load_suite("Pin");
    let expected_fixtures = vec![
        json!("freshDigest"),
        json!("testProjection"),
        json!("testTarget"),
    ];
    for vector in &vectors {
        let fixtures = vector
            .get("fixtures")
            .and_then(Value::as_array)
            .expect("Pin vector must declare fixtures");
        assert_eq!(fixtures, &expected_fixtures, "unknown Pin fixture set");
    }
    let (op_count, trace_count) = replay_suite_with_id("Pin", 18, |_, op, args| call(op, args));
    assert_eq!((op_count, trace_count), (8, 10));

    let score_vector = vectors
        .iter()
        .find(|vector| vector.get("id").and_then(Value::as_str) == Some("D04e"))
        .expect("D04e must exist");
    let score_base = call(
        score_vector.get("op").and_then(Value::as_str).unwrap(),
        score_vector.get("args").unwrap(),
    )
    .unwrap();
    let correspondence_vector = vectors
        .iter()
        .find(|vector| vector.get("id").and_then(Value::as_str) == Some("D04i"))
        .expect("D04i must exist");
    let correspondence_base = call_step(correspondence_vector, 0).unwrap();
    for vector in vectors
        .iter()
        .filter(|vector| vector.get("level").and_then(Value::as_str) == Some("trace"))
    {
        let actual = trace_final(vector, &score_base, &correspondence_base)
            .unwrap_or_else(|error| panic!("Pin trace final check failed: {error}"));
        assert_eq!(vector.get("expect"), Some(&actual), "Pin trace final check");
    }
    eprintln!("Pin: 18/18 vectors passed (8 op, 10 trace)");
}
