//! 音素时长 `duration` 曲线通道实例。

use std::sync::Arc;

use num_bigint::BigInt;

use crate::{
    generic::curve::Curve,
    phonology::phonology_ref::{SegmentRef, segment_of},
    pin::{model_output_descriptor, phoneme_duration_descriptor},
    pin_lifecycle::{
        CurveChannelContext, FrameIntent, LifecycleError, LoweredPayload, OutputPayload, OutputPin,
        PHONEME_CORRESPONDENCE_ANCHOR_KEY, PinChannel, PinPayload, ProjectionFailure,
        SegmentDuration, SvsCurveSpec, check_duration_v2_length, default_base_providers,
        derive_base_with, find_membership, frame_at_warp, lower_duration_v2_values, memberships_of,
        pin_channel, put_curve_bucket,
    },
    temporal::coord::Coord,
};

pub fn duration_channel() -> PinChannel {
    pin_channel::DURATION.to_owned()
}

pub fn duration_spec() -> SvsCurveSpec {
    SvsCurveSpec {
        id: duration_channel(),
        matches: Arc::new(|payload| match payload {
            PinPayload::PhonemeDurationV2(_) => true,
            PinPayload::ModelOutputV1 { channel, .. } => channel.as_str() == pin_channel::DURATION,
            _ => false,
        }),
        describe: Arc::new(|payload| match payload {
            PinPayload::PhonemeDurationV2(_) => Ok(phoneme_duration_descriptor()),
            PinPayload::ModelOutputV1 {
                channel,
                payload: OutputPayload::Duration(_),
                feature: None,
            } if channel.as_str() == pin_channel::DURATION => Ok(model_output_descriptor()),
            _ => Err(LifecycleError::ChannelPayloadMismatch(
                duration_channel(),
                payload.schema(),
            )),
        }),
        derive_base: Arc::new(|ctx, note_id, desc| {
            derive_base_with(&default_base_providers(), ctx, note_id, desc)
        }),
        support_anchor_key: PHONEME_CORRESPONDENCE_ANCHOR_KEY.to_owned(),
        expressible: Arc::new(|ctx, note_id, payload| match payload {
            PinPayload::PhonemeDurationV2(values) => {
                let memberships = memberships_of(&ctx.notes);
                let membership = find_membership(&memberships, note_id)
                    .ok_or_else(|| LifecycleError::UnknownNote(note_id.to_owned()))?;
                let seq_len = (ctx.phoneme_length)(note_id)
                    .ok_or_else(|| LifecycleError::UnknownNote(note_id.to_owned()))?;
                check_duration_v2_length(
                    note_id,
                    membership,
                    u64::try_from(seq_len).unwrap_or(u64::MAX),
                    values,
                )
            }
            PinPayload::ModelOutputV1 { .. } => Err(LifecycleError::OutputExtractionRequired),
            _ => Err(LifecycleError::ChannelPayloadMismatch(
                duration_channel(),
                payload.schema(),
            )),
        }),
        redirect: Arc::new(|ctx, note_id, payload| match payload {
            PinPayload::PhonemeDurationV2(values) => {
                let memberships = memberships_of(&ctx.notes);
                let membership = find_membership(&memberships, note_id)?;
                if !values.iter().all(|v| v.duration_tick > BigInt::from(0)) {
                    return None;
                }
                Some(PinPayload::PhonemeDurationV2(
                    values
                        .iter()
                        .map(|v| SegmentDuration {
                            segment: segment_of(membership, v.segment.index),
                            duration_tick: v.duration_tick.clone(),
                        })
                        .collect(),
                ))
            }
            _ => None,
        }),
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
                PinPayload::PhonemeDurationV2(values) => {
                    let memberships = memberships_of(&ctx.notes);
                    let membership = find_membership(&memberships, note_id)
                        .ok_or_else(|| LifecycleError::UnknownNote(note_id.to_owned()))?;
                    lower_duration_v2_values(note_id, membership, values)
                        .map(LoweredPayload::PhonemeDuration)
                }
                _ => Err(LifecycleError::ChannelPayloadMismatch(
                    duration_channel(),
                    payload.schema(),
                )),
            },
        ),
        merge_bucket: Arc::new(|bucket, target, value| {
            put_curve_bucket(pin_channel::DURATION, bucket, target, value)
        }),
        project_frames: Arc::new(|ctx, _note_id, payload| match payload {
            PinPayload::PhonemeDurationV2(values) => values
                .iter()
                .map(|value| {
                    let start = (ctx.start_of)(&value.segment)
                        .ok_or_else(|| ProjectionFailure::MissingStart(value.segment.clone()))?;
                    let first = frame_at_warp(&ctx.warp, &start)?;
                    let last = frame_at_warp(
                        &ctx.warp,
                        &(start + Coord::from_integer(value.duration_tick.clone())),
                    )?;
                    if last <= first {
                        return Err(ProjectionFailure::Collapsed(value.segment.clone()));
                    }
                    Ok(FrameIntent::Duration {
                        segment: value.segment.clone(),
                        start: first.clone(),
                        length: last - first,
                    })
                })
                .collect(),
            _ => Err(ProjectionFailure::Unsupported(payload.schema())),
        }),
        requires_probe: true,
        is_model_output: Arc::new(PinPayload::is_model_output),
    }
}

pub fn segment_curve(values: &[SegmentDuration]) -> Curve<SegmentRef, BigInt> {
    Curve {
        points: values
            .iter()
            .map(|v| (v.segment.clone(), v.duration_tick.clone()))
            .collect(),
    }
}
