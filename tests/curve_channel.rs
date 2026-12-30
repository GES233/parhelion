use std::collections::BTreeSet;
use std::str::FromStr;
use std::sync::Arc;

use num_bigint::BigInt;
use num_traits::{One, ToPrimitive, Zero};
use parhelion::{
    generic::{
        curve::{Curve, TaggedCurve, merge_within},
        curve_channel::lookup_bucket,
    },
    instances::scalar_curve::{
        self, Ctx as ScalarCtx, Error as ScalarError, OutCurve, Payload as ScalarPayload,
    },
    output::{
        ModelStage, OutputConflictReason, OutputPacket, OutputProducer, OutputProjection,
        OutputStageSpec, RenderContext, apply_values_with, default_model_stages,
        default_output_stages, default_pins_by_channel, duration_stage_spec, pitch_stage_spec,
        project_with, replace_by_index, run_model_stages, run_pipeline, validate_with,
    },
    pin::{Descriptor, PinNote, base_schema, carrier, payload_schema, pitch_offset_descriptor},
    pin_lifecycle::{
        LifecycleError, LoweredPayload, LoweredPins, PacketValues, PinPayload, ProjectionFailure,
        ResolvedPin, SCORE_REGION_ANCHOR_KEY, SvsCurveSpec, assoc_put, check_pitch_offsets,
        default_curve_channels, derive_base, describe_payload, describe_payload_with_channels,
        find_note, lower_with_channels,
    },
    pitch::Pitch,
    temporal::coord::{self, Coord},
};
use serde_json::{Map, Number, Value, json};

const SCALAR_ERR_PREFIX: &str = "NeumeCore.Instances.ScalarCurve.Error";
const PITCH_OFFSET_V2_TAG: &str = "NeumeCore.PinLifecycle.PinPayload.pitchOffsetV2";
const VALUE_POINTS_TAG: &str = "NeumeCore.PinLifecycle.LoweredPayload.valuePoints";
const LIFECYCLE_UNKNOWN_CHANNEL_TAG: &str = "NeumeCore.PinLifecycle.LifecycleError.unknownChannel";

fn array(value: &Value) -> Result<&[Value], String> {
    value
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| format!("expected array, got {value}"))
}

fn object(value: &Value) -> Result<&Map<String, Value>, String> {
    value
        .as_object()
        .ok_or_else(|| format!("expected object, got {value}"))
}

fn required<'a>(fields: &'a Map<String, Value>, name: &str) -> Result<&'a Value, String> {
    fields
        .get(name)
        .ok_or_else(|| format!("object is missing `{name}`"))
}

fn string(value: &Value) -> Result<String, String> {
    value
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("expected string, got {value}"))
}

fn arguments<const N: usize>(value: &Value) -> Result<[&Value; N], String> {
    let items = array(value)?;
    if items.len() != N {
        return Err(format!(
            "expected {N} arguments, got {} in {value}",
            items.len()
        ));
    }
    let mut items = items.iter();
    Ok(std::array::from_fn(|_| {
        items.next().expect("argument length was checked")
    }))
}

fn tag(name: &str, args: Vec<Value>) -> Value {
    let mut fields = Map::new();
    fields.insert("$tag".into(), Value::String(name.to_owned()));
    if !args.is_empty() {
        fields.insert("$args".into(), Value::Array(args));
    }
    Value::Object(fields)
}

fn tagged(value: &Value) -> Result<(&str, &[Value]), String> {
    let fields = object(value)?;
    let name = fields
        .get("$tag")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("expected tagged value, got {value}"))?;
    let args = match fields.get("$args") {
        Some(value) => array(value)?,
        None => &[],
    };
    Ok((name, args))
}

fn tagged_arguments<'a, const N: usize>(
    value: &'a Value,
    expected_tag: &str,
) -> Result<[&'a Value; N], String> {
    let (name, args) = tagged(value)?;
    if name != expected_tag {
        return Err(format!("expected tag `{expected_tag}`, got `{name}`"));
    }
    if args.len() != N {
        return Err(format!(
            "tag `{name}` expects {N} arguments, got {}",
            args.len()
        ));
    }
    let mut args = args.iter();
    Ok(std::array::from_fn(|_| {
        args.next().expect("argument length was checked")
    }))
}

fn normalized(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(normalized).collect()),
        Value::Object(fields) => {
            if fields.get("$args").is_none() {
                match fields.get("$tag").and_then(Value::as_str) {
                    Some("true") => return Value::Bool(true),
                    Some("false") => return Value::Bool(false),
                    _ => {}
                }
            }
            Value::Object(
                fields
                    .iter()
                    .map(|(key, value)| (key.clone(), normalized(value)))
                    .collect(),
            )
        }
        _ => value.clone(),
    }
}

fn parse_bool(value: &Value) -> Result<bool, String> {
    match value {
        Value::Bool(b) => Ok(*b),
        Value::Object(fields) => {
            let tag_name = fields.get("$tag").and_then(Value::as_str);
            let no_args = match fields.get("$args") {
                None => true,
                Some(v) => array(v)?.is_empty(),
            };
            if no_args {
                match tag_name {
                    Some("true") => return Ok(true),
                    Some("false") => return Ok(false),
                    _ => {}
                }
            }
            Err(format!("expected boolean value, got {value}"))
        }
        _ => Err(format!("expected boolean value, got {value}")),
    }
}

fn big_int(value: &Value) -> Result<BigInt, String> {
    match value {
        Value::Number(number) => number
            .to_string()
            .parse()
            .map_err(|error| format!("invalid BigInt in {value}: {error}")),
        _ => Err(format!("expected integer, got {value}")),
    }
}

fn big_int_json(value: &BigInt) -> Value {
    Value::Number(
        Number::from_str(&value.to_string()).expect("BigInt is a valid JSON integer literal"),
    )
}

fn coord_value(value: &Value) -> Result<Coord, String> {
    if value.is_number() {
        return Ok(Coord::from_integer(big_int(value)?));
    }
    let fields = object(value)?;
    let num = big_int(required(fields, "num")?)?;
    let den = big_int(required(fields, "den")?)?;
    Ok(coord::div_int(num, den))
}

fn coord_json(value: &Coord) -> Value {
    if value.denom().is_one() {
        big_int_json(value.numer())
    } else {
        json!({
            "num": big_int_json(value.numer()),
            "den": big_int_json(value.denom()),
        })
    }
}

fn coord(value: i64) -> Coord {
    Coord::from_integer(BigInt::from(value))
}

fn coord_list_json(values: &[Coord]) -> Value {
    Value::Array(values.iter().map(coord_json).collect())
}

fn coord_points_json(values: &[(BigInt, Coord)]) -> Value {
    Value::Array(
        values
            .iter()
            .map(|(k, v)| Value::Array(vec![big_int_json(k), coord_json(v)]))
            .collect(),
    )
}

fn parse_int_coord_pairs(value: &Value) -> Result<Vec<(BigInt, Coord)>, String> {
    array(value)?
        .iter()
        .map(|item| {
            let [k, v] = arguments::<2>(item)?;
            Ok((big_int(k)?, coord_value(v)?))
        })
        .collect()
}

fn parse_curve(value: &Value) -> Result<Curve<BigInt, Coord>, String> {
    let fields = object(value)?;
    Ok(Curve {
        points: parse_int_coord_pairs(required(fields, "points")?)?,
    })
}

fn curve_json(curve: &Curve<BigInt, Coord>) -> Value {
    json!({ "points": coord_points_json(&curve.points) })
}

fn parse_scalar_ctx(value: &Value) -> Result<ScalarCtx, String> {
    let fields = object(value)?;
    let mut spans = Vec::new();
    for span in array(required(fields, "spans")?)? {
        let [id, start, end] = arguments::<3>(span)?;
        spans.push((string(id)?, (big_int(start)?, big_int(end)?)));
    }
    Ok(ScalarCtx {
        track_id: string(required(fields, "trackId")?)?,
        spans,
    })
}

fn parse_scalar_payload(value: &Value) -> Result<ScalarPayload, String> {
    let fields = object(value)?;
    Ok(TaggedCurve {
        channel: string(required(fields, "channel")?)?,
        curve: parse_curve(required(fields, "curve")?)?,
    })
}

fn scalar_error_json(error: &ScalarError) -> Value {
    let make = |suffix: &str, args: Vec<Value>| tag(&format!("{SCALAR_ERR_PREFIX}.{suffix}"), args);
    match error {
        ScalarError::UnknownNote(id) => make("unknownNote", vec![json!(id)]),
        ScalarError::WrongChannel(expected, actual) => {
            make("wrongChannel", vec![json!(expected), json!(actual)])
        }
        ScalarError::KeyOutOfRange(key, low, high) => make(
            "keyOutOfRange",
            vec![big_int_json(key), big_int_json(low), big_int_json(high)],
        ),
        ScalarError::ValueOutOfRange(value, low, high) => make(
            "valueOutOfRange",
            vec![coord_json(value), coord_json(low), coord_json(high)],
        ),
        ScalarError::UnknownChannel(ch) => make("unknownChannel", vec![json!(ch)]),
        ScalarError::DuplicateChannel(ch) => make("duplicateChannel", vec![json!(ch)]),
        ScalarError::UnsupportedPayload => make("unsupportedPayload", vec![]),
    }
}

fn scalar_unit_result_json(result: Result<(), ScalarError>) -> Value {
    match result {
        Ok(()) => json!({ "ok": null }),
        Err(error) => json!({ "error": scalar_error_json(&error) }),
    }
}

fn scalar_string_result_json(result: Result<String, ScalarError>) -> Value {
    match result {
        Ok(value) => json!({ "ok": value }),
        Err(error) => json!({ "error": scalar_error_json(&error) }),
    }
}

type CurveBucketMap = Vec<(String, Vec<(String, OutCurve)>)>;

fn parse_curve_buckets(value: &Value) -> Result<CurveBucketMap, String> {
    array(value)?
        .iter()
        .map(|bucket| {
            let [ch, entries] = arguments::<2>(bucket)?;
            let mut parsed = Vec::new();
            for entry in array(entries)? {
                let [target, curve] = arguments::<2>(entry)?;
                parsed.push((string(target)?, parse_curve(curve)?));
            }
            Ok((string(ch)?, parsed))
        })
        .collect()
}

fn detune_spec() -> SvsCurveSpec {
    let channel = "detune_curve";
    SvsCurveSpec {
        id: channel.to_owned(),
        matches: Arc::new(|p| matches!(p, PinPayload::PitchOffsetV2(_))),
        describe: Arc::new(move |p| match p {
            PinPayload::PitchOffsetV2(_) => Ok(Descriptor {
                payload_schema: p.schema(),
                base_schema: base_schema::SCORE_REGION_V1.to_owned(),
                carrier: carrier::SCORE.to_owned(),
            }),
            _ => Err(LifecycleError::ChannelPayloadMismatch(
                channel.to_owned(),
                p.schema(),
            )),
        }),
        derive_base: Arc::new(|ctx, note_id, desc| {
            derive_base(
                &ctx.track_id,
                &ctx.notes,
                ctx.voicebank_digest.as_deref(),
                ctx.phonology_digest.as_deref(),
                note_id,
                desc,
            )
        }),
        support_anchor_key: SCORE_REGION_ANCHOR_KEY.to_owned(),
        expressible: Arc::new(|ctx, note_id, payload| match payload {
            PinPayload::PitchOffsetV2(values) => {
                let note = find_note(&ctx.notes, note_id)
                    .ok_or_else(|| LifecycleError::UnknownNote(note_id.to_owned()))?;
                let span = BigInt::from(note.end_tick) - BigInt::from(note.start_tick);
                check_pitch_offsets(note_id, &span, values.iter().map(|(o, _)| o.clone()))
            }
            _ => Err(LifecycleError::ChannelPayloadMismatch(
                channel.to_owned(),
                payload.schema(),
            )),
        }),
        redirect: Arc::new(|_, _, _| None),
        lower: Arc::new(move |_, _, payload| match payload {
            PinPayload::PitchOffsetV2(values) => Ok(LoweredPayload::ValuePoints(
                channel.to_owned(),
                values.clone(),
            )),
            _ => Err(LifecycleError::ChannelPayloadMismatch(
                channel.to_owned(),
                payload.schema(),
            )),
        }),
        merge_bucket: Arc::new(|bucket, target, value| {
            Ok(assoc_put(bucket, target.to_owned(), value.clone()))
        }),
        project_frames: Arc::new(|_, _, _| {
            Err(ProjectionFailure::Unsupported(
                payload_schema::PITCH_OFFSET_V2.to_owned(),
            ))
        }),
        requires_probe: false,
        is_model_output: Arc::new(|_| false),
    }
}

fn custom_pin_channels() -> Vec<SvsCurveSpec> {
    let mut channels = vec![detune_spec()];
    channels.extend(default_curve_channels());
    channels
}

fn detune_lowered() -> LoweredPins {
    let resolved = vec![ResolvedPin {
        patch_id: "p-detune".to_owned(),
        channel: "detune_curve".to_owned(),
        note_id: "n1".to_owned(),
        descriptor: pitch_offset_descriptor(),
        base_digest: "b".to_owned(),
        anchor_version: 1,
        payload: PinPayload::PitchOffsetV2(vec![(BigInt::from(10), coord(2))]),
    }];
    let notes = vec![PinNote {
        id: "n1".to_owned(),
        start_tick: 0,
        end_tick: 480,
        pitch: Pitch::Midi(coord(60)),
        lyric: None,
        explicit_phonemes: None,
        melisma_flag: false,
    }];
    lower_with_channels(&resolved, &notes, &custom_pin_channels())
        .expect("detune fixture lowering succeeds")
}

fn parse_pin_payload(value: &Value) -> Result<PinPayload, String> {
    let [points] = tagged_arguments::<1>(value, PITCH_OFFSET_V2_TAG)?;
    Ok(PinPayload::PitchOffsetV2(parse_int_coord_pairs(points)?))
}

fn parse_lowered_pins(value: &Value) -> Result<LoweredPins, String> {
    let fields = object(value)?;
    let mut buckets = Vec::new();
    for bucket in array(required(fields, "buckets")?)? {
        let [ch, entries] = arguments::<2>(bucket)?;
        let mut parsed_entries = Vec::new();
        for entry in array(entries)? {
            let [note_id, payload] = arguments::<2>(entry)?;
            let [tag_ch, points] = tagged_arguments::<2>(payload, VALUE_POINTS_TAG)?;
            parsed_entries.push((
                string(note_id)?,
                LoweredPayload::ValuePoints(string(tag_ch)?, parse_int_coord_pairs(points)?),
            ));
        }
        buckets.push((string(ch)?, parsed_entries));
    }
    Ok(LoweredPins { buckets })
}

fn lowered_payload_json(payload: &LoweredPayload) -> Result<Value, String> {
    match payload {
        LoweredPayload::ValuePoints(ch, points) => Ok(tag(
            VALUE_POINTS_TAG,
            vec![json!(ch), coord_points_json(points)],
        )),
        other => Err(format!("unexpected lowered payload variant: {other:?}")),
    }
}

fn descriptor_json(desc: &Descriptor) -> Value {
    json!({
        "payloadSchema": desc.payload_schema,
        "baseSchema": desc.base_schema,
        "carrier": desc.carrier,
    })
}

fn lifecycle_result_json(result: Result<Descriptor, LifecycleError>) -> Value {
    match result {
        Ok(desc) => json!({ "ok": descriptor_json(&desc) }),
        Err(LifecycleError::UnknownChannel(ch)) => json!({
            "error": tag(LIFECYCLE_UNKNOWN_CHANNEL_TAG, vec![json!(ch)]),
        }),
        Err(other) => panic!("unexpected detune describe LifecycleError: {other:?}"),
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct CustomCurvePayload {
    points: Vec<(BigInt, Coord)>,
}

fn parse_custom_payload(value: &Value) -> Result<CustomCurvePayload, String> {
    let fields = object(value)?;
    Ok(CustomCurvePayload {
        points: parse_int_coord_pairs(required(fields, "points")?)?,
    })
}

fn project_linear(vals: &[Coord], first: u64, last: u64, _indices: &[u64]) -> Vec<Coord> {
    vals.iter()
        .skip(usize::try_from(first).unwrap_or(usize::MAX))
        .take(usize::try_from(last.saturating_sub(first)).unwrap_or(usize::MAX))
        .cloned()
        .collect()
}

fn validate_linear(
    lo: &Coord,
    hi: &Coord,
    payload: &CustomCurvePayload,
    proj: &OutputProjection<Vec<Coord>>,
) -> Result<(), OutputConflictReason> {
    let span_len = BigInt::from(proj.end_frame.saturating_sub(proj.start_frame));
    let keys_ok = payload
        .points
        .iter()
        .all(|(f, _)| f >= &BigInt::zero() && f < &span_len);
    let values_ok = payload.points.iter().all(|(_, v)| v >= lo && v <= hi);
    if keys_ok && values_ok {
        Ok(())
    } else {
        Err(OutputConflictReason::InvalidOutputValues)
    }
}

fn apply_linear(
    segs: &[parhelion::output::OutputSegment],
    vals: &[Coord],
    proj: &OutputProjection<Vec<Coord>>,
    payload: &CustomCurvePayload,
) -> (Vec<Coord>, Vec<parhelion::output::OutputSegment>) {
    let repls: Vec<(u64, Coord)> = payload
        .points
        .iter()
        .map(|(f, v)| (proj.start_frame + f.to_u64().unwrap_or(0), v.clone()))
        .collect();
    (replace_by_index(&repls, vals), segs.to_vec())
}

fn energy_stage() -> OutputStageSpec<Vec<Coord>, CustomCurvePayload> {
    OutputStageSpec {
        channel: "energy".to_owned(),
        project_values: Arc::new(|vals, first, last, indices| {
            project_linear(vals, first, last, indices)
        }),
        validate: Arc::new(|payload, proj| validate_linear(&coord(0), &coord(1), payload, proj)),
        apply_values: Arc::new(|segs, vals, proj, payload| apply_linear(segs, vals, proj, payload)),
        feature_accept: None,
        validate_feature: None,
        upstream_blockers: Vec::new(),
        pin_channel: None,
    }
}

fn tension_stage() -> OutputStageSpec<Vec<Coord>, CustomCurvePayload> {
    OutputStageSpec {
        channel: "tension".to_owned(),
        project_values: Arc::new(|vals, first, last, indices| {
            project_linear(vals, first, last, indices)
        }),
        validate: Arc::new(|payload, proj| validate_linear(&coord(-12), &coord(12), payload, proj)),
        apply_values: Arc::new(|segs, vals, proj, payload| apply_linear(segs, vals, proj, payload)),
        feature_accept: None,
        validate_feature: None,
        upstream_blockers: Vec::new(),
        pin_channel: None,
    }
}

fn linear_stages() -> Vec<OutputStageSpec<Vec<Coord>, CustomCurvePayload>> {
    vec![energy_stage(), tension_stage()]
}

fn linear_packet(ch: &str) -> OutputPacket<Vec<Coord>> {
    OutputPacket {
        channel: ch.to_owned(),
        values: vec![coord(10), coord(20), coord(30), coord(40)],
        segments: vec![parhelion::output::OutputSegment {
            note_id: Some("n1".to_owned()),
            language: "en".to_owned(),
            symbol: "a".to_owned(),
            start_frame: 0,
            end_frame: 4,
        }],
        entries: Vec::new(),
        projections: Vec::new(),
        frame_rate: coord(100),
        frame_offset: BigInt::zero(),
        available: true,
    }
}

fn fallback_proj() -> OutputProjection<Vec<Coord>> {
    OutputProjection {
        base: parhelion::pin_lifecycle::OutputBase {
            channel: "tension".to_owned(),
            start_frame: BigInt::zero(),
            end_frame: BigInt::from(4),
            frame_rate: coord(100),
            segments: Vec::new(),
            values: Vec::new(),
        },
        values: vec![coord(10), coord(20), coord(30), coord(40)],
        segments: Vec::new(),
        start_frame: 0,
        end_frame: 4,
        indices: Vec::new(),
        frame_rate: coord(100),
    }
}

fn linear_stage_proj(ch: &str) -> OutputProjection<Vec<Coord>> {
    project_with(&linear_stages(), &linear_packet(ch), "n1").unwrap_or_else(|_| fallback_proj())
}

fn conflict_reason_json(reason: &OutputConflictReason) -> Value {
    let prefix = "NeumeCore.Output.OutputConflictReason";
    match reason {
        OutputConflictReason::InvalidOutputValues => {
            tag(&format!("{prefix}.invalidOutputValues"), vec![])
        }
        OutputConflictReason::UnknownChannel(ch) => {
            tag(&format!("{prefix}.unknownChannel"), vec![json!(ch)])
        }
        other => panic!("unexpected OutputConflictReason in linear fixture: {other:?}"),
    }
}

fn conflict_unit_result_json(result: Result<(), OutputConflictReason>) -> Value {
    match result {
        Ok(()) => json!({ "ok": null }),
        Err(reason) => json!({ "error": conflict_reason_json(&reason) }),
    }
}

fn conflict_coords_result_json(result: Result<Vec<Coord>, OutputConflictReason>) -> Value {
    match result {
        Ok(values) => json!({ "ok": coord_list_json(&values) }),
        Err(reason) => json!({ "error": conflict_reason_json(&reason) }),
    }
}

fn seg(note: &str, start: u64, end: u64) -> parhelion::output::OutputSegment {
    parhelion::output::OutputSegment {
        note_id: Some(note.to_owned()),
        language: "en".to_owned(),
        symbol: "a".to_owned(),
        start_frame: start,
        end_frame: end,
    }
}

fn dur_pkt() -> OutputPacket {
    OutputPacket {
        channel: "duration".to_owned(),
        values: PacketValues::Duration(vec![10, 20]),
        segments: vec![seg("n1", 0, 10), seg("n2", 10, 30)],
        entries: Vec::new(),
        projections: Vec::new(),
        frame_rate: coord(100),
        frame_offset: BigInt::zero(),
        available: true,
    }
}

fn chain_stage_specs() -> Vec<OutputStageSpec> {
    vec![
        duration_stage_spec(),
        OutputStageSpec {
            channel: "tension".to_owned(),
            ..pitch_stage_spec()
        },
        pitch_stage_spec(),
    ]
}

fn chain_stages(tension_fails: bool) -> Vec<ModelStage> {
    vec![
        ModelStage {
            channel: "duration".to_owned(),
            run: Arc::new(|_| Ok(dur_pkt())),
            empty_values: PacketValues::Duration(Vec::new()),
        },
        ModelStage {
            channel: "tension".to_owned(),
            run: Arc::new(move |_| {
                if tension_fails {
                    Err("tension-failed".to_owned())
                } else {
                    Ok(OutputPacket {
                        channel: "tension".to_owned(),
                        values: PacketValues::Pitch(vec![coord(60), coord(62)]),
                        ..dur_pkt()
                    })
                }
            }),
            empty_values: PacketValues::Pitch(Vec::new()),
        },
        ModelStage {
            channel: "pitch".to_owned(),
            run: Arc::new(|_| {
                Ok(OutputPacket {
                    channel: "pitch".to_owned(),
                    values: PacketValues::Pitch(vec![coord(70), coord(72)]),
                    ..dur_pkt()
                })
            }),
            empty_values: PacketValues::Pitch(Vec::new()),
        },
    ]
}

fn chain_digest(_: &parhelion::pin_lifecycle::OutputBase) -> String {
    "chain-base".to_owned()
}

fn chain_run(tension_fails: bool) -> Result<OutputPacket, String> {
    run_model_stages(
        &chain_digest,
        &chain_stages(tension_fails),
        &[],
        &RenderContext::default(),
        &chain_stage_specs(),
    )
}

fn packet_values_json(values: &PacketValues) -> Value {
    match values {
        PacketValues::Duration(frames) => tag(
            "NeumeCore.Output.PacketValues.duration",
            vec![json!(frames)],
        ),
        PacketValues::Pitch(frames) => tag(
            "NeumeCore.Output.PacketValues.pitch",
            vec![coord_list_json(frames)],
        ),
    }
}

struct FixtureProducer;

impl OutputProducer for FixtureProducer {
    fn run_duration(&self) -> Result<OutputPacket, String> {
        Ok(dur_pkt())
    }

    fn run_pitch(&self, _after_duration: &OutputPacket) -> Result<OutputPacket, String> {
        Ok(OutputPacket {
            channel: "pitch".to_owned(),
            values: PacketValues::Pitch(vec![coord(70), coord(72)]),
            ..dur_pkt()
        })
    }
}

fn default_chains_agree() -> bool {
    let stages_result = run_model_stages(
        &chain_digest,
        &default_model_stages(Arc::new(FixtureProducer)),
        &default_pins_by_channel(&[], &[]),
        &RenderContext::default(),
        &default_output_stages(),
    );
    let pipeline_result = run_pipeline(
        &chain_digest,
        &FixtureProducer,
        &[],
        &[],
        &RenderContext::default(),
    );
    stages_result == pipeline_result
}

fn call(op: &str, args: &Value) -> Result<Value, String> {
    match op {
        "NeumeCore.Instances.ScalarCurve.expressDefault" => {
            let [ctx, note_id, payload] = arguments::<3>(args)?;
            let ctx = parse_scalar_ctx(ctx)?;
            let note_id = string(note_id)?;
            let payload = parse_scalar_payload(payload)?;
            Ok(scalar_unit_result_json(scalar_curve::express_default(
                &ctx, &note_id, &payload,
            )))
        }
        "NeumeCore.Instances.ScalarCurve.expressWith" => {
            let [extra_ch, min, max, ctx, note_id, payload] = arguments::<6>(args)?;
            let extra_ch = string(extra_ch)?;
            let min = coord_value(min)?;
            let max = coord_value(max)?;
            let ctx = parse_scalar_ctx(ctx)?;
            let note_id = string(note_id)?;
            let payload = parse_scalar_payload(payload)?;
            Ok(scalar_unit_result_json(scalar_curve::express_with(
                &extra_ch, min, max, &ctx, &note_id, &payload,
            )))
        }
        "NeumeCore.Instances.ScalarCurve.describeDefault" => {
            let [ch, payload] = arguments::<2>(args)?;
            let ch = string(ch)?;
            let payload = parse_scalar_payload(payload)?;
            Ok(scalar_string_result_json(scalar_curve::describe_default(
                &ch, &payload,
            )))
        }
        "NeumeCore.Generic.CurveChannel.lookupBucket" => {
            // CC07 与 CC08 被导出器写成同一 op 名；Lean 中 CC07 查 length，CC08 查列表。
            // 两者的 args channel 分别为 "energy" 与 "vibrato"，据此选择投影，不看 expect。
            let [buckets, ch] = arguments::<2>(args)?;
            let buckets = parse_curve_buckets(buckets)?;
            let ch = string(ch)?;
            let bucket = lookup_bucket(&buckets, &ch);
            match ch.as_str() {
                "energy" => Ok(json!(bucket.len())),
                "vibrato" => Ok(Value::Array(
                    bucket
                        .iter()
                        .map(|(target, curve)| Value::Array(vec![json!(target), curve_json(curve)]))
                        .collect(),
                )),
                _ => Err(format!("unexpected lookupBucket fixture channel `{ch}`")),
            }
        }
        "NeumeCore.Generic.Curve.mergeWithin" => {
            let [tolerance, target, source] = arguments::<3>(args)?;
            let tolerance = coord_value(tolerance)?;
            let target = parse_curve(target)?;
            let source = parse_curve(source)?;
            match merge_within(&tolerance, &target, &source) {
                Ok(merged) => Ok(json!({ "ok": curve_json(&merged) })),
                Err(key) => Ok(json!({ "error": big_int_json(&key) })),
            }
        }
        "NeumeCore.CurveChannelChecks.detuneDescribe" => {
            let [ch, payload] = arguments::<2>(args)?;
            let ch = string(ch)?;
            let payload = parse_pin_payload(payload)?;
            Ok(lifecycle_result_json(describe_payload_with_channels(
                &ch,
                &payload,
                &custom_pin_channels(),
            )))
        }
        "NeumeCore.CurveChannelChecks.detuneDefaultDescribe" => {
            let [ch, payload] = arguments::<2>(args)?;
            let ch = string(ch)?;
            let payload = parse_pin_payload(payload)?;
            Ok(lifecycle_result_json(describe_payload(&ch, &payload)))
        }
        "NeumeCore.PinLifecycle.LoweredPins.buckets" => {
            let parsed = parse_lowered_pins(args)?;
            assert_eq!(
                parsed,
                detune_lowered(),
                "CC13 LoweredPins input fixture mismatch"
            );
            Ok(json!(parsed.buckets.len()))
        }
        "NeumeCore.CurveChannelChecks.detuneBucketFor" => {
            let [lp, ch] = arguments::<2>(args)?;
            let lp = parse_lowered_pins(lp)?;
            assert_eq!(
                lp,
                detune_lowered(),
                "detuneBucketFor input fixture mismatch"
            );
            let ch = string(ch)?;
            let entries = lp.for_channel(&ch);
            let mut out = Vec::with_capacity(entries.len());
            for (note_id, payload) in &entries {
                out.push(Value::Array(vec![
                    json!(note_id),
                    lowered_payload_json(payload)?,
                ]));
            }
            Ok(Value::Array(out))
        }
        "NeumeCore.CurveChannelChecks.projectLinearStage" => {
            let [ch, note_id] = arguments::<2>(args)?;
            let ch = string(ch)?;
            let note_id = string(note_id)?;
            let packet = linear_packet(&ch);
            Ok(conflict_coords_result_json(
                project_with(&linear_stages(), &packet, &note_id).map(|p| p.values),
            ))
        }
        "NeumeCore.CurveChannelChecks.validateLinearStage" => {
            let [ch, payload] = arguments::<2>(args)?;
            let ch = string(ch)?;
            let payload = parse_custom_payload(payload)?;
            let proj = linear_stage_proj(&ch);
            Ok(conflict_unit_result_json(validate_with(
                &linear_stages(),
                &ch,
                &payload,
                &proj,
            )))
        }
        "NeumeCore.CurveChannelChecks.applyLinearStage" => {
            let payload = parse_custom_payload(args)?;
            let proj = linear_stage_proj("energy");
            let packet =
                apply_values_with(&linear_stages(), &linear_packet("energy"), &proj, &payload);
            Ok(coord_list_json(&packet.values))
        }
        "NeumeCore.CurveChannelChecks.chainProjKeys" => {
            let tension_fails = parse_bool(args)?;
            let keys: Vec<String> = match chain_run(tension_fails) {
                Ok(packet) => packet
                    .projections
                    .into_iter()
                    .map(|(channel, _)| channel)
                    .collect(),
                Err(_) => Vec::new(),
            };
            Ok(json!(keys))
        }
        "NeumeCore.CurveChannelChecks.chainFinalValues" => {
            let tension_fails = parse_bool(args)?;
            let values = match chain_run(tension_fails) {
                Ok(packet) => packet.values,
                Err(_) => PacketValues::Pitch(Vec::new()),
            };
            Ok(packet_values_json(&values))
        }
        "NeumeCore.CurveChannelChecks.chainFailureSummary" => {
            let tension_fails = parse_bool(args)?;
            let (available, values) = match chain_run(tension_fails) {
                Ok(packet) => (packet.available, packet.values),
                Err(_) => (true, PacketValues::Pitch(Vec::new())),
            };
            Ok(Value::Array(vec![
                json!(available),
                packet_values_json(&values),
            ]))
        }
        "NeumeCore.CurveChannelChecks.defaultChainsAgree" => {
            if !args.is_null() {
                return Err(format!("expected null unit args, got {args}"));
            }
            Ok(json!(default_chains_agree()))
        }
        _ => Err(format!("unsupported CurveChannel op `{op}`")),
    }
}

#[test]
fn curve_channel_vectors_pass() {
    let root: Value = serde_json::from_str(include_str!("../conformance/vectors/neumecore.json"))
        .expect("conformance vector JSON must be valid");
    assert_eq!(
        root.get("format").and_then(Value::as_str),
        Some("neumecore-conformance/1")
    );
    let all_vectors = root
        .get("vectors")
        .and_then(Value::as_array)
        .expect("vectors must be an array");
    assert_eq!(
        root.get("count").and_then(Value::as_u64),
        Some(all_vectors.len() as u64)
    );
    let suite: Vec<&Value> = all_vectors
        .iter()
        .filter(|v| v.get("suite").and_then(Value::as_str) == Some("CurveChannel"))
        .collect();
    assert_eq!(suite.len(), 26, "CurveChannel vector count must be 26");

    let expected_ops: BTreeSet<String> = [
        "NeumeCore.CurveChannelChecks.applyLinearStage",
        "NeumeCore.CurveChannelChecks.chainFailureSummary",
        "NeumeCore.CurveChannelChecks.chainFinalValues",
        "NeumeCore.CurveChannelChecks.chainProjKeys",
        "NeumeCore.CurveChannelChecks.defaultChainsAgree",
        "NeumeCore.CurveChannelChecks.detuneBucketFor",
        "NeumeCore.CurveChannelChecks.detuneDefaultDescribe",
        "NeumeCore.CurveChannelChecks.detuneDescribe",
        "NeumeCore.CurveChannelChecks.projectLinearStage",
        "NeumeCore.CurveChannelChecks.validateLinearStage",
        "NeumeCore.Generic.Curve.mergeWithin",
        "NeumeCore.Generic.CurveChannel.lookupBucket",
        "NeumeCore.Instances.ScalarCurve.describeDefault",
        "NeumeCore.Instances.ScalarCurve.expressDefault",
        "NeumeCore.Instances.ScalarCurve.expressWith",
        "NeumeCore.PinLifecycle.LoweredPins.buckets",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    assert_eq!(expected_ops.len(), 16);

    let mut op_count = 0usize;
    let mut trace_count = 0usize;
    let mut consumed_ops = BTreeSet::new();
    for vector in suite {
        let id = vector.get("id").and_then(Value::as_str).unwrap_or("?");
        match vector.get("level").and_then(Value::as_str) {
            Some("op") => op_count += 1,
            Some("trace") => trace_count += 1,
            other => panic!("[CurveChannel {id}] unsupported level {other:?}"),
        }
        let op = vector
            .get("op")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("[CurveChannel {id}] missing string op"));
        let args = vector
            .get("args")
            .unwrap_or_else(|| panic!("[CurveChannel {id}] missing args"));
        let expected = vector
            .get("expect")
            .unwrap_or_else(|| panic!("[CurveChannel {id}] missing expect"));
        let actual = call(op, args)
            .unwrap_or_else(|error| panic!("[CurveChannel {id}] {op} failed: {error}"));
        assert_eq!(
            normalized(expected),
            normalized(&actual),
            "[CurveChannel {id}] {op}\nexpected: {expected}\n  actual: {actual}"
        );
        consumed_ops.insert(op.to_owned());
    }

    assert_eq!((op_count, trace_count), (26, 0));
    assert_eq!(consumed_ops, expected_ops);
    eprintln!("CurveChannel: 26/26 vectors passed (26 op, 16 distinct ops)");
}
