//! Editor-owned codec for resolved history facts inside project JSON v6. No provider is consulted.
use num_bigint::BigInt;
use parhelion::{
    editing::{command::Command, track::*, warp_provider::*, workspace::Workspace},
    history::{HistorySnapshot, TreeNode},
    phonology::phonology_ref::SegmentRef,
    pin::PinNote,
    pin_lifecycle::*,
    pitch::Pitch,
    seam::{ChannelDecl, TrackSeam},
    temporal::{
        anchor::*,
        coord::{self, Coord},
        op::Op,
        space::Space,
        transport::{Error as TransportError, TransportResult, UndefinedReason},
        warp::{AssemblyError, Coverage, Interval},
    },
};
use parhelion_app::SessionArchive;
use serde_json::{Map, Value};

pub(super) fn encode(archive: &SessionArchive) -> Value {
    archive.encode()
}
pub(super) fn decode(value: Value) -> Result<SessionArchive, String> {
    SessionArchive::decode(value)
}

trait Json: Sized {
    fn encode(&self) -> Value;
    fn decode(value: Value) -> Result<Self, String>;
}
fn object(value: Value) -> Result<Map<String, Value>, String> {
    match value {
        Value::Object(fields) => Ok(fields),
        _ => Err("expected history object".into()),
    }
}
fn field<T: Json>(fields: &mut Map<String, Value>, key: &str) -> Result<T, String> {
    T::decode(
        fields
            .remove(key)
            .ok_or_else(|| format!("missing history field {key}"))?,
    )
    .map_err(|error| format!("{key}: {error}"))
}
fn finish(fields: Map<String, Value>) -> Result<(), String> {
    if fields.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "unknown history fields: {:?}",
            fields.keys().collect::<Vec<_>>()
        ))
    }
}
macro_rules! primitive {
    ($($ty:ty),*) => { $(impl Json for $ty {
        fn encode(&self) -> Value { serde_json::json!(self) }
        fn decode(value: Value) -> Result<Self, String> { serde_json::from_value(value).map_err(|error| error.to_string()) }
    })* };
}
primitive!(String, u64, bool, ());
impl Json for BigInt {
    fn encode(&self) -> Value {
        Value::String(self.to_string())
    }
    fn decode(value: Value) -> Result<Self, String> {
        String::decode(value)?
            .parse()
            .map_err(|error| format!("invalid integer: {error}"))
    }
}
impl Json for Coord {
    fn encode(&self) -> Value {
        (self.numer().clone(), self.denom().clone()).encode()
    }
    fn decode(value: Value) -> Result<Self, String> {
        let (num, den) = <(BigInt, BigInt)>::decode(value)?;
        coord::of_fraction(num, den).map_err(|error| format!("invalid coordinate: {error:?}"))
    }
}
impl Json for Pitch {
    fn encode(&self) -> Value {
        let (tag, value) = match self {
            Pitch::Midi(value) => ("Midi", value),
            Pitch::Ratio(value) => ("Ratio", value),
        };
        Value::Object(Map::from_iter([
            ("tag".into(), Value::String(tag.into())),
            ("value".into(), value.encode()),
        ]))
    }
    fn decode(value: Value) -> Result<Self, String> {
        let mut fields = object(value)?;
        let tag: String = field(&mut fields, "tag")?;
        let value: Coord = field(&mut fields, "value")?;
        finish(fields)?;
        match tag.as_str() {
            "Midi" => Ok(Pitch::Midi(value)),
            "Ratio" => {
                Pitch::of_ratio(value).map_err(|error| format!("invalid pitch ratio: {error:?}"))
            }
            _ => Err(format!("unknown pitch tag {tag}")),
        }
    }
}
impl<T: Json> Json for Vec<T> {
    fn encode(&self) -> Value {
        Value::Array(self.iter().map(Json::encode).collect())
    }
    fn decode(value: Value) -> Result<Self, String> {
        match value {
            Value::Array(items) => items.into_iter().map(T::decode).collect(),
            _ => Err("expected history array".into()),
        }
    }
}
impl<T: Json> Json for Option<T> {
    fn encode(&self) -> Value {
        self.as_ref().map_or(Value::Null, Json::encode)
    }
    fn decode(value: Value) -> Result<Self, String> {
        if value.is_null() {
            Ok(None)
        } else {
            T::decode(value).map(Some)
        }
    }
}
impl<T: Json> Json for Box<T> {
    fn encode(&self) -> Value {
        self.as_ref().encode()
    }
    fn decode(value: Value) -> Result<Self, String> {
        T::decode(value).map(Box::new)
    }
}
impl<A: Json, B: Json> Json for (A, B) {
    fn encode(&self) -> Value {
        Value::Array(vec![self.0.encode(), self.1.encode()])
    }
    fn decode(value: Value) -> Result<Self, String> {
        let Value::Array(mut items) = value else {
            return Err("expected pair".into());
        };
        if items.len() != 2 {
            return Err("expected pair".into());
        }
        let b = B::decode(items.pop().unwrap())?;
        Ok((A::decode(items.pop().unwrap())?, b))
    }
}
impl<A: Json, B: Json, C: Json> Json for (A, B, C) {
    fn encode(&self) -> Value {
        Value::Array(vec![self.0.encode(), self.1.encode(), self.2.encode()])
    }
    fn decode(value: Value) -> Result<Self, String> {
        let Value::Array(mut items) = value else {
            return Err("expected triple".into());
        };
        if items.len() != 3 {
            return Err("expected triple".into());
        }
        let c = C::decode(items.pop().unwrap())?;
        let b = B::decode(items.pop().unwrap())?;
        Ok((A::decode(items.pop().unwrap())?, b, c))
    }
}
macro_rules! record {
    ($ty:ty; $($field:ident),* $(,)?) => { impl Json for $ty {
        fn encode(&self) -> Value { Value::Object(Map::from_iter([$( (stringify!($field).into(), self.$field.encode()), )*])) }
        fn decode(value: Value) -> Result<Self, String> {
            let mut fields = object(value)?;
            let result = Self { $($field: field(&mut fields, stringify!($field))?,)* };
            finish(fields)?;
            Ok(result)
        }
    }};
}
macro_rules! variants {
    ($ty:ty; [$($unit:ident),*]; [$($tuple:ident),*]; [$($named:ident { $($field:ident),* }),*]) => { impl Json for $ty {
        fn encode(&self) -> Value {
            let (tag, fields) = match self {
                $(Self::$unit => (stringify!($unit), Map::new()),)*
                $(Self::$tuple(value) => (stringify!($tuple), Map::from_iter([("value".into(), value.encode())])),)*
                $(Self::$named { $($field),* } => (stringify!($named), Map::from_iter([$( (stringify!($field).into(), $field.encode()), )*])),)*
            };
            let mut fields = fields;
            fields.insert("tag".into(), Value::String(tag.into()));
            Value::Object(fields)
        }
        fn decode(value: Value) -> Result<Self, String> {
            let mut fields = object(value)?;
            let tag: String = field(&mut fields, "tag")?;
            let result = match tag.as_str() {
                $(stringify!($unit) => Self::$unit,)*
                $(stringify!($tuple) => Self::$tuple(field(&mut fields, "value")?),)*
                $(stringify!($named) => Self::$named { $($field: field(&mut fields, stringify!($field))?,)* },)*
                _ => return Err(format!("unknown history tag {tag}")),
            };
            finish(fields)?;
            Ok(result)
        }
    }};
}

record!(HistorySnapshot<SvsWorkspace, SvsCommand>; nodes, cursor, seq, root_seq, checkpoint_interval, max_edges);
record!(TreeNode<SvsWorkspace, SvsCommand>; parent, record, checkpoint, label);
record!(Workspace<PinNote, (), SvsExtras, PinPayload>; id, edit_version, tracks, globals, seen_track_ids, next_patch_seq, tempo_steps_by_edit_version, tpqn, frame_rate, time_sigs);
record!(Track<PinNote, (), SvsExtras, PinPayload>; id, kind, name, metadata, extras, space, spans_by_version, version_clock, elements_by_id, patches, dead_patches, seen_patch_ids);
record!(Space<String>; ids, version, log, base_version, seen);
record!(PinNote; id, start_tick, end_tick, pitch, lyric, explicit_phonemes, melisma_flag);
impl Json for SvsExtras {
    fn encode(&self) -> Value {
        Value::Object(Map::from_iter([
            ("unimplemented".into(), self.unimplemented.encode()),
            ("generation_graph".into(), self.generation_graph.encode()),
            ("seam".into(), self.seam.encode()),
        ]))
    }

    fn decode(value: Value) -> Result<Self, String> {
        let mut fields = object(value)?;
        let unimplemented = field(&mut fields, "unimplemented")?;
        let generation_graph = field(&mut fields, "generation_graph")?;
        // 宿主 v6 宽容读旧档：`seam` 缺键按 None；键存在时仍按 Option<TrackSeam> 严格解码。
        // 编码端始终显式写出 `"seam"`，其余字段仍严格必需、未知字段仍拒绝。
        let seam = match fields.remove("seam") {
            Some(value) => Option::<TrackSeam>::decode(value).map_err(|e| format!("seam: {e}"))?,
            None => None,
        };
        finish(fields)?;
        Ok(Self {
            unimplemented,
            generation_graph,
            seam,
        })
    }
}
record!(TrackSeam; schema_id, schema_version, channels, routes);
record!(ChannelDecl; id, value_schema);
record!(GenerationGraphRef; graph_id, revision);
record!(EditPatch<PinPayload>; id, track_id, anchor, channel, base_digest, anchor_version, payload);
record!(Ordinal<String>; refs, adjacent, at_version);
record!(Metric<CoordDomain>; coord, start, stop, at_version);
record!(Relative<String>; reference, from_offset, to_offset, at_version);
record!(SideChanges<PinNote, PinPayload>; elements, span_snapshot, patches_remove, patches_add);
record!(CurvePointV2; offset_tick, value, handle_left, handle_right);
record!(SegmentDuration; segment, duration_tick);
record!(SegmentRef; unit, member, index);
record!(OutputBase; channel, start_frame, end_frame, frame_rate, segments, values);
record!(SegmentShape; language, phoneme, start_offset, end_offset);
variants!(TrackKind; [Vocal, Tempo, Audio]; []; []);
variants!(CoordDomain; [Tick, Frame]; []; []);
variants!(OutputPayload; []; [Duration, Pitch]; []);
variants!(PacketValues; []; [Duration, Pitch]; []);
variants!(PinPayload; []; [ScorePitchV2, PitchOffsetV2, PitchCurveV2, PhonemeDurationV2]; [ModelOutputV1 { channel, payload, feature }]);
variants!(TrackElement<PinNote>; []; [Content, Tempo]; []);
variants!(Delta<TrackElement<PinNote>>; [Delete]; [Upsert]; []);
variants!(Delta<Interval>; [Delete]; [Upsert]; []);
variants!(Anchor<String, CoordDomain>; []; [Ordinal, Metric, Relative]; []);
variants!(Op<String>; []; []; [Insert { id, after_id }, Delete { id }, Split { id, children }, Merge { ids, into }, Move { id, after_id }, Retime { id, old_span, new_span }]);
variants!(DeadReason; []; [TransportResult, TransportError, EchoMapResult, EchoWarpFailed, Discarded]; []);
variants!(TransportResult<String, CoordDomain>; []; [Ok, Ambiguous, Undefined]; [Clip { covered, lost }]);
variants!(TransportError<String, WarpProviderError>; [LogTruncated, WarpProviderRequired, InvalidInterval, InvalidLog]; [FutureVersion, UnknownRef, Provider]; []);
variants!(UndefinedReason<String>; [BoundaryMerged, AdjacencyBroken, OutsideWarp]; [Deleted]; []);
variants!(Coverage; [Undefined]; [Ok]; [Clip { covered, lost }]);
variants!(WarpConstructionError; [MissingTempoEvents, InvalidTempoSteps, InvalidFrameRate]; [Assembly]; []);
variants!(WarpProviderError; [WarpProviderRequired]; [ConstructionFailed]; []);
variants!(AssemblyError; [InvalidSegment, SegmentsOverlap, NonMonotone]; []; []);
variants!(Command<PinNote, (), SvsExtras, PinPayload>; []; []; [Batch { batches, label }, AttachPatches { patches, label }, DiscardPatches { entries, label }, RepatchPatches { discards, patches, label }, AddTrack { track, label }, RemoveTrack { track_id, label }, RenameTrack { track_id, name, label }, PutTrackMetadata { track_id, metadata, label }, PutTrackExtras { track_id, extras, label }, SetTimeSigs { events, label }, ConsumeDead { drained, label }]);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codec_keeps_exact_coordinates_and_rejects_malformed_shapes() {
        let large: BigInt = "1234567890123456789012345678901234567890".parse().unwrap();
        let coord = coord::of_fraction(large, BigInt::from(7)).unwrap();
        assert_eq!(Coord::decode(coord.encode()).unwrap(), coord);
        assert!(Coord::decode(serde_json::json!(["1", "0"])).is_err());
        assert!(Coord::decode(serde_json::json!([1.5, "2"])).is_err());
        assert!(Coord::decode(serde_json::json!(["1", "2", "3"])).is_err());
        assert!(PinPayload::decode(serde_json::json!({"tag": "future_payload"})).is_err());
        assert!(
            GenerationGraphRef::decode(
                serde_json::json!({"graph_id": 1, "revision": 0, "extra": 1})
            )
            .is_err()
        );
        assert!(GenerationGraphRef::decode(serde_json::json!({"graph_id": 1})).is_err());
    }

    #[test]
    fn codec_roundtrips_track_seam_and_rejects_missing_or_extra_fields() {
        let seam = TrackSeam {
            schema_id: "mix-seam".into(),
            schema_version: 2,
            channels: vec![ChannelDecl {
                id: "duration".into(),
                value_schema: "phoneme_duration_v2".into(),
            }],
            routes: vec![("duration".into(), "dur_in".into())],
        };
        let encoded = seam.encode();
        assert_eq!(TrackSeam::decode(encoded).unwrap(), seam);

        let extras = SvsExtras {
            unimplemented: vec!["pin-x".into()],
            generation_graph: Some(GenerationGraphRef {
                graph_id: 3,
                revision: 4,
            }),
            seam: Some(seam.clone()),
        };
        let encoded_extras = extras.encode();
        assert_eq!(SvsExtras::decode(encoded_extras).unwrap(), extras);
        let none_extras = SvsExtras {
            seam: None,
            ..extras
        };
        assert_eq!(
            SvsExtras::decode(none_extras.encode()).unwrap(),
            none_extras
        );

        // 宿主 v6：缺 seam 键默认 None；编码总是显式含 "seam"；其它字段仍严格必需
        let missing_seam =
            SvsExtras::decode(serde_json::json!({"unimplemented": [], "generation_graph": null}))
                .unwrap();
        assert_eq!(missing_seam, SvsExtras::default());
        let encoded_none = missing_seam.encode();
        assert!(
            encoded_none.get("seam").is_some(),
            "编码必须显式包含 seam 键"
        );
        assert!(encoded_none["seam"].is_null());
        assert!(
            SvsExtras::decode(serde_json::json!({"generation_graph": null, "seam": null})).is_err()
        );
        assert!(SvsExtras::decode(serde_json::json!({"unimplemented": [], "seam": null})).is_err());
        assert!(
            SvsExtras::decode(serde_json::json!({
                "unimplemented": [], "generation_graph": null, "seam": null, "extra": 1
            }))
            .is_err()
        );
        assert!(
            SvsExtras::decode(serde_json::json!({
                "unimplemented": [], "generation_graph": null, "seam": 123
            }))
            .is_err()
        );
        assert_eq!(TrackSeam::decode(TrackSeam::encode(&seam)).unwrap(), seam);
        let mut obj = TrackSeam::encode(&seam);
        obj.as_object_mut()
            .unwrap()
            .insert("extra".into(), Value::Bool(true));
        assert!(TrackSeam::decode(obj).is_err());
        let mut missing = TrackSeam::encode(&seam);
        missing.as_object_mut().unwrap().remove("routes");
        assert!(TrackSeam::decode(missing).is_err());
        let mut route_tamper = TrackSeam::encode(&seam);
        route_tamper["routes"][0] = serde_json::json!(["a", "b", "c"]);
        assert!(TrackSeam::decode(route_tamper).is_err());
    }

    #[test]
    fn codec_preserves_curve_handles_duration_refs_and_model_output_features() {
        let coord = coord::of_fraction(BigInt::from(-7), BigInt::from(3)).unwrap();
        let values = vec![
            PinPayload::PitchCurveV2(vec![CurvePointV2 {
                offset_tick: BigInt::from(-20),
                value: Pitch::Midi(coord.clone()),
                handle_left: Some((BigInt::from(-30), coord.clone())),
                handle_right: Some((BigInt::from(40), coord.clone())),
            }]),
            PinPayload::PhonemeDurationV2(vec![SegmentDuration {
                segment: SegmentRef {
                    unit: "n1".into(),
                    member: 2,
                    index: 3,
                },
                duration_tick: BigInt::from(120),
            }]),
            PinPayload::ModelOutputV1 {
                channel: output_channel::PITCH.to_owned(),
                payload: OutputPayload::Pitch(vec![(BigInt::from(1), coord.clone())]),
                feature: Some(Box::new((
                    OutputBase {
                        channel: output_channel::PITCH.to_owned(),
                        start_frame: BigInt::from(0),
                        end_frame: BigInt::from(1),
                        frame_rate: Coord::from_integer(BigInt::from(100)),
                        segments: vec![SegmentShape {
                            language: "test".into(),
                            phoneme: "a".into(),
                            start_offset: 0,
                            end_offset: 1,
                        }],
                        values: PacketValues::Pitch(vec![coord.clone()]),
                    },
                    coord,
                ))),
            },
            PinPayload::ModelOutputV1 {
                channel: output_channel::DURATION.to_owned(),
                payload: OutputPayload::Duration(vec![BigInt::from(12)]),
                feature: None,
            },
        ];
        let encoded = values.encode();
        assert_eq!(encoded[2]["channel"], Value::String("pitch".into()));
        assert_eq!(encoded[3]["channel"], Value::String("duration".into()));
        assert_eq!(Vec::<PinPayload>::decode(encoded).unwrap(), values);
    }

    #[test]
    fn codec_preserves_exact_pitch_variants_and_rejects_invalid_ratios() {
        let fraction = coord::of_fraction(BigInt::from(61), BigInt::from(2)).unwrap();
        let ratio = coord::of_fraction(BigInt::from(3), BigInt::from(2)).unwrap();
        let payloads = vec![
            PinPayload::ScorePitchV2(vec![
                (BigInt::from(0), Pitch::Midi(fraction.clone())),
                (BigInt::from(120), Pitch::Ratio(ratio)),
            ]),
            PinPayload::PitchCurveV2(vec![CurvePointV2 {
                offset_tick: BigInt::from(10),
                value: Pitch::Ratio(coord::of_fraction(BigInt::from(5), BigInt::from(4)).unwrap()),
                handle_left: None,
                handle_right: None,
            }]),
        ];
        let encoded = serde_json::to_string(&Vec::<PinPayload>::encode(&payloads)).unwrap();
        let decoded_value: Value = serde_json::from_str(&encoded).unwrap();
        assert_eq!(Vec::<PinPayload>::decode(decoded_value).unwrap(), payloads);

        for bad in [
            serde_json::json!({"tag": "Ratio", "value": ["0", "1"]}),
            serde_json::json!({"tag": "Ratio", "value": ["-3", "2"]}),
            serde_json::json!({"tag": "Other", "value": ["1", "1"]}),
            serde_json::json!({"tag": "Midi", "value": ["60", "0"]}),
            serde_json::json!({"tag": "Midi", "value": ["60", "1"], "extra": 1}),
        ] {
            assert!(
                Pitch::decode(bad.clone()).is_err(),
                "expected rejection for {bad}"
            );
        }
    }

    #[test]
    fn put_track_extras_command_and_track_extras_decode_missing_seam_as_none() {
        let extras = SvsExtras {
            unimplemented: Vec::new(),
            generation_graph: Some(GenerationGraphRef {
                graph_id: 9,
                revision: 2,
            }),
            seam: Some(TrackSeam {
                schema_id: "s".into(),
                schema_version: 1,
                channels: vec![],
                routes: vec![],
            }),
        };
        let cmd = SvsCommand::PutTrackExtras {
            track_id: "lead".into(),
            extras: extras.clone(),
            label: "SetTrackSeam".into(),
        };
        let mut cmd_json = cmd.encode();
        assert_eq!(SvsCommand::decode(cmd_json.clone()).unwrap(), cmd);
        cmd_json["extras"].as_object_mut().unwrap().remove("seam");
        let decoded = SvsCommand::decode(cmd_json).unwrap();
        assert_eq!(
            decoded,
            SvsCommand::PutTrackExtras {
                track_id: "lead".into(),
                extras: SvsExtras {
                    seam: None,
                    ..extras
                },
                label: "SetTrackSeam".into(),
            }
        );
    }
}
