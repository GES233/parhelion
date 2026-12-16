//! Workspace 全量 Patch 运输与两阶段 Resolve 检查。

use super::{
    check_engine::{ChannelRegistry, CheckEntry, Verdict, mk_transport_entry, run_check_with},
    track::{EditPatch, Track, metric_anchors},
    warp_provider::{FrameContext, TempoPair, for_coord},
    workspace::Workspace,
};
use crate::temporal::space::Version;

pub fn total_patches<V, Meta, Extras, Payload>(
    workspace: &Workspace<V, Meta, Extras, Payload>,
) -> usize {
    workspace
        .globals
        .iter()
        .chain(&workspace.tracks)
        .map(|(_, track)| track.patches.len())
        .sum()
}

pub fn transport_track<V, Meta, Extras, Payload, ProjErr>(
    workspace: &Workspace<V, Meta, Extras, Payload>,
    track: &Track<V, Meta, Extras, Payload>,
) -> (Vec<EditPatch<Payload>>, Vec<CheckEntry<Payload, ProjErr>>)
where
    V: Clone,
    Meta: Clone,
    Extras: Clone,
    Payload: Clone,
{
    if track.patches.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let anchors = metric_anchors(&track.patches);
    let (survivors, dead) = if let Some(context) = workspace.warp_context(track) {
        let mut provider = for_coord(
            track.kind.coord_domain(),
            &track.spans_by_version,
            &anchors,
            Some(&context),
        );
        track.transport_patches(Some(&mut provider))
    } else {
        let mut provider = for_coord(
            track.kind.coord_domain(),
            &track.spans_by_version,
            &anchors,
            None::<&FrameContext<fn(Version) -> Option<TempoPair>>>,
        );
        track.transport_patches(Some(&mut provider))
    };
    let entries = dead
        .into_iter()
        .map(|(patch, reason)| mk_transport_entry(&patch, reason))
        .collect();
    (survivors, entries)
}

pub fn transport_tracks<V, Meta, Extras, Payload, ProjErr>(
    workspace: &Workspace<V, Meta, Extras, Payload>,
    tracks: &[Track<V, Meta, Extras, Payload>],
) -> (Vec<EditPatch<Payload>>, Vec<CheckEntry<Payload, ProjErr>>)
where
    V: Clone,
    Meta: Clone,
    Extras: Clone,
    Payload: Clone,
{
    let mut survivors = Vec::new();
    let mut entries = Vec::new();
    for track in tracks {
        let (track_survivors, track_entries) = transport_track(workspace, track);
        survivors.extend(track_survivors);
        entries.extend(track_entries);
    }
    (survivors, entries)
}

pub fn transport_all<V, Meta, Extras, Payload, ProjErr>(
    workspace: &Workspace<V, Meta, Extras, Payload>,
) -> (Vec<EditPatch<Payload>>, Vec<CheckEntry<Payload, ProjErr>>)
where
    V: Clone,
    Meta: Clone,
    Extras: Clone,
    Payload: Clone,
{
    let tracks = workspace
        .all_tracks()
        .into_iter()
        .map(|(_, track)| track)
        .collect::<Vec<_>>();
    transport_tracks(workspace, &tracks)
}

pub fn run_check<'a, V, Meta, Extras, Payload, Base, ProjErr, Node, Port, Val, Ctx, D>(
    workspace: &Workspace<V, Meta, Extras, Payload>,
    digest: D,
    ctx: &Ctx,
    channels: &ChannelRegistry<'a, Ctx, Payload, Base, ProjErr, Node, Port, Val>,
) -> Verdict<Payload, ProjErr, Node, Port, Val>
where
    V: Clone,
    Meta: Clone,
    Extras: Clone,
    Payload: Clone,
    Node: Clone + Eq,
    Port: Clone + Eq,
    Val: Clone,
    D: Fn(&Base) -> String,
{
    run_check_with(|_| transport_all(workspace), digest, ctx, channels)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        editing::{track::TrackKind, workspace::Workspace},
        temporal::{
            anchor::{Anchor, Ordinal},
            space::Space,
        },
    };

    type TestTrack = Track<(), (), (), String>;
    type TestWorkspace = Workspace<(), (), (), String>;

    fn patch(id: &str, track_id: &str, reference: &str) -> EditPatch<String> {
        EditPatch {
            id: Some(id.to_owned()),
            track_id: track_id.to_owned(),
            anchor: Anchor::Ordinal(Ordinal {
                refs: vec![reference.to_owned()],
                adjacent: false,
                at_version: 0,
            }),
            channel: "probe".to_owned(),
            base_digest: "opaque".to_owned(),
            anchor_version: 1,
            payload: id.to_owned(),
        }
    }

    fn track(id: &str, patch_ids: &[&str]) -> TestTrack {
        let reference = format!("{id}-note");
        let mut track = TestTrack::new(id.to_owned(), TrackKind::Vocal, (), ());
        track.space = Space::new(vec![reference.clone()]).unwrap();
        track.patches = patch_ids
            .iter()
            .map(|id| patch(id, track.id.as_str(), &reference))
            .collect();
        track
    }

    #[test]
    fn transport_all_orders_globals_before_tracks() {
        let workspace = TestWorkspace::empty("ws".to_owned(), (), (), 480, None)
            .put_track(track("global:extra", &["g0", "g1"]))
            .put_track(track("vocal", &["v0", "v1"]));
        assert_eq!(total_patches(&workspace), 4);
        let (survivors, entries) = transport_all::<_, _, _, _, String>(&workspace);
        assert!(entries.is_empty());
        assert_eq!(
            survivors
                .iter()
                .map(|patch| patch.id.as_deref())
                .collect::<Vec<_>>(),
            [Some("g0"), Some("g1"), Some("v0"), Some("v1")]
        );
    }

    #[test]
    fn empty_track_transport_needs_no_warp_provider() {
        let workspace = TestWorkspace::empty("ws".to_owned(), (), (), 480, None);
        let track = TestTrack::new("audio".to_owned(), TrackKind::Audio, (), ());
        let (survivors, entries) = transport_track::<_, _, _, _, String>(&workspace, &track);
        assert!(survivors.is_empty());
        assert!(entries.is_empty());
    }
}
