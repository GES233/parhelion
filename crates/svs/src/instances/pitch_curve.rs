//! 绝对音高 `pitch` 与相对偏移 `pitch_offset` 曲线通道实例。

use std::sync::Arc;

use num_bigint::BigInt;

use crate::{
    generic::curve::Curve,
    pin::{
        lower_pitch_v2, model_output_descriptor, pitch_curve_descriptor, pitch_offset_descriptor,
        score_pitch_descriptor,
    },
    pin_lifecycle::{
        CurveChannelContext, FrameIntent, LifecycleError, LoweredCurvePoint, LoweredPayload,
        OutputPayload, OutputPin, PinChannel, PinPayload, PitchValue, ProjectionFailure,
        SCORE_REGION_ANCHOR_KEY, SvsCurveSpec, check_pitch_offsets, default_base_providers,
        derive_base_with, find_note, frame_at_warp, pin_channel, put_curve_bucket,
    },
    temporal::coord::Coord,
};

pub fn pitch_channel() -> PinChannel {
    pin_channel::PITCH.to_owned()
}

pub fn pitch_offset_channel() -> PinChannel {
    pin_channel::PITCH_OFFSET.to_owned()
}

pub fn pitch_spec() -> SvsCurveSpec {
    SvsCurveSpec {
        id: pitch_channel(),
        matches: Arc::new(|payload| match payload {
            PinPayload::ScorePitchV2(_) | PinPayload::PitchCurveV2(_) => true,
            PinPayload::ModelOutputV1 { channel, .. } => channel.as_str() == pin_channel::PITCH,
            _ => false,
        }),
        describe: Arc::new(|payload| match payload {
            PinPayload::ScorePitchV2(_) => Ok(score_pitch_descriptor()),
            PinPayload::PitchCurveV2(_) => Ok(pitch_curve_descriptor()),
            PinPayload::ModelOutputV1 {
                channel,
                payload: OutputPayload::Pitch(_),
                ..
            } if channel.as_str() == pin_channel::PITCH => Ok(model_output_descriptor()),
            _ => Err(LifecycleError::ChannelPayloadMismatch(
                pitch_channel(),
                payload.schema(),
            )),
        }),
        derive_base: Arc::new(|ctx, note_id, desc| {
            derive_base_with(&default_base_providers(), ctx, note_id, desc)
        }),
        support_anchor_key: SCORE_REGION_ANCHOR_KEY.to_owned(),
        expressible: Arc::new(|ctx, note_id, payload| match payload {
            PinPayload::ScorePitchV2(values) => {
                let note = find_note(&ctx.notes, note_id)
                    .ok_or_else(|| LifecycleError::UnknownNote(note_id.to_owned()))?;
                let span = BigInt::from(note.end_tick) - BigInt::from(note.start_tick);
                check_pitch_offsets(
                    note_id,
                    &span,
                    values.iter().map(|(offset, _)| offset.clone()),
                )
            }
            PinPayload::PitchCurveV2(points) => {
                let note = find_note(&ctx.notes, note_id)
                    .ok_or_else(|| LifecycleError::UnknownNote(note_id.to_owned()))?;
                let span = BigInt::from(note.end_tick) - BigInt::from(note.start_tick);
                check_pitch_offsets(
                    note_id,
                    &span,
                    points.iter().map(|pt| pt.offset_tick.clone()),
                )
            }
            PinPayload::ModelOutputV1 { .. } => Err(LifecycleError::OutputExtractionRequired),
            _ => Err(LifecycleError::ChannelPayloadMismatch(
                pitch_channel(),
                payload.schema(),
            )),
        }),
        redirect: Arc::new(|_, _, _| None),
        lower: Arc::new(
            |ctx: &CurveChannelContext<'_>, note_id, payload| match payload {
                PinPayload::ModelOutputV1 {
                    channel,
                    payload: out,
                    feature,
                } => Ok(LoweredPayload::ModelOutput(Box::new(OutputPin {
                    patch_id: Some(ctx.patch_id.clone()),
                    channel: channel.clone(),
                    base_digest: ctx.base_digest.clone(),
                    payload: out.clone(),
                    feature: feature.clone(),
                    anchor_version: ctx.anchor_version,
                }))),
                PinPayload::ScorePitchV2(values) => {
                    let note = find_note(&ctx.notes, note_id)
                        .ok_or_else(|| LifecycleError::UnknownNote(note_id.to_owned()))?;
                    Ok(LoweredPayload::PitchPoints(lower_pitch_v2(
                        note.start_tick,
                        values,
                    )))
                }
                PinPayload::PitchCurveV2(points) => {
                    let note = find_note(&ctx.notes, note_id)
                        .ok_or_else(|| LifecycleError::UnknownNote(note_id.to_owned()))?;
                    Ok(LoweredPayload::PitchCurve(
                        points
                            .iter()
                            .map(|pt| LoweredCurvePoint {
                                tick: BigInt::from(note.start_tick) + &pt.offset_tick,
                                value: pt.value.clone(),
                                handle_left: pt.handle_left.clone(),
                                handle_right: pt.handle_right.clone(),
                            })
                            .collect(),
                    ))
                }
                _ => Err(LifecycleError::ChannelPayloadMismatch(
                    pitch_channel(),
                    payload.schema(),
                )),
            },
        ),
        merge_bucket: Arc::new(|bucket, target, value| {
            put_curve_bucket(pin_channel::PITCH, bucket, target, value)
        }),
        project_frames: Arc::new(|ctx, note_id, payload| match payload {
            PinPayload::ScorePitchV2(points) => {
                let note = find_note(&ctx.notes, note_id).ok_or_else(|| {
                    ProjectionFailure::Invalid(LifecycleError::UnknownNote(note_id.to_owned()))
                })?;
                points
                    .iter()
                    .map(|(offset, value)| {
                        let tick = Coord::from_integer(BigInt::from(note.start_tick) + offset);
                        Ok(FrameIntent::Point {
                            channel: pin_channel::PITCH.to_owned(),
                            frame: frame_at_warp(&ctx.warp, &tick)?,
                            value: PitchValue::Absolute(value.clone()),
                        })
                    })
                    .collect()
            }
            _ => Err(ProjectionFailure::Unsupported(payload.schema())),
        }),
        requires_probe: false,
        is_model_output: Arc::new(PinPayload::is_model_output),
    }
}

pub fn pitch_offset_spec() -> SvsCurveSpec {
    SvsCurveSpec {
        id: pitch_offset_channel(),
        matches: Arc::new(|payload| matches!(payload, PinPayload::PitchOffsetV2(_))),
        describe: Arc::new(|payload| match payload {
            PinPayload::PitchOffsetV2(_) => Ok(pitch_offset_descriptor()),
            _ => Err(LifecycleError::ChannelPayloadMismatch(
                pitch_offset_channel(),
                payload.schema(),
            )),
        }),
        derive_base: Arc::new(|ctx, note_id, desc| {
            derive_base_with(&default_base_providers(), ctx, note_id, desc)
        }),
        support_anchor_key: SCORE_REGION_ANCHOR_KEY.to_owned(),
        expressible: Arc::new(|ctx, note_id, payload| match payload {
            PinPayload::PitchOffsetV2(values) => {
                let note = find_note(&ctx.notes, note_id)
                    .ok_or_else(|| LifecycleError::UnknownNote(note_id.to_owned()))?;
                let span = BigInt::from(note.end_tick) - BigInt::from(note.start_tick);
                check_pitch_offsets(
                    note_id,
                    &span,
                    values.iter().map(|(offset, _)| offset.clone()),
                )
            }
            _ => Err(LifecycleError::ChannelPayloadMismatch(
                pitch_offset_channel(),
                payload.schema(),
            )),
        }),
        redirect: Arc::new(|_, _, _| None),
        lower: Arc::new(
            |ctx: &CurveChannelContext<'_>, note_id, payload| match payload {
                PinPayload::PitchOffsetV2(values) => {
                    let note = find_note(&ctx.notes, note_id)
                        .ok_or_else(|| LifecycleError::UnknownNote(note_id.to_owned()))?;
                    Ok(LoweredPayload::PitchOffsets(lower_pitch_v2(
                        note.start_tick,
                        values,
                    )))
                }
                _ => Err(LifecycleError::ChannelPayloadMismatch(
                    pitch_offset_channel(),
                    payload.schema(),
                )),
            },
        ),
        merge_bucket: Arc::new(|bucket, target, value| {
            put_curve_bucket(pin_channel::PITCH_OFFSET, bucket, target, value)
        }),
        project_frames: Arc::new(|ctx, note_id, payload| match payload {
            PinPayload::PitchOffsetV2(points) => {
                let note = find_note(&ctx.notes, note_id).ok_or_else(|| {
                    ProjectionFailure::Invalid(LifecycleError::UnknownNote(note_id.to_owned()))
                })?;
                points
                    .iter()
                    .map(|(offset, value)| {
                        let tick = Coord::from_integer(BigInt::from(note.start_tick) + offset);
                        Ok(FrameIntent::Point {
                            channel: pin_channel::PITCH_OFFSET.to_owned(),
                            frame: frame_at_warp(&ctx.warp, &tick)?,
                            value: PitchValue::Offset(value.clone()),
                        })
                    })
                    .collect()
            }
            _ => Err(ProjectionFailure::Unsupported(payload.schema())),
        }),
        requires_probe: false,
        is_model_output: Arc::new(PinPayload::is_model_output),
    }
}

pub fn absolute_curve(
    values: Vec<(BigInt, crate::pitch::Pitch)>,
) -> Curve<BigInt, crate::pitch::Pitch> {
    Curve { points: values }
}

pub fn offset_curve(values: Vec<(BigInt, Coord)>) -> Curve<BigInt, Coord> {
    Curve { points: values }
}
