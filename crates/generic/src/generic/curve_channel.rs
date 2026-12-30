#![allow(clippy::type_complexity, clippy::arc_with_non_send_sync)]

use std::fmt;
use std::sync::Arc;

pub type BucketMap<Target, Lowered> = Vec<(String, Vec<(Target, Lowered)>)>;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RegistryError {
    UnknownChannel(String),
    DuplicateChannel(String),
    UnsupportedPayload,
}

pub struct Spec<Ctx, Target, Payload, Desc, Base, Lowered, FrameOut, Err, ProjErr> {
    pub id: String,
    pub matches: Arc<dyn Fn(&Payload) -> bool>,
    pub describe: Arc<dyn Fn(&Payload) -> Result<Desc, Err>>,
    pub derive_base: Arc<dyn Fn(&Ctx, &Target, &Desc) -> Result<Base, Err>>,
    pub support_anchor_key: String,
    pub expressible: Arc<dyn Fn(&Ctx, &Target, &Payload) -> Result<(), Err>>,
    pub redirect: Arc<dyn Fn(&Ctx, &Target, &Payload) -> Option<Payload>>,
    pub lower: Arc<dyn Fn(&Ctx, &Target, &Payload) -> Result<Lowered, Err>>,
    pub merge_bucket:
        Arc<dyn Fn(&[(Target, Lowered)], &Target, &Lowered) -> Result<Vec<(Target, Lowered)>, Err>>,
    pub project_frames: Arc<dyn Fn(&Ctx, &Target, &Payload) -> Result<Vec<FrameOut>, ProjErr>>,
    pub requires_probe: bool,
    pub is_model_output: Arc<dyn Fn(&Payload) -> bool>,
}

impl<Ctx, Target, Payload, Desc, Base, Lowered, FrameOut, Err, ProjErr> Clone
    for Spec<Ctx, Target, Payload, Desc, Base, Lowered, FrameOut, Err, ProjErr>
{
    fn clone(&self) -> Self {
        Self {
            id: self.id.clone(),
            matches: Arc::clone(&self.matches),
            describe: Arc::clone(&self.describe),
            derive_base: Arc::clone(&self.derive_base),
            support_anchor_key: self.support_anchor_key.clone(),
            expressible: Arc::clone(&self.expressible),
            redirect: Arc::clone(&self.redirect),
            lower: Arc::clone(&self.lower),
            merge_bucket: Arc::clone(&self.merge_bucket),
            project_frames: Arc::clone(&self.project_frames),
            requires_probe: self.requires_probe,
            is_model_output: Arc::clone(&self.is_model_output),
        }
    }
}

impl<Ctx, Target, Payload, Desc, Base, Lowered, FrameOut, Err, ProjErr> fmt::Debug
    for Spec<Ctx, Target, Payload, Desc, Base, Lowered, FrameOut, Err, ProjErr>
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Spec")
            .field("id", &self.id)
            .field("support_anchor_key", &self.support_anchor_key)
            .field("requires_probe", &self.requires_probe)
            .finish()
    }
}

impl<Ctx, Target, Payload, Desc, Base, Lowered, FrameOut, Err, ProjErr>
    Spec<Ctx, Target, Payload, Desc, Base, Lowered, FrameOut, Err, ProjErr>
{
    pub fn matches_payload(&self, payload: &Payload) -> bool {
        (self.matches)(payload)
    }

    pub fn expressible_value(
        &self,
        ctx: &Ctx,
        target: &Target,
        payload: &Payload,
    ) -> Result<(), Err> {
        (self.expressible)(ctx, target, payload)
    }

    pub fn merge_into_bucket(
        &self,
        bucket: &[(Target, Lowered)],
        target: &Target,
        value: &Lowered,
    ) -> Result<Vec<(Target, Lowered)>, Err> {
        (self.merge_bucket)(bucket, target, value)
    }

    pub fn is_output_payload(&self, payload: &Payload) -> bool {
        (self.is_model_output)(payload)
    }
}

pub fn assoc_lookup<'a, K: PartialEq, V>(xs: &'a [(K, V)], key: &K) -> Option<&'a V> {
    xs.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

pub fn assoc_put<K: PartialEq + Clone, V: Clone>(xs: &[(K, V)], key: K, value: V) -> Vec<(K, V)> {
    let mut out = Vec::with_capacity(xs.len() + 1);
    let mut replaced = false;
    for (k, v) in xs {
        if !replaced && k == &key {
            out.push((key.clone(), value.clone()));
            replaced = true;
        } else {
            out.push((k.clone(), v.clone()));
        }
    }
    if !replaced {
        out.push((key, value));
    }
    out
}

pub fn resolve<'a, Ctx, Target, Payload, Desc, Base, Lowered, FrameOut, Err, ProjErr>(
    on_error: impl FnOnce(RegistryError) -> Err,
    registry: &'a [Spec<Ctx, Target, Payload, Desc, Base, Lowered, FrameOut, Err, ProjErr>],
    channel: &str,
) -> Result<&'a Spec<Ctx, Target, Payload, Desc, Base, Lowered, FrameOut, Err, ProjErr>, Err> {
    let mut matching = registry.iter().filter(|s| s.id == channel);
    let first = matching.next();
    match (first, matching.next()) {
        (None, _) => Err(on_error(RegistryError::UnknownChannel(channel.to_owned()))),
        (Some(s), None) => Ok(s),
        (Some(_), Some(_)) => Err(on_error(RegistryError::DuplicateChannel(
            channel.to_owned(),
        ))),
    }
}

pub fn describe_payload<Ctx, Target, Payload, Desc, Base, Lowered, FrameOut, Err, ProjErr>(
    on_error: impl FnOnce(RegistryError) -> Err,
    registry: &[Spec<Ctx, Target, Payload, Desc, Base, Lowered, FrameOut, Err, ProjErr>],
    channel: &str,
    payload: &Payload,
) -> Result<Desc, Err> {
    let s = resolve(on_error, registry, channel)?;
    (s.describe)(payload)
}

#[allow(clippy::too_many_arguments)]
pub fn derive_base<Ctx, Target, Payload, Desc, Base, Lowered, FrameOut, Err, ProjErr>(
    on_error: impl FnOnce(RegistryError) -> Err,
    registry: &[Spec<Ctx, Target, Payload, Desc, Base, Lowered, FrameOut, Err, ProjErr>],
    ctx: &Ctx,
    target: &Target,
    channel: &str,
    desc: &Desc,
) -> Result<Base, Err> {
    let s = resolve(on_error, registry, channel)?;
    (s.derive_base)(ctx, target, desc)
}

pub fn find_for_payload<'a, Ctx, Target, Payload, Desc, Base, Lowered, FrameOut, Err, ProjErr>(
    on_error: impl FnOnce(RegistryError) -> Err,
    registry: &'a [Spec<Ctx, Target, Payload, Desc, Base, Lowered, FrameOut, Err, ProjErr>],
    payload: &Payload,
) -> Result<&'a Spec<Ctx, Target, Payload, Desc, Base, Lowered, FrameOut, Err, ProjErr>, Err> {
    let mut matching = registry.iter().filter(|s| (s.matches)(payload));
    let first = matching.next();
    match (first, matching.next()) {
        (None, _) => Err(on_error(RegistryError::UnsupportedPayload)),
        (Some(s), None) => Ok(s),
        (Some(s), Some(_)) => Err(on_error(RegistryError::DuplicateChannel(s.id.clone()))),
    }
}

pub fn expressible<Ctx, Target, Payload, Desc, Base, Lowered, FrameOut, Err, ProjErr>(
    on_error: impl FnOnce(RegistryError) -> Err,
    registry: &[Spec<Ctx, Target, Payload, Desc, Base, Lowered, FrameOut, Err, ProjErr>],
    ctx: &Ctx,
    target: &Target,
    payload: &Payload,
) -> Result<(), Err> {
    let s = find_for_payload(on_error, registry, payload)?;
    (s.expressible)(ctx, target, payload)
}

pub fn expressible_or_redirect<Ctx, Target, Payload, Desc, Base, Lowered, FrameOut, Err, ProjErr>(
    on_error: impl FnOnce(RegistryError) -> Err,
    registry: &[Spec<Ctx, Target, Payload, Desc, Base, Lowered, FrameOut, Err, ProjErr>],
    ctx: &Ctx,
    target: &Target,
    payload: &Payload,
) -> Result<(Payload, bool), Err>
where
    Payload: Clone,
{
    let s = find_for_payload(on_error, registry, payload)?;
    match (s.expressible)(ctx, target, payload) {
        Ok(()) => Ok((payload.clone(), false)),
        Err(err) => match (s.redirect)(ctx, target, payload) {
            None => Err(err),
            Some(p) => match (s.expressible)(ctx, target, &p) {
                Ok(()) => Ok((p, true)),
                Err(_) => Err(err),
            },
        },
    }
}

pub fn lookup_bucket<Target: Clone, Lowered: Clone>(
    buckets: &BucketMap<Target, Lowered>,
    channel: &str,
) -> Vec<(Target, Lowered)> {
    assoc_lookup(buckets, &channel.to_owned())
        .cloned()
        .unwrap_or_default()
}

pub fn put_channel_pin<Ctx, Target, Payload, Desc, Base, Lowered, FrameOut, Err, ProjErr>(
    on_error: impl FnOnce(RegistryError) -> Err,
    registry: &[Spec<Ctx, Target, Payload, Desc, Base, Lowered, FrameOut, Err, ProjErr>],
    buckets: &BucketMap<Target, Lowered>,
    channel: &str,
    target: &Target,
    value: &Lowered,
) -> Result<BucketMap<Target, Lowered>, Err>
where
    Target: Clone + PartialEq,
    Lowered: Clone,
{
    let s = resolve(on_error, registry, channel)?;
    let updated = (s.merge_bucket)(&lookup_bucket(buckets, channel), target, value)?;
    Ok(assoc_put(buckets, channel.to_owned(), updated))
}

pub fn later_write_wins<Target, Lowered, Err>(
    bucket: &[(Target, Lowered)],
    target: &Target,
    value: &Lowered,
) -> Result<Vec<(Target, Lowered)>, Err>
where
    Target: Clone + PartialEq,
    Lowered: Clone,
{
    Ok(assoc_put(bucket, target.clone(), value.clone()))
}

pub fn unique_or_later_wins<Target, Lowered, Err>(
    is_output: impl Fn(&Lowered) -> bool,
    mk_error: Err,
    bucket: &[(Target, Lowered)],
    target: &Target,
    value: &Lowered,
) -> Result<Vec<(Target, Lowered)>, Err>
where
    Target: Clone + PartialEq,
    Lowered: Clone,
{
    match assoc_lookup(bucket, target) {
        Some(prev) if is_output(prev) || is_output(value) => Err(mk_error),
        _ => later_write_wins(bucket, target, value),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestSpec = Spec<(), String, (String, i32), String, String, i32, i32, String, ()>;

    fn on_err(e: RegistryError) -> String {
        format!("{e:?}")
    }

    fn make_spec(id: &str, match_tag: &str) -> TestSpec {
        let tag = match_tag.to_owned();
        TestSpec {
            id: id.to_owned(),
            matches: Arc::new(move |p: &(String, i32)| p.0 == tag),
            describe: Arc::new(|p: &(String, i32)| Ok(format!("desc:{}", p.1))),
            derive_base: Arc::new(|_ctx, target: &String, desc: &String| {
                Ok(format!("{target}:{desc}"))
            }),
            support_anchor_key: "anchor".to_owned(),
            expressible: Arc::new(|_ctx, _target, p: &(String, i32)| {
                if p.1 >= 0 {
                    Ok(())
                } else {
                    Err(format!("neg:{}", p.1))
                }
            }),
            redirect: Arc::new(|_ctx, _target, p: &(String, i32)| {
                if p.1 == -1 {
                    Some((p.0.clone(), -100))
                } else {
                    None
                }
            }),
            lower: Arc::new(|_ctx, _target, p: &(String, i32)| Ok(p.1)),
            merge_bucket: Arc::new(|bucket, target: &String, value: &i32| {
                later_write_wins::<_, _, String>(bucket, target, value)
            }),
            project_frames: Arc::new(|_ctx, _target, p: &(String, i32)| Ok(vec![p.1])),
            requires_probe: false,
            is_model_output: Arc::new(|_p| false),
        }
    }

    #[test]
    fn resolve_zero_one_many() {
        let reg = vec![make_spec("a", "tagA"), make_spec("b", "tagB")];
        assert_eq!(resolve(on_err, &reg, "a").unwrap().id, "a");
        assert!(matches!(
            resolve(on_err, &reg, "missing"),
            Err(e) if e == on_err(RegistryError::UnknownChannel("missing".into()))
        ));

        let dup = vec![make_spec("a", "tagA"), make_spec("a", "tagA2")];
        assert!(matches!(
            resolve(on_err, &dup, "a"),
            Err(e) if e == on_err(RegistryError::DuplicateChannel("a".into()))
        ));
    }

    #[test]
    fn find_for_payload_counts_matches_not_first() {
        let reg = vec![make_spec("a", "x"), make_spec("b", "y")];
        assert_eq!(
            find_for_payload(on_err, &reg, &("x".into(), 1)).unwrap().id,
            "a"
        );
        assert!(matches!(
            find_for_payload(on_err, &reg, &("z".into(), 1)),
            Err(e) if e == on_err(RegistryError::UnsupportedPayload)
        ));

        let overlapping = vec![make_spec("a", "x"), make_spec("a2", "x")];
        assert!(matches!(
            find_for_payload(on_err, &overlapping, &("x".into(), 1)),
            Err(e) if e == on_err(RegistryError::DuplicateChannel("a".into()))
        ));
    }

    #[test]
    fn expressible_or_redirect_keeps_original_error() {
        let reg = vec![make_spec("a", "x")];
        let ctx = ();
        let target = "n1".to_owned();

        assert_eq!(
            expressible_or_redirect(on_err, &reg, &ctx, &target, &("x".into(), 5)),
            Ok((("x".into(), 5), false))
        );

        let redirected = expressible_or_redirect(on_err, &reg, &ctx, &target, &("x".into(), -1));
        assert!(redirected.is_err());
        assert_eq!(redirected.unwrap_err(), "neg:-1");

        let no_redirect = expressible_or_redirect(on_err, &reg, &ctx, &target, &("x".into(), -2));
        assert_eq!(no_redirect, Err("neg:-2".to_owned()));

        let reg_redirect_ok = vec![TestSpec {
            redirect: Arc::new(|_ctx, _target, p: &(String, i32)| Some((p.0.clone(), p.1.abs()))),
            ..make_spec("a", "x")
        }];
        assert_eq!(
            expressible_or_redirect(on_err, &reg_redirect_ok, &ctx, &target, &("x".into(), -7)),
            Ok((("x".into(), 7), true))
        );
    }

    #[test]
    fn assoc_put_preserves_position_and_appends_missing() {
        let xs = vec![("b", 1), ("a", 2), ("b", 3)];
        assert_eq!(assoc_lookup(&xs, &"b"), Some(&1));
        let updated = assoc_put(&xs, "a", 9);
        assert_eq!(updated, vec![("b", 1), ("a", 9), ("b", 3)]);
        let appended = assoc_put(&updated, "c", 4);
        assert_eq!(appended, vec![("b", 1), ("a", 9), ("b", 3), ("c", 4)]);
    }

    #[test]
    fn put_channel_pin_isolates_buckets_and_does_not_sort() {
        let reg = vec![make_spec("detune_curve", "x"), make_spec("pitch", "y")];
        let mut buckets: BucketMap<String, i32> = vec![
            ("pitch".into(), vec![("n2".into(), 60)]),
            ("energy".into(), vec![("n9".into(), 50)]),
        ];
        buckets =
            put_channel_pin(on_err, &reg, &buckets, "detune_curve", &"n1".to_owned(), &2).unwrap();
        buckets = put_channel_pin(on_err, &reg, &buckets, "pitch", &"n1".to_owned(), &70).unwrap();

        assert_eq!(buckets[0].0, "pitch");
        assert_eq!(buckets[1].0, "energy");
        assert_eq!(buckets[2].0, "detune_curve");
        assert_eq!(
            lookup_bucket(&buckets, "detune_curve"),
            vec![("n1".to_owned(), 2)]
        );
        assert_eq!(
            lookup_bucket(&buckets, "energy"),
            vec![("n9".to_owned(), 50)]
        );
        assert_eq!(lookup_bucket(&buckets, "unknown"), Vec::new());
        assert_eq!(
            lookup_bucket(&buckets, "pitch"),
            vec![("n2".to_owned(), 60), ("n1".to_owned(), 70)]
        );
    }

    #[test]
    fn unique_or_later_wins_rejects_output_collisions() {
        let bucket = vec![("n1".to_owned(), 1), ("n2".to_owned(), 2)];
        let out = |v: &i32| *v >= 10;
        assert_eq!(
            unique_or_later_wins(out, "conflict", &bucket, &"n1".to_owned(), &20),
            Err("conflict")
        );
        assert_eq!(
            unique_or_later_wins(out, "conflict", &bucket, &"n1".to_owned(), &5),
            Ok(vec![("n1".to_owned(), 5), ("n2".to_owned(), 2)])
        );
        assert_eq!(
            unique_or_later_wins(out, "conflict", &bucket, &"n3".to_owned(), &30),
            Ok(vec![
                ("n1".to_owned(), 1),
                ("n2".to_owned(), 2),
                ("n3".to_owned(), 30)
            ])
        );
    }

    #[test]
    fn spec_clone_and_debug_do_not_require_payload_bounds() {
        #[derive(Clone)]
        struct NoDebug;
        let mut s: Spec<(), (), NoDebug, (), (), (), (), (), ()> = Spec {
            id: "s".into(),
            matches: Arc::new(|_| true),
            describe: Arc::new(|_| Ok(())),
            derive_base: Arc::new(|_, _, _| Ok(())),
            support_anchor_key: "k".into(),
            expressible: Arc::new(|_, _, _| Ok(())),
            redirect: Arc::new(|_, _, _| None),
            lower: Arc::new(|_, _, _| Ok(())),
            merge_bucket: Arc::new(|_, _, _| Ok(vec![])),
            project_frames: Arc::new(|_, _, _| Ok(vec![])),
            requires_probe: true,
            is_model_output: Arc::new(|_| false),
        };
        let c = s.clone();
        s.id = "changed".into();
        assert_eq!(c.id, "s");
        assert_eq!(
            format!("{c:?}"),
            "Spec { id: \"s\", support_anchor_key: \"k\", requires_probe: true }"
        );
    }
}
