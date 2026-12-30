//! 标量曲线通道实例工厂：以 `TaggedCurve<BigInt, Coord>` 为统一载荷信封。

#![allow(clippy::result_large_err)]

use std::sync::Arc;

use num_bigint::BigInt;
use num_traits::Zero;

use crate::generic::curve::{Curve, TaggedCurve};
use crate::temporal::coord::Coord;

pub type Payload = TaggedCurve<BigInt, Coord>;
pub type OutCurve = Curve<BigInt, Coord>;
pub type BucketMap = Vec<(String, Vec<(String, OutCurve)>)>;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Ctx {
    pub track_id: String,
    pub spans: Vec<(String, (BigInt, BigInt))>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Base {
    pub track_id: String,
    pub note_id: String,
    pub channel: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Error {
    UnknownNote(String),
    WrongChannel(String, String),
    KeyOutOfRange(BigInt, BigInt, BigInt),
    ValueOutOfRange(Coord, Coord, Coord),
    UnknownChannel(String),
    DuplicateChannel(String),
    UnsupportedPayload,
}

pub type ScalarMatches = Arc<dyn Fn(&Payload) -> bool>;
pub type ScalarDescribe = Arc<dyn Fn(&Payload) -> Result<String, Error>>;
pub type ScalarDeriveBase = Arc<dyn Fn(&Ctx, &str, &str) -> Result<Base, Error>>;
pub type ScalarExpressible = Arc<dyn Fn(&Ctx, &str, &Payload) -> Result<(), Error>>;
pub type ScalarRedirect = Arc<dyn Fn(&Ctx, &str, &Payload) -> Option<Payload>>;
pub type ScalarLower = Arc<dyn Fn(&Ctx, &str, &Payload) -> Result<OutCurve, Error>>;
pub type ScalarMergeBucket =
    Arc<dyn Fn(&[(String, OutCurve)], &str, &OutCurve) -> Result<Vec<(String, OutCurve)>, Error>>;
pub type ScalarProjectFrames =
    Arc<dyn Fn(&Ctx, &str, &Payload) -> Result<Vec<(BigInt, Coord)>, Error>>;

pub struct Spec {
    pub id: String,
    pub matches: ScalarMatches,
    pub describe: ScalarDescribe,
    pub derive_base: ScalarDeriveBase,
    pub support_anchor_key: String,
    pub expressible: ScalarExpressible,
    pub redirect: ScalarRedirect,
    pub lower: ScalarLower,
    pub merge_bucket: ScalarMergeBucket,
    pub project_frames: ScalarProjectFrames,
    pub requires_probe: bool,
    pub is_model_output: Arc<dyn Fn(&Payload) -> bool>,
}

impl Clone for Spec {
    fn clone(&self) -> Self {
        Self {
            id: self.id.clone(),
            matches: self.matches.clone(),
            describe: self.describe.clone(),
            derive_base: self.derive_base.clone(),
            support_anchor_key: self.support_anchor_key.clone(),
            expressible: self.expressible.clone(),
            redirect: self.redirect.clone(),
            lower: self.lower.clone(),
            merge_bucket: self.merge_bucket.clone(),
            project_frames: self.project_frames.clone(),
            requires_probe: self.requires_probe,
            is_model_output: self.is_model_output.clone(),
        }
    }
}

impl std::fmt::Debug for Spec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Spec")
            .field("id", &self.id)
            .field("support_anchor_key", &self.support_anchor_key)
            .field("requires_probe", &self.requires_probe)
            .finish()
    }
}

fn assoc_lookup<'a, K: PartialEq, V>(xs: &'a [(K, V)], key: &K) -> Option<&'a V> {
    xs.iter()
        .find(|(candidate, _)| candidate == key)
        .map(|(_, v)| v)
}

fn assoc_put<K: PartialEq + Clone, V: Clone>(xs: &[(K, V)], key: K, value: V) -> Vec<(K, V)> {
    let mut out = xs.to_vec();
    if let Some((_, current)) = out.iter_mut().find(|(candidate, _)| *candidate == key) {
        *current = value;
    } else {
        out.push((key, value));
    }
    out
}

fn resolve_spec<'a>(registry: &'a [Spec], channel: &str) -> Result<&'a Spec, Error> {
    let mut matching = registry.iter().filter(|spec| spec.id == channel);
    let Some(first) = matching.next() else {
        return Err(Error::UnknownChannel(channel.to_owned()));
    };
    if matching.next().is_some() {
        return Err(Error::DuplicateChannel(channel.to_owned()));
    }
    Ok(first)
}

fn find_for_payload<'a>(registry: &'a [Spec], payload: &Payload) -> Result<&'a Spec, Error> {
    let mut matching = registry.iter().filter(|spec| (spec.matches)(payload));
    let Some(first) = matching.next() else {
        return Err(Error::UnsupportedPayload);
    };
    if matching.next().is_some() {
        return Err(Error::DuplicateChannel(first.id.clone()));
    }
    Ok(first)
}

fn lookup_bucket(
    buckets: &[(String, Vec<(String, OutCurve)>)],
    channel: &str,
) -> Vec<(String, OutCurve)> {
    assoc_lookup(buckets, &channel.to_owned())
        .cloned()
        .unwrap_or_default()
}

pub fn later_write_wins(
    bucket: &[(String, OutCurve)],
    target: &str,
    value: &OutCurve,
) -> Vec<(String, OutCurve)> {
    assoc_put(bucket, target.to_owned(), value.clone())
}

pub fn span_start(ctx: &Ctx, note_id: &str) -> Option<BigInt> {
    assoc_lookup(&ctx.spans, &note_id.to_owned()).map(|(start, _)| start.clone())
}

pub fn check_items(
    key_hi: &BigInt,
    min_val: &Coord,
    max_val: &Coord,
    points: &[(BigInt, Coord)],
) -> Result<(), Error> {
    for (k, v) in points {
        if k < &BigInt::from(0) || k >= key_hi {
            return Err(Error::KeyOutOfRange(
                k.clone(),
                BigInt::from(0),
                key_hi.clone(),
            ));
        }
        if v < min_val || v > max_val {
            return Err(Error::ValueOutOfRange(
                v.clone(),
                min_val.clone(),
                max_val.clone(),
            ));
        }
    }
    Ok(())
}

pub fn mk_spec(channel: impl Into<String>, min_val: Coord, max_val: Coord) -> Spec {
    let id = channel.into();
    let describe_id = id.clone();
    let base_id = id.clone();
    Spec {
        matches: {
            let match_id = id.clone();
            Arc::new(move |p| p.channel == match_id)
        },
        id,
        describe: Arc::new(move |p| {
            if p.channel == describe_id {
                Ok(describe_id.clone())
            } else {
                Err(Error::WrongChannel(describe_id.clone(), p.channel.clone()))
            }
        }),
        derive_base: Arc::new(move |ctx: &Ctx, note_id: &str, _desc: &str| {
            if assoc_lookup(&ctx.spans, &note_id.to_owned()).is_some() {
                Ok(Base {
                    track_id: ctx.track_id.clone(),
                    note_id: note_id.to_owned(),
                    channel: base_id.clone(),
                })
            } else {
                Err(Error::UnknownNote(note_id.to_owned()))
            }
        }),
        support_anchor_key: "scalar_curve_v1".to_owned(),
        expressible: Arc::new(move |ctx: &Ctx, note_id: &str, p: &Payload| {
            let (start_tick, end_tick) = assoc_lookup(&ctx.spans, &note_id.to_owned())
                .ok_or_else(|| Error::UnknownNote(note_id.to_owned()))?;
            check_items(
                &(end_tick - start_tick),
                &min_val,
                &max_val,
                &p.curve.points,
            )
        }),
        redirect: Arc::new(|_, _, _| None),
        lower: Arc::new(|ctx: &Ctx, note_id: &str, p: &Payload| {
            let start_tick =
                span_start(ctx, note_id).ok_or_else(|| Error::UnknownNote(note_id.to_owned()))?;
            Ok(Curve {
                points: p
                    .curve
                    .points
                    .iter()
                    .map(|(k, v)| (start_tick.clone() + k, v.clone()))
                    .collect(),
            })
        }),
        merge_bucket: Arc::new(|bucket, target, value| Ok(later_write_wins(bucket, target, value))),
        project_frames: Arc::new(|ctx: &Ctx, note_id: &str, p: &Payload| {
            let start_tick =
                span_start(ctx, note_id).ok_or_else(|| Error::UnknownNote(note_id.to_owned()))?;
            Ok(p.curve
                .points
                .iter()
                .map(|(k, v)| (start_tick.clone() + k, v.clone()))
                .collect())
        }),
        requires_probe: false,
        is_model_output: Arc::new(|_| false),
    }
}

pub fn energy_spec() -> Spec {
    mk_spec(
        "energy",
        Coord::zero(),
        Coord::from_integer(BigInt::from(1)),
    )
}

pub fn breath_spec() -> Spec {
    mk_spec(
        "breath",
        Coord::zero(),
        Coord::from_integer(BigInt::from(1)),
    )
}

pub fn vibrato_spec() -> Spec {
    mk_spec(
        "vibrato",
        Coord::from_integer(BigInt::from(-2)),
        Coord::from_integer(BigInt::from(2)),
    )
}

pub fn default_specs() -> Vec<Spec> {
    vec![energy_spec(), breath_spec(), vibrato_spec()]
}

pub fn express_default(ctx: &Ctx, note_id: &str, p: &Payload) -> Result<(), Error> {
    let specs = default_specs();
    let spec = find_for_payload(&specs, p)?;
    (spec.expressible)(ctx, note_id, p)
}

pub fn express_with(
    extra_channel: &str,
    min_val: Coord,
    max_val: Coord,
    ctx: &Ctx,
    note_id: &str,
    p: &Payload,
) -> Result<(), Error> {
    let mut specs = vec![mk_spec(extra_channel, min_val, max_val)];
    specs.extend(default_specs());
    let spec = find_for_payload(&specs, p)?;
    (spec.expressible)(ctx, note_id, p)
}

pub fn describe_default(channel: &str, p: &Payload) -> Result<String, Error> {
    let specs = default_specs();
    let spec = resolve_spec(&specs, channel)?;
    (spec.describe)(p)
}

pub fn put_default_bucket(
    buckets: &[(String, Vec<(String, OutCurve)>)],
    channel: &str,
    target: &str,
    value: &OutCurve,
) -> Result<BucketMap, Error> {
    let specs = default_specs();
    let spec = resolve_spec(&specs, channel)?;
    let updated = (spec.merge_bucket)(&lookup_bucket(buckets, channel), target, value)?;
    Ok(assoc_put(buckets, channel.to_owned(), updated))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> Ctx {
        Ctx {
            track_id: "t".to_owned(),
            spans: vec![("n1".to_owned(), (BigInt::from(0), BigInt::from(100)))],
        }
    }

    fn curve_payload(channel: &str, points: Vec<(i64, i64)>) -> Payload {
        TaggedCurve {
            channel: channel.to_owned(),
            curve: Curve {
                points: points
                    .into_iter()
                    .map(|(k, v)| (BigInt::from(k), Coord::from_integer(BigInt::from(v))))
                    .collect(),
            },
        }
    }

    #[test]
    fn scalar_instances_enforce_their_own_ranges_and_channels() {
        let half = TaggedCurve {
            channel: "energy".to_owned(),
            curve: Curve {
                points: vec![
                    (
                        BigInt::from(0),
                        Coord::from_integer(BigInt::from(1)) / Coord::from_integer(BigInt::from(2)),
                    ),
                    (BigInt::from(10), Coord::from_integer(BigInt::from(1))),
                ],
            },
        };
        assert_eq!(express_default(&ctx(), "n1", &half), Ok(()));

        let too_high = curve_payload("energy", vec![(0, 3)]);
        let err = express_default(&ctx(), "n1", &too_high);
        assert!(matches!(err, Err(Error::ValueOutOfRange(_, _, _))));

        assert_eq!(
            express_with(
                "tension",
                Coord::from_integer(BigInt::from(-12)),
                Coord::from_integer(BigInt::from(12)),
                &ctx(),
                "n1",
                &curve_payload("tension", vec![(5, -11)]),
            ),
            Ok(())
        );
        assert_eq!(
            describe_default("energy", &curve_payload("vibrato", vec![(0, 1)])),
            Err(Error::WrongChannel(
                "energy".to_owned(),
                "vibrato".to_owned()
            ))
        );
        assert_eq!(
            describe_default("unknown_curve", &half),
            Err(Error::UnknownChannel("unknown_curve".to_owned()))
        );
    }

    #[test]
    fn lower_shifts_relative_keys_by_span_start_and_buckets_separate_channels() {
        let spec = energy_spec();
        let lowered = (spec.lower)(
            &Ctx {
                track_id: "t".to_owned(),
                spans: vec![("n1".to_owned(), (BigInt::from(20), BigInt::from(120)))],
            },
            "n1",
            &curve_payload("energy", vec![(0, 1), (10, 1)]),
        )
        .unwrap();
        assert_eq!(lowered.points[0].0, BigInt::from(20));
        assert_eq!(lowered.points[1].0, BigInt::from(30));

        let buckets = put_default_bucket(
            &[],
            "energy",
            "n1",
            &curve_payload("energy", vec![(0, 1)]).curve,
        )
        .unwrap();
        assert_eq!(buckets.len(), 1);
        assert_eq!(buckets[0].0, "energy");
        assert!(lookup_bucket(&buckets, "vibrato").is_empty());
        assert_eq!(
            put_default_bucket(&buckets, "vibrato", "n1", &lowered),
            Ok(assoc_put(
                &buckets,
                "vibrato".to_owned(),
                later_write_wins(&[], "n1", &lowered),
            ))
        );
    }
}
