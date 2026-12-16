//! 多轨编辑聚合根、原子批次、Patch 生命周期与 tempo 快照。

use num_traits::Zero;

use super::{
    track::{
        DeadReason, EditPatch, PatchId, SideChanges, Track, TrackError, TrackId, TrackKind,
        latest_at, metric_anchors, put_assoc, remove_assoc, unique_keys,
    },
    warp_provider::{
        CoordDomain, FrameContext, TempoPair, TempoStep, WarpConstructionError, for_coord,
        tempo_shift,
    },
};
use crate::temporal::{
    anchor::{Anchor, Metric},
    coord::Coord,
    op::Op,
    space::{Space, SpaceError, Version},
    warp::{Coverage, Warp},
};

pub type TimeSig = (u64, u64);
pub type TimeSigEvent = (u64, TimeSig);
pub type TrackBatch<V, Payload> = (TrackId, Vec<Op<String>>, SideChanges<V, Payload>);

pub const GLOBAL_PREFIX: &str = "global:";
pub const TEMPO_GLOBAL_ID: &str = "global:tempo";

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WorkspaceError {
    InvalidTpqn(u64),
    InvalidFrameRate(Coord),
    InvalidTimeSigs,
    GlobalIdReserved(TrackId),
    TrackIdTaken(TrackId),
    TrackIdRetired(TrackId),
    UnregisteredTrackId(TrackId),
    TempoTrackInTracks(TrackId),
    InvalidGlobalTrack(TrackId, TrackId),
    InvalidTempoTrack(TrackKind),
    DuplicateTrackKey(TrackId),
    GlobalTrackImmutable(TrackId),
    UnknownTrack(TrackId),
    EmptyBatches,
    VersionConflict(Version, Version),
    SpaceError(TrackId, SpaceError<String>),
    TrackInvalid(TrackId, TrackError),
    MissingFrameRate,
    AnchorCoordMismatch(CoordDomain, CoordDomain),
    DuplicatePatchDiscard,
    UnknownPatch(TrackId, PatchId),
    AmbiguousPatch(TrackId, PatchId),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Workspace<V, Meta, Extras, Payload> {
    pub id: String,
    pub edit_version: Version,
    pub tracks: Vec<(TrackId, Track<V, Meta, Extras, Payload>)>,
    pub globals: Vec<(TrackId, Track<V, Meta, Extras, Payload>)>,
    pub seen_track_ids: Vec<TrackId>,
    pub next_patch_seq: u64,
    pub tempo_steps_by_edit_version: Vec<(Version, Vec<TempoStep>)>,
    pub tpqn: u64,
    pub frame_rate: Option<Coord>,
    pub time_sigs: Vec<TimeSigEvent>,
}

pub fn is_global_id(track_id: &str) -> bool {
    track_id.starts_with(GLOBAL_PREFIX)
}

pub fn default_patch_id_minter(seq: u64, idx: u64) -> PatchId {
    format!("Patch_{seq}_{idx}")
}

pub fn default_tempo_track<V, Meta, Extras, Payload>(
    metadata: Meta,
    extras: Extras,
) -> Track<V, Meta, Extras, Payload> {
    Track {
        id: TEMPO_GLOBAL_ID.to_owned(),
        kind: TrackKind::Tempo,
        name: None,
        metadata,
        extras,
        space: Space {
            ids: Vec::new(),
            version: 0,
            log: Vec::new(),
            base_version: 0,
            seen: Vec::new(),
        },
        spans_by_version: Vec::new(),
        version_clock: Vec::new(),
        elements_by_id: Vec::new(),
        patches: Vec::new(),
        dead_patches: Vec::new(),
        seen_patch_ids: Vec::new(),
    }
}

fn valid_time_sig(sig: TimeSig) -> bool {
    sig.0 > 0 && sig.1 > 0
}

pub fn valid_time_sigs(events: &[TimeSigEvent]) -> bool {
    let Some(((first_bar, first_sig), rest)) = events.split_first() else {
        return false;
    };
    *first_bar == 1
        && valid_time_sig(*first_sig)
        && rest
            .iter()
            .all(|(bar, sig)| *bar >= 1 && valid_time_sig(*sig))
        && events.windows(2).all(|pair| pair[0].0 < pair[1].0)
}

impl<V, Meta, Extras, Payload> Workspace<V, Meta, Extras, Payload> {
    pub fn empty(
        id: String,
        metadata: Meta,
        extras: Extras,
        tpqn: u64,
        frame_rate: Option<Coord>,
    ) -> Self {
        let tempo = default_tempo_track(metadata, extras);
        Self {
            id,
            edit_version: 0,
            tracks: Vec::new(),
            globals: vec![(TEMPO_GLOBAL_ID.to_owned(), tempo)],
            seen_track_ids: vec![TEMPO_GLOBAL_ID.to_owned()],
            next_patch_seq: 0,
            tempo_steps_by_edit_version: vec![(0, Vec::new())],
            tpqn,
            frame_rate,
            time_sigs: vec![(1, (4, 4))],
        }
    }

    pub fn fetch_track(
        &self,
        track_id: &str,
    ) -> Result<&Track<V, Meta, Extras, Payload>, WorkspaceError> {
        let table = if is_global_id(track_id) {
            &self.globals
        } else {
            &self.tracks
        };
        table
            .iter()
            .find(|(id, _)| id == track_id)
            .map(|(_, track)| track)
            .ok_or_else(|| WorkspaceError::UnknownTrack(track_id.to_owned()))
    }

    pub fn all_tracks(&self) -> Vec<(TrackId, Track<V, Meta, Extras, Payload>)>
    where
        V: Clone,
        Meta: Clone,
        Extras: Clone,
        Payload: Clone,
    {
        self.globals.iter().chain(&self.tracks).cloned().collect()
    }
}

impl<V: Clone, Meta: Clone, Extras: Clone, Payload: Clone> Workspace<V, Meta, Extras, Payload> {
    pub fn put_track(&self, track: Track<V, Meta, Extras, Payload>) -> Self {
        let mut result = self.clone();
        if is_global_id(&track.id) {
            result.globals = put_assoc(&self.globals, track.id.clone(), track);
        } else {
            result.tracks = put_assoc(&self.tracks, track.id.clone(), track);
        }
        result
    }

    pub fn validate(&self) -> Result<(), WorkspaceError> {
        if self.tpqn == 0 {
            return Err(WorkspaceError::InvalidTpqn(self.tpqn));
        }
        if let Some(rate) = &self.frame_rate
            && rate <= &Coord::zero()
        {
            return Err(WorkspaceError::InvalidFrameRate(rate.clone()));
        }
        if !valid_time_sigs(&self.time_sigs) {
            return Err(WorkspaceError::InvalidTimeSigs);
        }
        let global_keys = self
            .globals
            .iter()
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        if !unique_keys(&global_keys) {
            return Err(WorkspaceError::DuplicateTrackKey("globals".to_owned()));
        }
        let track_keys = self
            .tracks
            .iter()
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        if !unique_keys(&track_keys) {
            return Err(WorkspaceError::DuplicateTrackKey("tracks".to_owned()));
        }
        if let Some(id) = self
            .seen_track_ids
            .iter()
            .enumerate()
            .find_map(|(index, id)| {
                self.seen_track_ids[index + 1..]
                    .contains(id)
                    .then_some(id.clone())
            })
        {
            return Err(WorkspaceError::DuplicateTrackKey(id));
        }
        for (track_id, _) in self.globals.iter().chain(&self.tracks) {
            if !self.seen_track_ids.contains(track_id) {
                return Err(WorkspaceError::UnregisteredTrackId(track_id.clone()));
            }
        }
        for (key, track) in &self.globals {
            if !is_global_id(key) || key != &track.id {
                return Err(WorkspaceError::InvalidGlobalTrack(
                    key.clone(),
                    track.id.clone(),
                ));
            }
        }
        for (key, track) in &self.tracks {
            if is_global_id(key) {
                return Err(WorkspaceError::GlobalIdReserved(key.clone()));
            }
            if key != &track.id {
                return Err(WorkspaceError::InvalidGlobalTrack(
                    key.clone(),
                    track.id.clone(),
                ));
            }
            if track.kind.supports_tempo_derive() {
                return Err(WorkspaceError::TempoTrackInTracks(key.clone()));
            }
        }
        if let Some((_, tempo)) = self.globals.iter().find(|(id, _)| id == TEMPO_GLOBAL_ID)
            && !tempo.kind.supports_tempo_derive()
        {
            return Err(WorkspaceError::InvalidTempoTrack(tempo.kind));
        }
        for (track_id, track) in self.globals.iter().chain(&self.tracks) {
            track
                .validate_full_state()
                .map_err(|error| WorkspaceError::TrackInvalid(track_id.clone(), error))?;
        }
        Ok(())
    }

    pub fn check_anchor_domain(
        &self,
        patch: &EditPatch<Payload>,
        track: &Track<V, Meta, Extras, Payload>,
    ) -> Result<(), WorkspaceError> {
        let Anchor::Metric(metric) = &patch.anchor else {
            return Ok(());
        };
        let domain = track.kind.coord_domain();
        if metric.coord == domain {
            Ok(())
        } else if metric.coord == CoordDomain::Frame && domain == CoordDomain::Tick {
            if self.frame_rate.is_some() {
                Ok(())
            } else {
                Err(WorkspaceError::MissingFrameRate)
            }
        } else {
            Err(WorkspaceError::AnchorCoordMismatch(metric.coord, domain))
        }
    }

    pub fn validate_patch_domains(
        &self,
        track: &Track<V, Meta, Extras, Payload>,
        patches: &[EditPatch<Payload>],
    ) -> Result<(), WorkspaceError> {
        for patch in patches {
            self.check_anchor_domain(patch, track)?;
        }
        Ok(())
    }

    pub fn add_track(
        &self,
        track: Track<V, Meta, Extras, Payload>,
    ) -> Result<Self, WorkspaceError> {
        if is_global_id(&track.id) {
            return Err(WorkspaceError::GlobalIdReserved(track.id));
        }
        if self.tracks.iter().any(|(id, _)| id == &track.id) {
            return Err(WorkspaceError::TrackIdTaken(track.id));
        }
        if self.seen_track_ids.contains(&track.id) {
            return Err(WorkspaceError::TrackIdRetired(track.id));
        }
        if track.kind.supports_tempo_derive() {
            return Err(WorkspaceError::TempoTrackInTracks(track.id));
        }
        track
            .validate_state()
            .and_then(|_| track.validate_identity_state())
            .map_err(|error| WorkspaceError::TrackInvalid(track.id.clone(), error))?;
        self.validate_patch_domains(&track, &track.patches)?;
        let mut result = self.put_track(track.clone());
        result.seen_track_ids.push(track.id);
        result.edit_version += 1;
        Ok(result)
    }

    pub fn remove_track(&self, track_id: &str) -> Result<Self, WorkspaceError> {
        if is_global_id(track_id) && self.globals.iter().any(|(id, _)| id == track_id) {
            return Err(WorkspaceError::GlobalTrackImmutable(track_id.to_owned()));
        }
        if !self.tracks.iter().any(|(id, _)| id == track_id) {
            return Err(WorkspaceError::UnknownTrack(track_id.to_owned()));
        }
        let mut result = self.clone();
        result.tracks = remove_assoc(&self.tracks, &track_id.to_owned());
        result.edit_version += 1;
        Ok(result)
    }

    pub fn rename_track(
        &self,
        track_id: &str,
        name: Option<String>,
    ) -> Result<Self, WorkspaceError> {
        let mut track = self.fetch_track(track_id)?.clone();
        track.name = name;
        Ok(self.put_track(track))
    }

    pub fn put_track_metadata(
        &self,
        track_id: &str,
        metadata: Meta,
    ) -> Result<Self, WorkspaceError> {
        let mut track = self.fetch_track(track_id)?.clone();
        track.metadata = metadata;
        track
            .validate_state()
            .map_err(|error| WorkspaceError::TrackInvalid(track_id.to_owned(), error))?;
        Ok(self.put_track(track))
    }

    pub fn put_track_extras(&self, track_id: &str, extras: Extras) -> Result<Self, WorkspaceError> {
        let mut track = self.fetch_track(track_id)?.clone();
        track.extras = extras;
        track
            .validate_state()
            .map_err(|error| WorkspaceError::TrackInvalid(track_id.to_owned(), error))?;
        let mut result = self.clone();
        result.edit_version += 1;
        Ok(result.put_track(track))
    }

    pub fn set_time_sigs(&self, events: Vec<TimeSigEvent>) -> Result<Self, WorkspaceError> {
        if !valid_time_sigs(&events) {
            return Err(WorkspaceError::InvalidTimeSigs);
        }
        let mut result = self.clone();
        result.time_sigs = events;
        Ok(result)
    }

    pub fn truncate_track(
        &self,
        track_id: &str,
        oldest_live_version: Version,
    ) -> Result<Self, WorkspaceError> {
        let track = self.fetch_track(track_id)?.truncate(oldest_live_version);
        Ok(self.put_track(track))
    }

    pub fn attach_patch<F>(
        &self,
        minter: F,
        seq: u64,
        idx: u64,
        patch: &EditPatch<Payload>,
    ) -> Result<(Self, EditPatch<Payload>), WorkspaceError>
    where
        F: Fn(u64, u64) -> PatchId,
    {
        let track = self.fetch_track(&patch.track_id)?.clone();
        self.check_anchor_domain(patch, &track)?;
        let mut patch = patch.clone();
        if patch.id.is_none() {
            patch.id = Some(minter(seq, idx));
        }
        let mut reserved = track
            .reserve_patches(std::slice::from_ref(&patch))
            .map_err(|error| WorkspaceError::TrackInvalid(track.id.clone(), error))?;
        reserved.patches.push(patch.clone());
        let mut result = self.put_track(reserved);
        result.next_patch_seq += 1;
        Ok((result, patch))
    }

    pub fn attach_patches<F>(
        &self,
        minter: F,
        patches: &[EditPatch<Payload>],
    ) -> Result<(Self, Vec<EditPatch<Payload>>), WorkspaceError>
    where
        F: Fn(u64, u64) -> PatchId,
    {
        let mut result = self.clone();
        let mut minted = Vec::with_capacity(patches.len());
        for (index, patch) in patches.iter().enumerate() {
            let (next, patch) =
                result.attach_patch(&minter, result.next_patch_seq, index as u64, patch)?;
            result = next;
            minted.push(patch);
        }
        Ok((result, minted))
    }

    pub fn discard_patches(
        &self,
        entries: &[(TrackId, PatchId, String)],
    ) -> Result<Self, WorkspaceError> {
        let refs = entries
            .iter()
            .map(|(track_id, patch_id, _)| (track_id.clone(), patch_id.clone()))
            .collect::<Vec<_>>();
        if !unique_keys(&refs) {
            return Err(WorkspaceError::DuplicatePatchDiscard);
        }
        for (track_id, patch_id) in &refs {
            let track = self.fetch_track(track_id)?;
            let count = track
                .patches
                .iter()
                .filter(|patch| patch.id.as_ref() == Some(patch_id))
                .count();
            match count {
                0 => {
                    return Err(WorkspaceError::UnknownPatch(
                        track_id.clone(),
                        patch_id.clone(),
                    ));
                }
                1 => {}
                _ => {
                    return Err(WorkspaceError::AmbiguousPatch(
                        track_id.clone(),
                        patch_id.clone(),
                    ));
                }
            }
        }
        let mut result = self.clone();
        for (track_id, patch_id, reason) in entries {
            let Ok(mut track) = result.fetch_track(track_id).cloned() else {
                continue;
            };
            let mut discarded = Vec::new();
            track.patches.retain(|patch| {
                if patch.id.as_ref() == Some(patch_id) {
                    discarded.push((patch.clone(), DeadReason::Discarded(reason.clone())));
                    false
                } else {
                    true
                }
            });
            track.dead_patches.extend(discarded);
            result = result.put_track(track);
        }
        Ok(result)
    }

    pub fn take_dead_patches(&self) -> (Vec<(EditPatch<Payload>, DeadReason)>, Self) {
        let tracks = self.all_tracks();
        let dead = tracks
            .iter()
            .flat_map(|(_, track)| track.dead_patches.clone())
            .collect();
        let mut result = self.clone();
        for (_, mut track) in tracks {
            track.dead_patches.clear();
            result = result.put_track(track);
        }
        (dead, result)
    }

    pub fn current_tempo_steps(&self) -> Vec<TempoStep> {
        self.globals
            .iter()
            .find(|(id, _)| id == TEMPO_GLOBAL_ID)
            .map_or_else(Vec::new, |(_, track)| track.current_tempo_steps())
    }

    pub fn tempo_steps_at(&self, edit_version: Version) -> Option<Vec<TempoStep>> {
        let (_, steps) = latest_at(&self.tempo_steps_by_edit_version, edit_version)?;
        if steps.is_empty() {
            None
        } else {
            Some(steps.clone())
        }
    }

    fn record_tempo_snapshot(
        &self,
        new_version: Version,
        batches: &[TrackBatch<V, Payload>],
    ) -> Self {
        if !batches.iter().any(|(id, _, _)| id == TEMPO_GLOBAL_ID) {
            return self.clone();
        }
        let mut result = self.clone();
        result.tempo_steps_by_edit_version = put_assoc(
            &self.tempo_steps_by_edit_version,
            new_version,
            self.current_tempo_steps(),
        );
        result
    }

    pub(crate) fn warp_context<'a>(
        &'a self,
        track: &'a Track<V, Meta, Extras, Payload>,
    ) -> Option<FrameContext<impl Fn(Version) -> Option<TempoPair> + 'a>> {
        let frame_rate = self.frame_rate.clone()?;
        Some(FrameContext {
            tempo_pair_at: move |version| {
                let edit_version = track.edit_version_at(version)?;
                if edit_version == 0 {
                    return None;
                }
                Some((
                    self.tempo_steps_at(edit_version - 1)?,
                    self.tempo_steps_at(edit_version)?,
                ))
            },
            frame_rate,
            tpqn: self.tpqn,
        })
    }

    fn transport_track_patches(&self, track_id: &str, patches_add: &[EditPatch<Payload>]) -> Self {
        let Ok(track) = self.fetch_track(track_id).cloned() else {
            return self.clone();
        };
        let anchors = metric_anchors(&track.patches);
        let (survivors, dead) = if let Some(context) = self.warp_context(&track) {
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
        let mut updated = track;
        updated.patches = survivors;
        updated.patches.extend_from_slice(patches_add);
        updated.dead_patches.extend(dead);
        self.put_track(updated)
    }

    fn collect_touched_patches(
        batches: &[TrackBatch<V, Payload>],
    ) -> Vec<(TrackId, Vec<EditPatch<Payload>>)> {
        let Some(((track_id, _, changes), rest)) = batches.split_first() else {
            return Vec::new();
        };
        let tail = Self::collect_touched_patches(rest);
        if let Some((_, existing)) = tail.iter().find(|(id, _)| id == track_id) {
            let mut patches = changes.patches_add.clone();
            patches.extend(existing.clone());
            put_assoc(&tail, track_id.clone(), patches)
        } else {
            let mut result = vec![(track_id.clone(), changes.patches_add.clone())];
            result.extend(tail);
            result
        }
    }

    fn transport_touched_tracks(&self, batches: &[TrackBatch<V, Payload>]) -> Self {
        let mut result = self.clone();
        for (track_id, patches) in Self::collect_touched_patches(batches) {
            result = result.transport_track_patches(&track_id, &patches);
        }
        result
    }

    fn echo_anchor(
        warp: &Warp,
        patch: &EditPatch<Payload>,
    ) -> Result<EditPatch<Payload>, DeadReason> {
        let Anchor::Metric(metric) = &patch.anchor else {
            return Ok(patch.clone());
        };
        if metric.coord != CoordDomain::Frame {
            return Ok(patch.clone());
        }
        match warp.map_interval(&metric.start, &metric.stop) {
            Ok(Coverage::Ok((start, stop))) => {
                let mut result = patch.clone();
                result.anchor = Anchor::Metric(Metric {
                    start,
                    stop,
                    ..metric.clone()
                });
                Ok(result)
            }
            Ok(result) => Err(DeadReason::EchoMapResult(Box::new(result))),
            Err(_) => Err(DeadReason::EchoMapResult(Box::new(Coverage::Undefined))),
        }
    }

    fn apply_echo(&self, track: &Track<V, Meta, Extras, Payload>, warp: &Warp) -> Self {
        let mut survivors = Vec::new();
        let mut dead = Vec::new();
        for patch in &track.patches {
            match Self::echo_anchor(warp, patch) {
                Ok(patch) => survivors.push(patch),
                Err(reason) => dead.push((patch.clone(), reason)),
            }
        }
        let mut updated = track.clone();
        updated.patches = survivors;
        updated.dead_patches.extend(dead);
        self.put_track(updated)
    }

    fn kill_frame_anchors(
        &self,
        track: &Track<V, Meta, Extras, Payload>,
        reason: WarpConstructionError,
    ) -> Self {
        let mut survivors = Vec::new();
        let mut dead = Vec::new();
        for patch in &track.patches {
            let is_frame = matches!(
                &patch.anchor,
                Anchor::Metric(metric) if metric.coord == CoordDomain::Frame
            );
            if is_frame {
                dead.push((patch.clone(), DeadReason::EchoWarpFailed(reason.clone())));
            } else {
                survivors.push(patch.clone());
            }
        }
        let mut updated = track.clone();
        updated.patches = survivors;
        updated.dead_patches.extend(dead);
        self.put_track(updated)
    }

    fn echo_track(
        &self,
        track: &Track<V, Meta, Extras, Payload>,
        steps_old: Option<&[TempoStep]>,
        steps_new: Option<&[TempoStep]>,
    ) -> Self {
        let Some(frame_rate) = &self.frame_rate else {
            return self.kill_frame_anchors(track, WarpConstructionError::InvalidFrameRate);
        };
        let anchors = metric_anchors(&track.patches);
        match tempo_shift(steps_old, steps_new, frame_rate, self.tpqn, &anchors) {
            Ok(warp) => self.apply_echo(track, &warp),
            Err(error) => self.kill_frame_anchors(track, error),
        }
    }

    fn maybe_echo_track(
        &self,
        track_id: &str,
        track: &Track<V, Meta, Extras, Payload>,
        steps_old: Option<&[TempoStep]>,
        steps_new: Option<&[TempoStep]>,
        touched: &[TrackId],
    ) -> Self {
        let has_frame_anchor = track.patches.iter().any(|patch| {
            matches!(
                &patch.anchor,
                Anchor::Metric(metric) if metric.coord == CoordDomain::Frame
            )
        });
        if touched.iter().any(|id| id == track_id)
            || track.kind.coord_domain() != CoordDomain::Tick
            || !has_frame_anchor
        {
            self.clone()
        } else {
            self.echo_track(track, steps_old, steps_new)
        }
    }

    fn echo_tempo_transport(&self, batches: &[TrackBatch<V, Payload>]) -> Self {
        let touched = batches
            .iter()
            .map(|(track_id, _, _)| track_id.clone())
            .collect::<Vec<_>>();
        if !touched.iter().any(|id| id == TEMPO_GLOBAL_ID) {
            return self.clone();
        }
        let steps_old = self.tempo_steps_at(self.edit_version.saturating_sub(1));
        let steps_new = self.tempo_steps_at(self.edit_version);
        let tracks = self.all_tracks();
        let mut result = self.clone();
        for (track_id, track) in &tracks {
            result = result.maybe_echo_track(
                track_id,
                track,
                steps_old.as_deref(),
                steps_new.as_deref(),
                &touched,
            );
        }
        result
    }

    fn apply_track_batches(
        &self,
        batches: &[TrackBatch<V, Payload>],
        new_version: Version,
    ) -> Result<Self, WorkspaceError> {
        let mut result = self.clone();
        for (track_id, ops, changes) in batches {
            let track = result.fetch_track(track_id)?.clone();
            let space = track
                .space
                .apply_batch(ops)
                .map_err(|error| WorkspaceError::SpaceError(track_id.clone(), error))?;
            let space_version = space.version;
            let version_clock = track.record_clock(space_version, new_version);
            let synced = Track {
                space,
                version_clock,
                ..track
            }
            .sync(space_version, changes);
            result.validate_patch_domains(&synced, &changes.patches_add)?;
            let reserved = synced
                .reserve_patches(&changes.patches_add)
                .map_err(|error| WorkspaceError::TrackInvalid(track_id.clone(), error))?;
            result = result.put_track(reserved);
        }
        Ok(result)
    }

    fn validate_touched_tracks(
        &self,
        batches: &[TrackBatch<V, Payload>],
    ) -> Result<(), WorkspaceError> {
        for (track_id, _, _) in batches {
            self.fetch_track(track_id)?
                .validate_state()
                .map_err(|error| WorkspaceError::TrackInvalid(track_id.clone(), error))?;
        }
        Ok(())
    }

    pub fn apply_batches(
        &self,
        expected_version: Version,
        batches: &[TrackBatch<V, Payload>],
    ) -> Result<Self, WorkspaceError> {
        if batches.is_empty() {
            return Err(WorkspaceError::EmptyBatches);
        }
        if self.edit_version != expected_version {
            return Err(WorkspaceError::VersionConflict(
                expected_version,
                self.edit_version,
            ));
        }
        let new_version = self.edit_version + 1;
        let mut result = self.apply_track_batches(batches, new_version)?;
        result.validate_touched_tracks(batches)?;
        result.edit_version = new_version;
        result = result.record_tempo_snapshot(new_version, batches);
        result = result.transport_touched_tracks(batches);
        Ok(result.echo_tempo_transport(batches))
    }

    pub fn apply_batch(
        &self,
        track_id: &str,
        expected_version: Version,
        ops: &[Op<String>],
        changes: &SideChanges<V, Payload>,
    ) -> Result<Self, WorkspaceError> {
        self.apply_batches(
            expected_version,
            &[(track_id.to_owned(), ops.to_vec(), changes.clone())],
        )
    }
}
