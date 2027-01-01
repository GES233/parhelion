//! 引擎无关的两阶段检查、无短路错误聚合与端口折叠。

use super::track::{DeadReason, EditPatch, TrackId, lookup_assoc, put_assoc};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ResolveStage {
    Static,
    Probe,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct PortRef<Node, Port> {
    pub node: Node,
    pub port: Port,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DigestCheckResult<Payload> {
    Ok(Payload),
    Conflict {
        expected_digest: String,
        actual_digest: String,
    },
}

pub type Bindings<Node, Port, Val> = Vec<(PortRef<Node, Port>, Val)>;
pub type Projection<'a, Ctx, Payload, Base, ProjErr> =
    dyn Fn(&Ctx, &EditPatch<Payload>) -> Result<Base, ProjErr> + 'a;
pub type Target<'a, Payload, Node, Port, Val> =
    dyn Fn(&EditPatch<Payload>, &Payload) -> Bindings<Node, Port, Val> + 'a;

pub struct ChannelSpec<'a, Ctx, Payload, Base, ProjErr, Node, Port, Val> {
    pub resolve_stage: ResolveStage,
    pub projection: Box<Projection<'a, Ctx, Payload, Base, ProjErr>>,
    pub target: Box<Target<'a, Payload, Node, Port, Val>>,
}

pub type ChannelRegistry<'a, Ctx, Payload, Base, ProjErr, Node, Port, Val> = Vec<(
    String,
    ChannelSpec<'a, Ctx, Payload, Base, ProjErr, Node, Port, Val>,
)>;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CheckEntryKind<ProjErr> {
    Transport(DeadReason),
    UnknownChannel,
    Conflict {
        expected_digest: String,
        actual_digest: String,
    },
    ProjectionFailed(ProjErr),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CheckEntry<Payload, ProjErr> {
    pub kind: CheckEntryKind<ProjErr>,
    pub track_id: TrackId,
    pub patch: EditPatch<Payload>,
    pub channel: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Verdict<Payload, ProjErr, Node, Port, Val> {
    Passed {
        interventions: Bindings<Node, Port, Val>,
        survivors: Vec<EditPatch<Payload>>,
    },
    Failed(Vec<CheckEntry<Payload, ProjErr>>),
}

pub type Resolved<Payload> = Vec<(EditPatch<Payload>, Payload)>;
pub type ResolveAllResult<Payload, ProjErr> =
    (Resolved<Payload>, Vec<CheckEntry<Payload, ProjErr>>);

pub fn resolve_digest<Base, Payload, F>(
    digest: &F,
    patch: &EditPatch<Payload>,
    fresh_base: &Base,
) -> DigestCheckResult<Payload>
where
    Payload: Clone,
    F: Fn(&Base) -> String,
{
    let actual = digest(fresh_base);
    if actual == patch.base_digest {
        DigestCheckResult::Ok(patch.payload.clone())
    } else {
        DigestCheckResult::Conflict {
            expected_digest: patch.base_digest.clone(),
            actual_digest: actual,
        }
    }
}

pub fn mk_transport_entry<Payload: Clone, ProjErr>(
    patch: &EditPatch<Payload>,
    reason: DeadReason,
) -> CheckEntry<Payload, ProjErr> {
    CheckEntry {
        kind: CheckEntryKind::Transport(reason),
        track_id: patch.track_id.clone(),
        patch: patch.clone(),
        channel: patch.channel.clone(),
    }
}

fn projection_entry<Payload: Clone, ProjErr>(
    patch: &EditPatch<Payload>,
    kind: CheckEntryKind<ProjErr>,
) -> CheckEntry<Payload, ProjErr> {
    CheckEntry {
        kind,
        track_id: patch.track_id.clone(),
        patch: patch.clone(),
        channel: patch.channel.clone(),
    }
}

pub fn resolve_one<'a, Ctx, Payload, Base, ProjErr, Node, Port, Val, F>(
    digest: &F,
    ctx: &Ctx,
    patch: &EditPatch<Payload>,
    spec: &ChannelSpec<'a, Ctx, Payload, Base, ProjErr, Node, Port, Val>,
) -> Result<Payload, Box<CheckEntry<Payload, ProjErr>>>
where
    Payload: Clone,
    F: Fn(&Base) -> String,
{
    match spec.resolve_stage {
        ResolveStage::Probe => Ok(patch.payload.clone()),
        ResolveStage::Static => match (spec.projection)(ctx, patch) {
            Err(error) => Err(Box::new(projection_entry(
                patch,
                CheckEntryKind::ProjectionFailed(error),
            ))),
            Ok(fresh_base) => match resolve_digest(digest, patch, &fresh_base) {
                DigestCheckResult::Ok(payload) => Ok(payload),
                DigestCheckResult::Conflict {
                    expected_digest,
                    actual_digest,
                } => Err(Box::new(projection_entry(
                    patch,
                    CheckEntryKind::Conflict {
                        expected_digest,
                        actual_digest,
                    },
                ))),
            },
        },
    }
}

pub fn resolve_patch<'a, Ctx, Payload, Base, ProjErr, Node, Port, Val, F>(
    digest: &F,
    ctx: &Ctx,
    channels: &ChannelRegistry<'a, Ctx, Payload, Base, ProjErr, Node, Port, Val>,
    patch: &EditPatch<Payload>,
) -> Result<Payload, Box<CheckEntry<Payload, ProjErr>>>
where
    Payload: Clone,
    F: Fn(&Base) -> String,
{
    let Some(spec) = lookup_assoc(channels, &patch.channel) else {
        return Err(Box::new(projection_entry(
            patch,
            CheckEntryKind::UnknownChannel,
        )));
    };
    resolve_one(digest, ctx, patch, spec)
}

pub fn resolve_all<'a, Ctx, Payload, Base, ProjErr, Node, Port, Val, F>(
    digest: &F,
    ctx: &Ctx,
    channels: &ChannelRegistry<'a, Ctx, Payload, Base, ProjErr, Node, Port, Val>,
    patches: &[EditPatch<Payload>],
) -> ResolveAllResult<Payload, ProjErr>
where
    Payload: Clone,
    F: Fn(&Base) -> String,
{
    let mut resolved = Vec::new();
    let mut entries = Vec::new();
    for patch in patches {
        match resolve_patch(digest, ctx, channels, patch) {
            Ok(payload) => resolved.push((patch.clone(), payload)),
            Err(entry) => entries.push(*entry),
        }
    }
    (resolved, entries)
}

pub fn put_bindings<Node, Port, Val>(
    acc: &Bindings<Node, Port, Val>,
    bindings: &Bindings<Node, Port, Val>,
) -> Bindings<Node, Port, Val>
where
    Node: Clone + Eq,
    Port: Clone + Eq,
    Val: Clone,
{
    let mut result = acc.clone();
    for (port_ref, value) in bindings {
        result = put_assoc(&result, port_ref.clone(), value.clone());
    }
    result
}

pub fn fold_channel<'a, Ctx, Payload, Base, ProjErr, Node, Port, Val>(
    channels: &ChannelRegistry<'a, Ctx, Payload, Base, ProjErr, Node, Port, Val>,
    acc: &Bindings<Node, Port, Val>,
    entry: &(EditPatch<Payload>, Payload),
) -> Bindings<Node, Port, Val>
where
    Node: Clone + Eq,
    Port: Clone + Eq,
    Val: Clone,
{
    let Some(spec) = lookup_assoc(channels, &entry.0.channel) else {
        return acc.clone();
    };
    put_bindings(acc, &(spec.target)(&entry.0, &entry.1))
}

pub fn fold_resolved<'a, Ctx, Payload, Base, ProjErr, Node, Port, Val>(
    channels: &ChannelRegistry<'a, Ctx, Payload, Base, ProjErr, Node, Port, Val>,
    resolved: &Resolved<Payload>,
) -> Bindings<Node, Port, Val>
where
    Node: Clone + Eq,
    Port: Clone + Eq,
    Val: Clone,
{
    let mut result = Vec::new();
    for entry in resolved {
        result = fold_channel(channels, &result, entry);
    }
    result
}

pub fn run_check_with<'a, Ctx, Payload, Base, ProjErr, Node, Port, Val, T, D>(
    transport: T,
    digest: D,
    ctx: &Ctx,
    channels: &ChannelRegistry<'a, Ctx, Payload, Base, ProjErr, Node, Port, Val>,
) -> Verdict<Payload, ProjErr, Node, Port, Val>
where
    Payload: Clone,
    Node: Clone + Eq,
    Port: Clone + Eq,
    Val: Clone,
    T: FnOnce(&Ctx) -> (Vec<EditPatch<Payload>>, Vec<CheckEntry<Payload, ProjErr>>),
    D: Fn(&Base) -> String,
{
    let (survivors, transport_entries) = transport(ctx);
    let (resolved, resolve_entries) = resolve_all(&digest, ctx, channels, &survivors);
    let mut entries = transport_entries;
    entries.extend(resolve_entries);
    if entries.is_empty() {
        Verdict::Passed {
            interventions: fold_resolved(channels, &resolved),
            survivors,
        }
    } else {
        Verdict::Failed(entries)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::temporal::anchor::{Anchor, Ordinal};

    fn patch(id: &str, channel: &str, digest: &str, payload: &str) -> EditPatch<String> {
        EditPatch {
            id: Some(id.to_owned()),
            track_id: "track".to_owned(),
            anchor: Anchor::Ordinal(Ordinal {
                refs: vec!["note".to_owned()],
                adjacent: false,
                at_version: 0,
            }),
            channel: channel.to_owned(),
            base_digest: digest.to_owned(),
            anchor_version: 1,
            payload: payload.to_owned(),
        }
    }

    fn port(name: &str) -> PortRef<String, String> {
        PortRef {
            node: "node".to_owned(),
            port: name.to_owned(),
        }
    }

    #[test]
    fn probe_skips_projection_and_digest() {
        let projection_calls = Cell::new(0);
        let digest_calls = Cell::new(0);
        let channels = vec![(
            "probe".to_owned(),
            ChannelSpec {
                resolve_stage: ResolveStage::Probe,
                projection: Box::new(|_, _| {
                    projection_calls.set(projection_calls.get() + 1);
                    Ok::<String, String>("unreachable".to_owned())
                }),
                target: Box::new(|_, payload: &String| vec![(port("probe"), payload.clone())]),
            },
        )];
        let patch = patch("p", "probe", "opaque", "payload");
        let verdict = run_check_with(
            |_| (vec![patch.clone()], Vec::new()),
            |base: &String| {
                digest_calls.set(digest_calls.get() + 1);
                base.clone()
            },
            &(),
            &channels,
        );
        assert_eq!(projection_calls.get(), 0);
        assert_eq!(digest_calls.get(), 0);
        assert_eq!(
            verdict,
            Verdict::Passed {
                interventions: vec![(port("probe"), "payload".to_owned())],
                survivors: vec![patch],
            }
        );
    }

    #[test]
    fn failures_keep_stage_order_and_veto_all_targets() {
        let target_calls = Cell::new(0);
        let transport_dead = patch("dead", "static", "base", "dead");
        let conflict = patch("conflict", "static", "old", "conflict");
        let unknown = patch("unknown", "missing", "base", "unknown");
        let broken = patch("broken", "broken", "base", "broken");
        let valid = patch("valid", "static", "base", "valid");
        let channels = vec![
            (
                "static".to_owned(),
                ChannelSpec {
                    resolve_stage: ResolveStage::Static,
                    projection: Box::new(|ctx: &String, _| Ok(ctx.clone())),
                    target: Box::new(|_, payload: &String| {
                        target_calls.set(target_calls.get() + 1);
                        vec![(port("static"), payload.clone())]
                    }),
                },
            ),
            (
                "broken".to_owned(),
                ChannelSpec {
                    resolve_stage: ResolveStage::Static,
                    projection: Box::new(|_, _| Err("boom".to_owned())),
                    target: Box::new(|_, _| Vec::new()),
                },
            ),
        ];
        let verdict = run_check_with(
            |_| {
                (
                    vec![conflict, unknown, broken, valid],
                    vec![mk_transport_entry(
                        &transport_dead,
                        DeadReason::Discarded("test".to_owned()),
                    )],
                )
            },
            |base: &String| base.clone(),
            &"base".to_owned(),
            &channels,
        );
        let Verdict::Failed(entries) = verdict else {
            panic!("mixed failures must fail the whole check");
        };
        assert_eq!(
            entries
                .iter()
                .map(|entry| entry.patch.id.as_deref())
                .collect::<Vec<_>>(),
            [
                Some("dead"),
                Some("conflict"),
                Some("unknown"),
                Some("broken")
            ]
        );
        assert!(matches!(
            entries[0].kind,
            CheckEntryKind::Transport(DeadReason::Discarded(_))
        ));
        assert!(matches!(entries[1].kind, CheckEntryKind::Conflict { .. }));
        assert!(matches!(entries[2].kind, CheckEntryKind::UnknownChannel));
        assert!(matches!(
            entries[3].kind,
            CheckEntryKind::ProjectionFailed(_)
        ));
        assert_eq!(target_calls.get(), 0);
    }

    #[test]
    fn binding_overwrite_preserves_first_key_position() {
        let acc = vec![(port("a"), 1), (port("b"), 2)];
        let bindings = vec![(port("a"), 3), (port("c"), 4)];
        assert_eq!(
            put_bindings(&acc, &bindings),
            vec![(port("a"), 3), (port("b"), 2), (port("c"), 4)]
        );
    }
}
