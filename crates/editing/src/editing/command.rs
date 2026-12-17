//! 可记录的工作区写命令，以及与泛型 History 共用的精确重放入口。

use super::{
    track::{DeadReason, EditPatch, PatchId, Track, TrackId},
    workspace::{TimeSigEvent, TrackBatch, Workspace, WorkspaceError, default_patch_id_minter},
};
use crate::{history::History, temporal::space::Version};

pub type CommandResult<V, Meta, Extras, Payload> = Result<
    (
        Workspace<V, Meta, Extras, Payload>,
        Command<V, Meta, Extras, Payload>,
    ),
    WorkspaceError,
>;
pub type WorkspaceHistory<V, Meta, Extras, Payload> =
    History<Workspace<V, Meta, Extras, Payload>, Command<V, Meta, Extras, Payload>>;
pub type ReplayExecutor<V, Meta, Extras, Payload> =
    dyn Fn(
        &Workspace<V, Meta, Extras, Payload>,
        &Command<V, Meta, Extras, Payload>,
    ) -> CommandResult<V, Meta, Extras, Payload>;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Command<V, Meta, Extras, Payload> {
    Batch {
        batches: Vec<TrackBatch<V, Payload>>,
        label: String,
    },
    AttachPatches {
        patches: Vec<EditPatch<Payload>>,
        label: String,
    },
    DiscardPatches {
        entries: Vec<(TrackId, PatchId, String)>,
        label: String,
    },
    RepatchPatches {
        discards: Vec<(TrackId, PatchId, String)>,
        patches: Vec<EditPatch<Payload>>,
        label: String,
    },
    AddTrack {
        track: Box<Track<V, Meta, Extras, Payload>>,
        label: String,
    },
    RemoveTrack {
        track_id: TrackId,
        label: String,
    },
    RenameTrack {
        track_id: TrackId,
        name: Option<String>,
        label: String,
    },
    PutTrackMetadata {
        track_id: TrackId,
        metadata: Meta,
        label: String,
    },
    PutTrackExtras {
        track_id: TrackId,
        extras: Extras,
        label: String,
    },
    SetTimeSigs {
        events: Vec<TimeSigEvent>,
        label: String,
    },
    ConsumeDead {
        drained: Vec<(EditPatch<Payload>, DeadReason)>,
        label: String,
    },
}

impl<V, Meta, Extras, Payload> Command<V, Meta, Extras, Payload> {
    pub fn label(&self) -> &str {
        match self {
            Self::Batch { label, .. }
            | Self::AttachPatches { label, .. }
            | Self::DiscardPatches { label, .. }
            | Self::RepatchPatches { label, .. }
            | Self::AddTrack { label, .. }
            | Self::RemoveTrack { label, .. }
            | Self::RenameTrack { label, .. }
            | Self::PutTrackMetadata { label, .. }
            | Self::PutTrackExtras { label, .. }
            | Self::SetTimeSigs { label, .. }
            | Self::ConsumeDead { label, .. } => label,
        }
    }
}

impl<V: Clone, Meta: Clone, Extras: Clone, Payload: Clone> Command<V, Meta, Extras, Payload> {
    pub fn execute<F>(
        &self,
        workspace: &Workspace<V, Meta, Extras, Payload>,
        minter: F,
        expected_version: Option<Version>,
    ) -> CommandResult<V, Meta, Extras, Payload>
    where
        F: Fn(u64, u64) -> PatchId,
    {
        match self {
            Self::Batch { batches, label } => {
                let expected = expected_version.unwrap_or(workspace.edit_version);
                let next = workspace.apply_batches(expected, batches)?;
                Ok((
                    next,
                    Self::Batch {
                        batches: batches.clone(),
                        label: label.clone(),
                    },
                ))
            }
            Self::AttachPatches { patches, label } => {
                let (next, minted) = workspace.attach_patches(&minter, patches)?;
                Ok((
                    next,
                    Self::AttachPatches {
                        patches: minted,
                        label: label.clone(),
                    },
                ))
            }
            Self::DiscardPatches { entries, label } => {
                let next = workspace.discard_patches(entries)?;
                Ok((
                    next,
                    Self::DiscardPatches {
                        entries: entries.clone(),
                        label: label.clone(),
                    },
                ))
            }
            Self::RepatchPatches {
                discards,
                patches,
                label,
            } => {
                let discarded = workspace.discard_patches(discards)?;
                let (next, minted) = discarded.attach_patches(&minter, patches)?;
                Ok((
                    next,
                    Self::RepatchPatches {
                        discards: discards.clone(),
                        patches: minted,
                        label: label.clone(),
                    },
                ))
            }
            Self::AddTrack { track, label } => {
                let next = workspace.add_track((**track).clone())?;
                Ok((
                    next,
                    Self::AddTrack {
                        track: track.clone(),
                        label: label.clone(),
                    },
                ))
            }
            Self::RemoveTrack { track_id, label } => {
                let next = workspace.remove_track(track_id)?;
                Ok((
                    next,
                    Self::RemoveTrack {
                        track_id: track_id.clone(),
                        label: label.clone(),
                    },
                ))
            }
            Self::RenameTrack {
                track_id,
                name,
                label,
            } => {
                let next = workspace.rename_track(track_id, name.clone())?;
                Ok((
                    next,
                    Self::RenameTrack {
                        track_id: track_id.clone(),
                        name: name.clone(),
                        label: label.clone(),
                    },
                ))
            }
            Self::PutTrackMetadata {
                track_id,
                metadata,
                label,
            } => {
                let next = workspace.put_track_metadata(track_id, metadata.clone())?;
                Ok((
                    next,
                    Self::PutTrackMetadata {
                        track_id: track_id.clone(),
                        metadata: metadata.clone(),
                        label: label.clone(),
                    },
                ))
            }
            Self::PutTrackExtras {
                track_id,
                extras,
                label,
            } => {
                let next = workspace.put_track_extras(track_id, extras.clone())?;
                Ok((
                    next,
                    Self::PutTrackExtras {
                        track_id: track_id.clone(),
                        extras: extras.clone(),
                        label: label.clone(),
                    },
                ))
            }
            Self::SetTimeSigs { events, label } => {
                let next = workspace.set_time_sigs(events.clone())?;
                Ok((
                    next,
                    Self::SetTimeSigs {
                        events: events.clone(),
                        label: label.clone(),
                    },
                ))
            }
            Self::ConsumeDead { label, .. } => {
                let (drained, next) = workspace.take_dead_patches();
                Ok((
                    next,
                    Self::ConsumeDead {
                        drained,
                        label: label.clone(),
                    },
                ))
            }
        }
    }
}

pub fn execute_replay<V, Meta, Extras, Payload, F>(
    minter: F,
) -> Box<ReplayExecutor<V, Meta, Extras, Payload>>
where
    V: Clone,
    Meta: Clone,
    Extras: Clone,
    Payload: Clone,
    F: Fn(u64, u64) -> PatchId + 'static,
{
    Box::new(move |workspace, command| command.execute(workspace, &minter, None))
}

pub fn take_dead_patches_in_history<V, Meta, Extras, Payload, F>(
    history: &WorkspaceHistory<V, Meta, Extras, Payload>,
    minter: F,
) -> (
    super::track::DeadPatches<Payload>,
    WorkspaceHistory<V, Meta, Extras, Payload>,
)
where
    V: Clone,
    Meta: Clone,
    Extras: Clone,
    Payload: Clone,
    F: Fn(u64, u64) -> PatchId + 'static,
{
    let (dead, next) = history.present.take_dead_patches();
    if dead.is_empty() {
        return (dead, history.clone());
    }
    let command = Command::ConsumeDead {
        drained: dead.clone(),
        label: "ConsumeDead".to_owned(),
    };
    let history = history.commit(
        command,
        next,
        Some("ConsumeDead".to_owned()),
        execute_replay(minter),
    );
    (dead, history)
}

pub fn execute_replay_default<V, Meta, Extras, Payload>(
    workspace: &Workspace<V, Meta, Extras, Payload>,
    command: &Command<V, Meta, Extras, Payload>,
) -> CommandResult<V, Meta, Extras, Payload>
where
    V: Clone,
    Meta: Clone,
    Extras: Clone,
    Payload: Clone,
{
    command.execute(workspace, default_patch_id_minter, None)
}

#[cfg(test)]
mod tests {
    use num_bigint::BigInt;

    use super::*;
    use crate::{
        editing::{
            track::{Delta, SideChanges, TrackElement, TrackKind},
            workspace::TEMPO_GLOBAL_ID,
        },
        temporal::{
            anchor::{Anchor, Ordinal},
            coord::Coord,
            op::Op,
        },
    };

    type TestWorkspace = Workspace<String, String, String, String>;
    type TestCommand = Command<String, String, String, String>;

    fn coord(value: u64) -> Coord {
        Coord::from_integer(BigInt::from(value))
    }

    fn vocal() -> Track<String, String, String, String> {
        Track::new(
            "vocal".to_owned(),
            TrackKind::Vocal,
            String::new(),
            String::new(),
        )
    }

    fn workspace() -> TestWorkspace {
        Workspace::empty(
            "ws".to_owned(),
            String::new(),
            String::new(),
            480,
            Some(coord(100)),
        )
        .add_track(vocal())
        .unwrap()
    }

    fn patch(id: Option<&str>, track_id: &str) -> EditPatch<String> {
        EditPatch::new(
            id.map(str::to_owned),
            track_id.to_owned(),
            Anchor::Ordinal(Ordinal {
                refs: Vec::new(),
                adjacent: false,
                at_version: 0,
            }),
            "payload".to_owned(),
        )
    }

    fn insert_batch(track_id: &str, id: &str, tempo: bool) -> TrackBatch<String, String> {
        (
            track_id.to_owned(),
            vec![Op::Insert {
                id: id.to_owned(),
                after_id: None,
            }],
            SideChanges {
                elements: vec![(
                    id.to_owned(),
                    Delta::Upsert(if tempo {
                        TrackElement::Tempo(120_000)
                    } else {
                        TrackElement::Content("la".to_owned())
                    }),
                )],
                span_snapshot: vec![(id.to_owned(), Delta::Upsert((coord(0), coord(480))))],
                ..SideChanges::default()
            },
        )
    }

    fn patched_workspace() -> TestWorkspace {
        workspace()
            .attach_patches(default_patch_id_minter, &[patch(None, "vocal")])
            .unwrap()
            .0
    }

    #[test]
    fn all_eleven_commands_replay_resolved_commands_bitwise() {
        let base = workspace();
        let patched = patched_workspace();
        let discarded = patched
            .discard_patches(&[(
                "vocal".to_owned(),
                "Patch_0_0".to_owned(),
                "test".to_owned(),
            )])
            .unwrap();
        let cases: Vec<(TestWorkspace, TestCommand)> = vec![
            (
                base.clone(),
                Command::Batch {
                    batches: vec![insert_batch("vocal", "n1", false)],
                    label: "Edit".to_owned(),
                },
            ),
            (
                base.clone(),
                Command::AttachPatches {
                    patches: vec![patch(None, "vocal")],
                    label: "Attach".to_owned(),
                },
            ),
            (
                patched.clone(),
                Command::DiscardPatches {
                    entries: vec![(
                        "vocal".to_owned(),
                        "Patch_0_0".to_owned(),
                        "test".to_owned(),
                    )],
                    label: "Discard".to_owned(),
                },
            ),
            (
                patched,
                Command::RepatchPatches {
                    discards: vec![(
                        "vocal".to_owned(),
                        "Patch_0_0".to_owned(),
                        "test".to_owned(),
                    )],
                    patches: vec![patch(None, "vocal")],
                    label: "Repatch".to_owned(),
                },
            ),
            (
                base.clone(),
                Command::AddTrack {
                    track: Box::new(Track::new(
                        "audio".to_owned(),
                        TrackKind::Audio,
                        String::new(),
                        String::new(),
                    )),
                    label: "Add".to_owned(),
                },
            ),
            (
                base.clone(),
                Command::RemoveTrack {
                    track_id: "vocal".to_owned(),
                    label: "Remove".to_owned(),
                },
            ),
            (
                base.clone(),
                Command::RenameTrack {
                    track_id: "vocal".to_owned(),
                    name: Some("lead".to_owned()),
                    label: "Rename".to_owned(),
                },
            ),
            (
                base.clone(),
                Command::PutTrackMetadata {
                    track_id: "vocal".to_owned(),
                    metadata: "meta".to_owned(),
                    label: "Metadata".to_owned(),
                },
            ),
            (
                base.clone(),
                Command::PutTrackExtras {
                    track_id: "vocal".to_owned(),
                    extras: "extras".to_owned(),
                    label: "Extras".to_owned(),
                },
            ),
            (
                base,
                Command::SetTimeSigs {
                    events: vec![(1, (4, 4)), (3, (3, 4))],
                    label: "TimeSigs".to_owned(),
                },
            ),
            (
                discarded,
                Command::ConsumeDead {
                    drained: Vec::new(),
                    label: "ConsumeDead".to_owned(),
                },
            ),
        ];

        assert_eq!(cases.len(), 11);
        for (workspace, command) in cases {
            let (next, resolved) = command
                .execute(&workspace, default_patch_id_minter, None)
                .unwrap();
            let (replayed, resolved_again) = resolved
                .execute(&workspace, default_patch_id_minter, None)
                .unwrap();
            assert_eq!(next, replayed, "{}", command.label());
            assert_eq!(resolved, resolved_again, "{}", command.label());
        }
    }

    #[test]
    fn compound_failures_and_minter_collisions_do_not_write_partial_state() {
        let original = workspace();
        let attach_error = original
            .attach_patches(
                default_patch_id_minter,
                &[patch(None, "vocal"), patch(None, "missing")],
            )
            .unwrap_err();
        assert_eq!(
            attach_error,
            WorkspaceError::UnknownTrack("missing".to_owned())
        );
        assert_eq!(original, workspace());

        let patched = patched_workspace();
        let repatch = Command::RepatchPatches {
            discards: vec![(
                "vocal".to_owned(),
                "Patch_0_0".to_owned(),
                "test".to_owned(),
            )],
            patches: vec![patch(Some("Patch_0_0"), "vocal")],
            label: "Repatch".to_owned(),
        };
        assert!(
            repatch
                .execute(&patched, default_patch_id_minter, None)
                .is_err()
        );
        assert_eq!(patched, patched_workspace());

        let batches = vec![
            insert_batch("vocal", "n1", false),
            insert_batch("missing", "x", false),
        ];
        assert!(original.apply_batches(1, &batches).is_err());
        assert_eq!(original, workspace());

        let explicit = original
            .attach_patches(default_patch_id_minter, &[patch(Some("dup"), "vocal")])
            .unwrap()
            .0;
        let before_collision = explicit.clone();
        let collision = explicit.attach_patches(|_, _| "dup".to_owned(), &[patch(None, "vocal")]);
        assert!(matches!(
            collision,
            Err(WorkspaceError::TrackInvalid(
                _,
                crate::editing::track::TrackError::DuplicatePatchId(_)
            ))
        ));
        assert_eq!(explicit, before_collision);
    }

    #[test]
    fn write_entry_versions_and_time_sig_validation_follow_the_matrix() {
        let mut current = Workspace::empty(
            "ws".to_owned(),
            String::new(),
            String::new(),
            480,
            Some(coord(100)),
        );
        current = current.add_track(vocal()).unwrap();
        assert_eq!(current.edit_version, 1);
        current = current
            .rename_track("vocal", Some("lead".to_owned()))
            .unwrap();
        current = current
            .put_track_metadata("vocal", "meta".to_owned())
            .unwrap();
        current = current
            .set_time_sigs(vec![(1, (4, 4)), (3, (3, 4))])
            .unwrap();
        assert_eq!(current.edit_version, 1);

        current = current
            .apply_batches(
                1,
                &[("vocal".to_owned(), Vec::new(), SideChanges::default())],
            )
            .unwrap();
        assert_eq!(current.edit_version, 2);
        current = current
            .put_track_extras("vocal", "extras".to_owned())
            .unwrap();
        assert_eq!(current.edit_version, 3);

        current = current
            .attach_patches(default_patch_id_minter, &[patch(None, "vocal")])
            .unwrap()
            .0;
        current = current
            .discard_patches(&[(
                "vocal".to_owned(),
                "Patch_0_0".to_owned(),
                "test".to_owned(),
            )])
            .unwrap();
        let (_, drained) = current.take_dead_patches();
        assert_eq!(drained.edit_version, 3);
        current = drained.remove_track("vocal").unwrap();
        assert_eq!(current.edit_version, 4);

        for malformed in [
            Vec::new(),
            vec![(2, (4, 4))],
            vec![(1, (0, 4))],
            vec![(1, (4, 4)), (1, (3, 4))],
            vec![(1, (4, 4)), (3, (3, 4)), (2, (2, 4))],
        ] {
            assert_eq!(
                current.set_time_sigs(malformed),
                Err(WorkspaceError::InvalidTimeSigs)
            );
        }
    }

    #[test]
    fn tempo_snapshots_survive_non_tempo_edits_and_never_project_current_elements() {
        let initial = Workspace::empty(
            "ws".to_owned(),
            String::new(),
            String::new(),
            480,
            Some(coord(100)),
        );
        let with_tempo = initial
            .apply_batches(0, &[insert_batch(TEMPO_GLOBAL_ID, "t0", true)])
            .unwrap();
        assert_eq!(with_tempo.tempo_steps_at(1), Some(vec![(0, 120_000)]));

        let with_vocal = with_tempo.add_track(vocal()).unwrap();
        assert_eq!(with_vocal.edit_version, 2);
        assert_eq!(with_vocal.tempo_steps_at(2), Some(vec![(0, 120_000)]));
        assert_eq!(with_vocal.tempo_steps_by_edit_version.len(), 2);

        let updated = with_vocal
            .apply_batch(
                TEMPO_GLOBAL_ID,
                2,
                &[],
                &SideChanges {
                    elements: vec![("t0".to_owned(), Delta::Upsert(TrackElement::Tempo(60_000)))],
                    ..SideChanges::default()
                },
            )
            .unwrap();
        assert_eq!(updated.tempo_steps_at(1), Some(vec![(0, 120_000)]));
        assert_eq!(updated.tempo_steps_at(2), Some(vec![(0, 120_000)]));
        assert_eq!(updated.tempo_steps_at(3), Some(vec![(0, 60_000)]));

        let history = History::new(with_vocal.clone(), 100, 5000);
        let command = Command::Batch {
            batches: vec![(
                TEMPO_GLOBAL_ID.to_owned(),
                Vec::new(),
                SideChanges {
                    elements: vec![("t0".to_owned(), Delta::Upsert(TrackElement::Tempo(60_000)))],
                    ..SideChanges::default()
                },
            )],
            label: "Tempo".to_owned(),
        };
        let committed = history
            .run(execute_replay_default, &command, None, None)
            .unwrap();
        let undone = committed.undo(execute_replay_default).unwrap();
        let redone = undone.redo(execute_replay_default).unwrap();
        assert_eq!(redone.present, committed.present);
        assert_eq!(undone.present, with_vocal);
    }
}
