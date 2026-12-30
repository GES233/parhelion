//! pin 的身份底料、payload 分派、替换隔离与 probe 规约。

use num_bigint::BigInt;

use crate::{
    editing::{
        check_engine::{Bindings, ChannelSpec, ResolveStage},
        track::{EditPatch, ElemId, TrackId},
        workspace::Workspace,
    },
    phonology::syllable::Membership,
    pitch::Pitch,
};

pub type Carrier = String;

pub mod carrier {
    pub const SCORE: &str = "score";
    pub const PHONOLOGY: &str = "phonology";
    pub const CORRESPONDENCE: &str = "correspondence";
    pub const MODEL_OUTPUT: &str = "modelOutput";
}

pub type PayloadSchema = String;

pub mod payload_schema {
    pub const SCORE_PITCH_V2: &str = "scorePitchV2";
    pub const PITCH_OFFSET_V2: &str = "pitchOffsetV2";
    pub const PHONEME_DURATION_V2: &str = "phonemeDurationV2";
    pub const PITCH_CURVE_V2: &str = "pitchCurveV2";
    pub const MODEL_OUTPUT_V1: &str = "modelOutputV1";
}

pub type BaseSchema = String;

pub mod base_schema {
    pub const SCORE_REGION_V1: &str = "scoreRegionV1";
    pub const PHONEME_CORRESPONDENCE_V1: &str = "phonemeCorrespondenceV1";
    pub const MODEL_OUTPUT_BASE_V1: &str = "modelOutputBaseV1";
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Descriptor {
    pub payload_schema: PayloadSchema,
    pub base_schema: BaseSchema,
    pub carrier: Carrier,
}

pub fn score_pitch_descriptor() -> Descriptor {
    Descriptor {
        payload_schema: payload_schema::SCORE_PITCH_V2.to_owned(),
        base_schema: base_schema::SCORE_REGION_V1.to_owned(),
        carrier: carrier::SCORE.to_owned(),
    }
}

pub fn pitch_offset_descriptor() -> Descriptor {
    Descriptor {
        payload_schema: payload_schema::PITCH_OFFSET_V2.to_owned(),
        base_schema: base_schema::SCORE_REGION_V1.to_owned(),
        carrier: carrier::SCORE.to_owned(),
    }
}

pub fn phoneme_duration_descriptor() -> Descriptor {
    Descriptor {
        payload_schema: payload_schema::PHONEME_DURATION_V2.to_owned(),
        base_schema: base_schema::PHONEME_CORRESPONDENCE_V1.to_owned(),
        carrier: carrier::CORRESPONDENCE.to_owned(),
    }
}

pub fn pitch_curve_descriptor() -> Descriptor {
    Descriptor {
        payload_schema: payload_schema::PITCH_CURVE_V2.to_owned(),
        base_schema: base_schema::SCORE_REGION_V1.to_owned(),
        carrier: carrier::SCORE.to_owned(),
    }
}

pub fn model_output_descriptor() -> Descriptor {
    Descriptor {
        payload_schema: payload_schema::MODEL_OUTPUT_V1.to_owned(),
        base_schema: base_schema::MODEL_OUTPUT_BASE_V1.to_owned(),
        carrier: carrier::MODEL_OUTPUT.to_owned(),
    }
}

pub fn schema_descriptors() -> Vec<(PayloadSchema, Descriptor)> {
    vec![
        (
            payload_schema::SCORE_PITCH_V2.to_owned(),
            score_pitch_descriptor(),
        ),
        (
            payload_schema::PITCH_OFFSET_V2.to_owned(),
            pitch_offset_descriptor(),
        ),
        (
            payload_schema::PHONEME_DURATION_V2.to_owned(),
            phoneme_duration_descriptor(),
        ),
        (
            payload_schema::PITCH_CURVE_V2.to_owned(),
            pitch_curve_descriptor(),
        ),
        (
            payload_schema::MODEL_OUTPUT_V1.to_owned(),
            model_output_descriptor(),
        ),
    ]
}

pub fn describe_with_table(
    payload_schema: impl AsRef<str>,
    table: &[(PayloadSchema, Descriptor)],
) -> Option<Descriptor> {
    let key = payload_schema.as_ref();
    table
        .iter()
        .find(|(schema, _)| schema == key)
        .map(|(_, descriptor)| descriptor.clone())
}

pub fn describe(payload_schema: impl AsRef<str>) -> Option<Descriptor> {
    describe_with_table(payload_schema, &schema_descriptors())
}

pub fn can_replace_with(
    old: impl AsRef<str>,
    new: impl AsRef<str>,
    is_output: impl Fn(&str) -> bool,
) -> bool {
    !is_output(old.as_ref()) && !is_output(new.as_ref())
}

pub fn can_replace(old: impl AsRef<str>, new: impl AsRef<str>) -> bool {
    can_replace_with(old, new, |schema| schema == payload_schema::MODEL_OUTPUT_V1)
}

pub fn probe_schemas() -> Vec<(PayloadSchema, bool)> {
    vec![(payload_schema::PHONEME_DURATION_V2.to_owned(), true)]
}

pub fn requires_probe_with_table(schema: impl AsRef<str>, table: &[(PayloadSchema, bool)]) -> bool {
    let key = schema.as_ref();
    table
        .iter()
        .find(|(candidate, _)| candidate == key)
        .map(|(_, required)| *required)
        .unwrap_or(false)
}

pub fn requires_probe(schema: impl AsRef<str>) -> bool {
    requires_probe_with_table(schema, &probe_schemas())
}

pub fn batch_requires_probe(schemas: &[PayloadSchema]) -> bool {
    schemas.iter().any(requires_probe)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PinNote {
    pub id: ElemId,
    pub start_tick: u64,
    pub end_tick: u64,
    pub pitch: Pitch,
    pub lyric: Option<String>,
    pub explicit_phonemes: Option<Vec<(String, String)>>,
    pub melisma_flag: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScoreRegionV1 {
    pub track_id: TrackId,
    pub note_id: ElemId,
    pub coordinates: String,
}

pub const NOTE_TICK_COORDINATES: &str = "note_tick";

pub fn derive_score_region_v1(track_id: &str, note: &PinNote) -> ScoreRegionV1 {
    ScoreRegionV1 {
        track_id: track_id.to_owned(),
        note_id: note.id.clone(),
        coordinates: NOTE_TICK_COORDINATES.to_owned(),
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GroupFact {
    pub note_id: ElemId,
    pub lyric: Option<String>,
    pub phonemes: Option<Vec<(String, String)>>,
}

pub fn group_fact(note: &PinNote) -> GroupFact {
    GroupFact {
        note_id: note.id.clone(),
        lyric: note.lyric.clone(),
        phonemes: note.explicit_phonemes.clone(),
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PhonemeCorrespondenceV1 {
    pub track_id: TrackId,
    pub note_id: ElemId,
    pub unit_head: ElemId,
    pub members: Vec<GroupFact>,
    pub phonology_digest: Option<String>,
}

pub fn derive_phoneme_correspondence_v1(
    track_id: &str,
    note: &PinNote,
    membership: &Membership,
    members: &[PinNote],
    phonology_digest: Option<String>,
) -> PhonemeCorrespondenceV1 {
    PhonemeCorrespondenceV1 {
        track_id: track_id.to_owned(),
        note_id: note.id.clone(),
        unit_head: membership.head_id.clone(),
        members: members.iter().map(group_fact).collect(),
        phonology_digest,
    }
}

pub fn lower_pitch_v2<Value: Clone>(
    note_start: u64,
    offsets: &[(BigInt, Value)],
) -> Vec<(BigInt, Value)> {
    offsets
        .iter()
        .map(|(offset, value)| (BigInt::from(note_start) + offset, value.clone()))
        .collect()
}

pub type PinChannelSpec<'a, V, Meta, Extras, Payload, Base, ProjErr, Node, Port, Val> =
    ChannelSpec<'a, Workspace<V, Meta, Extras, Payload>, Payload, Base, ProjErr, Node, Port, Val>;

pub fn pin_channel_spec<'a, V, Meta, Extras, Payload, Base, ProjErr, Node, Port, Val, P, T>(
    projection: P,
    target: T,
) -> PinChannelSpec<'a, V, Meta, Extras, Payload, Base, ProjErr, Node, Port, Val>
where
    P: Fn(&Workspace<V, Meta, Extras, Payload>, &EditPatch<Payload>) -> Result<Base, ProjErr> + 'a,
    T: Fn(&EditPatch<Payload>, &Payload) -> Bindings<Node, Port, Val> + 'a,
{
    ChannelSpec {
        resolve_stage: ResolveStage::Probe,
        projection: Box::new(projection),
        target: Box::new(target),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::{
        editing::{
            check_engine::{PortRef, resolve_one},
            workspace::Workspace,
        },
        pitch::Pitch,
        temporal::anchor::{Anchor, Ordinal},
        temporal::coord::Coord,
    };

    fn midi_pitch(semitones: i64) -> Pitch {
        Pitch::Midi(Coord::from_integer(BigInt::from(semitones)))
    }

    const SCHEMAS: [&str; 5] = [
        payload_schema::SCORE_PITCH_V2,
        payload_schema::PITCH_OFFSET_V2,
        payload_schema::PHONEME_DURATION_V2,
        payload_schema::PITCH_CURVE_V2,
        payload_schema::MODEL_OUTPUT_V1,
    ];

    fn note(id: &str) -> PinNote {
        PinNote {
            id: id.to_owned(),
            start_tick: 0,
            end_tick: 480,
            pitch: midi_pitch(60),
            lyric: Some("la".to_owned()),
            explicit_phonemes: None,
            melisma_flag: false,
        }
    }

    fn membership(head_id: &str) -> Membership {
        Membership {
            id: "b".to_owned(),
            head_id: head_id.to_owned(),
            member_index: 1,
            is_continuation: true,
        }
    }

    #[test]
    fn pitch_curve_uses_score_region_identity() {
        assert_eq!(
            describe(payload_schema::PITCH_CURVE_V2),
            Some(pitch_curve_descriptor())
        );
        assert_eq!(describe("unknown_schema"), None);
        assert_eq!(
            describe_with_table(
                "customV1",
                &[(
                    "customV1".to_owned(),
                    Descriptor {
                        payload_schema: "customV1".to_owned(),
                        base_schema: base_schema::SCORE_REGION_V1.to_owned(),
                        carrier: carrier::SCORE.to_owned(),
                    },
                )],
            )
            .map(|d| d.payload_schema),
            Some("customV1".to_owned())
        );
    }

    #[test]
    fn replacement_and_probe_rules_cover_every_schema() {
        for old in SCHEMAS {
            for new in SCHEMAS {
                assert_eq!(
                    can_replace(old, new),
                    old != payload_schema::MODEL_OUTPUT_V1
                        && new != payload_schema::MODEL_OUTPUT_V1
                );
            }
            assert_eq!(
                requires_probe(old),
                old == payload_schema::PHONEME_DURATION_V2
            );
        }
        assert!(can_replace("modelOutputV9", "customOrdinary"));
        assert!(!can_replace("modelOutputV1", "modelOutputV1"));
        assert!(can_replace("customA", "customB"));
        assert!(!batch_requires_probe(&[]));
        assert!(!batch_requires_probe(&[
            payload_schema::SCORE_PITCH_V2.to_owned(),
            payload_schema::PITCH_OFFSET_V2.to_owned(),
            payload_schema::PITCH_CURVE_V2.to_owned(),
        ]));
        assert!(batch_requires_probe(&[
            payload_schema::SCORE_PITCH_V2.to_owned(),
            payload_schema::PHONEME_DURATION_V2.to_owned(),
        ]));
    }

    #[test]
    fn score_region_depends_only_on_track_and_note_origin() {
        let original = note("a");
        let base = derive_score_region_v1("track", &original);
        let changed = PinNote {
            start_tick: 960,
            end_tick: 1440,
            pitch: midi_pitch(72),
            lyric: Some("mi".to_owned()),
            explicit_phonemes: Some(vec![("zh".to_owned(), "m".to_owned())]),
            melisma_flag: true,
            ..original.clone()
        };
        assert_eq!(derive_score_region_v1("track", &changed), base);
        assert_ne!(derive_score_region_v1("other", &original), base);
        assert_ne!(derive_score_region_v1("track", &note("absorbed")), base);
    }

    #[test]
    fn correspondence_tracks_group_facts_digest_and_unit_head() {
        let note_b = PinNote {
            start_tick: 480,
            end_tick: 960,
            lyric: Some("ignored".to_owned()),
            melisma_flag: true,
            ..note("b")
        };
        let members = vec![note("a"), note_b.clone()];
        let base = derive_phoneme_correspondence_v1(
            "track",
            &note_b,
            &membership("a"),
            &members,
            Some("ph/1".to_owned()),
        );
        let dragged = members
            .iter()
            .map(|member| PinNote {
                start_tick: member.start_tick + 720,
                end_tick: member.end_tick + 720,
                pitch: midi_pitch(72),
                ..member.clone()
            })
            .collect::<Vec<_>>();
        assert_eq!(
            derive_phoneme_correspondence_v1(
                "track",
                &note_b,
                &membership("a"),
                &dragged,
                Some("ph/1".to_owned()),
            ),
            base
        );

        let mut lyric_changed = members.clone();
        lyric_changed[1].lyric = Some("mi".to_owned());
        assert_ne!(
            derive_phoneme_correspondence_v1(
                "track",
                &note_b,
                &membership("a"),
                &lyric_changed,
                Some("ph/1".to_owned()),
            ),
            base
        );
        assert_ne!(
            derive_phoneme_correspondence_v1(
                "track",
                &note_b,
                &membership("a"),
                &members,
                Some("ph/2".to_owned()),
            ),
            base
        );
        assert_ne!(
            derive_phoneme_correspondence_v1(
                "track",
                &note_b,
                &membership("b"),
                &members,
                Some("ph/1".to_owned()),
            ),
            base
        );
    }

    #[test]
    fn lowering_shifts_signed_offsets_and_preserves_exact_values() {
        let offsets = vec![
            (BigInt::from(-120), midi_pitch(60)),
            (
                BigInt::from(120),
                Pitch::Midi(crate::temporal::coord::div_int(
                    BigInt::from(125),
                    BigInt::from(2),
                )),
            ),
        ];
        assert_eq!(
            lower_pitch_v2(480, &offsets),
            vec![
                (BigInt::from(360), offsets[0].1.clone()),
                (BigInt::from(600), offsets[1].1.clone()),
            ]
        );
    }

    #[test]
    fn pin_channel_probe_skips_projection_and_digest() {
        type TestWorkspace = Workspace<(), (), (), String>;
        let projection_calls = Cell::new(0);
        let digest_calls = Cell::new(0);
        let spec = pin_channel_spec(
            |_: &TestWorkspace, _: &EditPatch<String>| -> Result<String, String> {
                projection_calls.set(projection_calls.get() + 1);
                Err("projection must not run".to_owned())
            },
            |_: &EditPatch<String>, _: &String| Vec::<(PortRef<String, String>, String)>::new(),
        );
        let workspace = TestWorkspace::empty("ws".to_owned(), (), (), 480, None);
        let patch = EditPatch {
            id: Some("p1".to_owned()),
            track_id: "track".to_owned(),
            anchor: Anchor::Ordinal(Ordinal {
                refs: vec!["a".to_owned()],
                adjacent: false,
                at_version: 0,
            }),
            channel: "pitch".to_owned(),
            base_digest: "stale".to_owned(),
            anchor_version: 1,
            payload: "points".to_owned(),
        };
        let result = resolve_one(
            &|_: &String| {
                digest_calls.set(digest_calls.get() + 1);
                "fresh".to_owned()
            },
            &workspace,
            &patch,
            &spec,
        );
        assert_eq!(result, Ok("points".to_owned()));
        assert_eq!(projection_calls.get(), 0);
        assert_eq!(digest_calls.get(), 0);
    }
}
