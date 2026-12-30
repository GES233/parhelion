//! 复合编辑手势：编译为标准 `SvsCommand::Batch`，经统一 History 原子提交。
//!
//! 手势不维护平行状态；拆分、合并与跨轨拖动都只产生标准工作区批处理。

use num_bigint::BigInt;

use crate::{
    editing::{
        command::execute_replay_default,
        track::{Delta, ElemId, PatchId, SideChanges, TrackElement, TrackId},
        workspace::{TrackBatch, WorkspaceError},
    },
    history::{HistoryError, NodeId},
    pin::PinNote,
    pin_lifecycle::{
        PinChannel, PinPayload, SvsCommand, SvsHistory, SvsPatchExt, SvsTrack, SvsWorkspace,
        find_note, track_notes,
    },
    temporal::{coord::Coord, op::Op, warp::Interval},
};

// ============================================================
// 1. 手势与错误类型
// ============================================================

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GestureError {
    UnknownTrack(TrackId),
    SameTrack(TrackId),
    UnknownNote(ElemId),
    DuplicateId(ElemId),
    InvalidSplitPoint(u64, u64, u64),
    EmptySelection,
    IdsNotAdjacent(Vec<ElemId>),
    InvalidSpan(u64, u64),
    NoteOverlap(u64, u64),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Gesture {
    SplitNote {
        track_id: TrackId,
        note_id: ElemId,
        new_id: ElemId,
        at_tick: u64,
    },
    MergeNotes {
        track_id: TrackId,
        note_ids: Vec<ElemId>,
    },
    DragAcross {
        from_track_id: TrackId,
        note_id: ElemId,
        to_track_id: TrackId,
        new_id: ElemId,
        span_start: u64,
        span_end: u64,
    },
}

impl Gesture {
    pub fn label(&self) -> &'static str {
        match self {
            Self::SplitNote { .. } => "split_note",
            Self::MergeNotes { .. } => "merge_notes",
            Self::DragAcross { .. } => "drag_across_tracks",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GestureFailure {
    Gesture(GestureError),
    History(HistoryError<WorkspaceError>),
}

// ============================================================
// 2. 报告结构与相邻性查询
// ============================================================

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MovedPin {
    pub patch_id: PatchId,
    pub channel: PinChannel,
    pub from_note_id: ElemId,
    pub note_id: ElemId,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MergeReport {
    pub moved_pins: Vec<MovedPin>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GestureReport {
    Split,
    Merge(MergeReport),
    Drag,
}

/// 判断 `ids` 是否为 `seq` 的前缀。
pub fn is_prefix_ids(ids: &[ElemId], seq: &[ElemId]) -> bool {
    seq.starts_with(ids)
}

/// 在序列中按序匹配连续相邻的 `ids`（与 `Space.adjacentRun` 同序）。
pub fn has_adjacent_slice(ids: &[ElemId], seq: &[ElemId]) -> bool {
    match seq.split_first() {
        None => false,
        Some((_, rest)) => is_prefix_ids(ids, seq) || has_adjacent_slice(ids, rest),
    }
}

pub fn min_nat(values: &[u64]) -> u64 {
    match values.split_first() {
        None => 0,
        Some((first, rest)) => rest.iter().fold(*first, |acc, value| acc.min(*value)),
    }
}

pub fn max_nat(values: &[u64]) -> u64 {
    match values.split_first() {
        None => 0,
        Some((first, rest)) => rest.iter().fold(*first, |acc, value| acc.max(*value)),
    }
}

pub fn spans_overlap(s1: u64, e1: u64, s2: u64, e2: u64) -> bool {
    s1 < e2 && s2 < e1
}

pub fn pin_note_le(a: &PinNote, b: &PinNote) -> bool {
    a.start_tick < b.start_tick || (a.start_tick == b.start_tick && a.id <= b.id)
}

/// 计算在按时间有序的 `space.ids` 中插入新音符时应跟随的前驱 ID。
pub fn insertion_after(copied: &PinNote, track: &SvsTrack) -> Option<ElemId> {
    let notes = track_notes(track);
    track.space.ids.iter().rev().find_map(|id| {
        find_note(&notes, id)
            .filter(|note| pin_note_le(note, copied))
            .map(|_| id.clone())
    })
}

fn tick_coord(tick: u64) -> Coord {
    Coord::from_integer(BigInt::from(tick))
}

fn span_of(start_tick: u64, end_tick: u64) -> Interval {
    (tick_coord(start_tick), tick_coord(end_tick))
}

// ============================================================
// 3. 手势规划：编译为标准 SvsCommand.batch
// ============================================================

fn fetch_svs_track<'a>(ws: &'a SvsWorkspace, track_id: &str) -> Result<&'a SvsTrack, GestureError> {
    ws.fetch_track(track_id)
        .map_err(|_| GestureError::UnknownTrack(track_id.to_owned()))
}

/// 规划 `SplitNote`：左子缩短到 `atTick`，右子以 `melismaFlag := true` 接续。
pub fn plan_split(
    ws: &SvsWorkspace,
    track_id: &str,
    note_id: &str,
    new_id: &str,
    at_tick: u64,
) -> Result<(SvsCommand, GestureReport), GestureError> {
    let track = fetch_svs_track(ws, track_id)?;
    if track.space.seen.iter().any(|id| id == new_id) {
        return Err(GestureError::DuplicateId(new_id.to_owned()));
    }
    let notes = track_notes(track);
    let Some(note) = find_note(&notes, note_id) else {
        return Err(GestureError::UnknownNote(note_id.to_owned()));
    };
    if !(note.start_tick < at_tick && at_tick < note.end_tick) {
        return Err(GestureError::InvalidSplitPoint(
            at_tick,
            note.start_tick,
            note.end_tick,
        ));
    }

    let left = PinNote {
        end_tick: at_tick,
        ..note.clone()
    };
    let right = PinNote {
        id: new_id.to_owned(),
        start_tick: at_tick,
        melisma_flag: true,
        ..note.clone()
    };
    let ops = vec![
        Op::Split {
            id: note_id.to_owned(),
            children: vec![note_id.to_owned(), new_id.to_owned()],
        },
        Op::Retime {
            id: note_id.to_owned(),
            old_span: Box::new(span_of(note.start_tick, note.end_tick)),
            new_span: Box::new(span_of(note.start_tick, at_tick)),
        },
    ];
    let changes: SideChanges<PinNote, PinPayload> = SideChanges {
        elements: vec![
            (
                note_id.to_owned(),
                Delta::Upsert(TrackElement::Content(left)),
            ),
            (
                new_id.to_owned(),
                Delta::Upsert(TrackElement::Content(right)),
            ),
        ],
        span_snapshot: vec![
            (
                note_id.to_owned(),
                Delta::Upsert(span_of(note.start_tick, at_tick)),
            ),
            (
                new_id.to_owned(),
                Delta::Upsert(span_of(at_tick, note.end_tick)),
            ),
        ],
        patches_remove: Vec::new(),
        patches_add: Vec::new(),
    };
    let command = SvsCommand::Batch {
        batches: vec![(track_id.to_owned(), ops, changes)],
        label: "SplitNote".to_owned(),
    };
    Ok((command, GestureReport::Split))
}

/// 规划 `MergeNotes`：合并 span，并通过原生 `.merge` 让写时 transport 重定向被吸收 pin。
pub fn plan_merge(
    ws: &SvsWorkspace,
    track_id: &str,
    note_ids: &[ElemId],
) -> Result<(SvsCommand, GestureReport), GestureError> {
    let track = fetch_svs_track(ws, track_id)?;
    let Some((into_id, absorbed)) = note_ids.split_first() else {
        return Err(GestureError::EmptySelection);
    };
    let notes = track_notes(track);
    if let Some(missing) = note_ids.iter().find(|id| find_note(&notes, id).is_none()) {
        return Err(GestureError::UnknownNote(missing.clone()));
    }
    if !has_adjacent_slice(note_ids, &track.space.ids) {
        return Err(GestureError::IdsNotAdjacent(note_ids.to_vec()));
    }
    let selected = note_ids
        .iter()
        .filter_map(|id| find_note(&notes, id))
        .collect::<Vec<_>>();
    let merged_start = min_nat(
        &selected
            .iter()
            .map(|note| note.start_tick)
            .collect::<Vec<_>>(),
    );
    let merged_end = max_nat(
        &selected
            .iter()
            .map(|note| note.end_tick)
            .collect::<Vec<_>>(),
    );
    let Some(into_note) = find_note(&notes, into_id) else {
        return Err(GestureError::UnknownNote(into_id.clone()));
    };
    let merged_into = PinNote {
        start_tick: merged_start,
        end_tick: merged_end,
        ..into_note.clone()
    };

    let mut ops = Vec::new();
    if !absorbed.is_empty() {
        ops.push(Op::Merge {
            ids: note_ids.to_vec(),
            into: into_id.clone(),
        });
    }
    ops.push(Op::Retime {
        id: into_id.clone(),
        old_span: Box::new(span_of(into_note.start_tick, into_note.end_tick)),
        new_span: Box::new(span_of(merged_start, merged_end)),
    });

    let mut elements = vec![(
        into_id.clone(),
        Delta::Upsert(TrackElement::Content(merged_into)),
    )];
    let mut span_snapshot = vec![(
        into_id.clone(),
        Delta::Upsert(span_of(merged_start, merged_end)),
    )];
    for absorbed_id in absorbed {
        elements.push((absorbed_id.clone(), Delta::Delete));
        span_snapshot.push((absorbed_id.clone(), Delta::Delete));
    }
    let changes: SideChanges<PinNote, PinPayload> = SideChanges {
        elements,
        span_snapshot,
        patches_remove: Vec::new(),
        patches_add: Vec::new(),
    };

    let moved_pins = track
        .patches
        .iter()
        .filter_map(|patch| {
            let origin = patch.note_id();
            if !absorbed.contains(&origin) || origin == *into_id {
                return None;
            }
            let channel = patch.pin_channel()?;
            Some(MovedPin {
                patch_id: patch.pid(),
                channel,
                from_note_id: origin,
                note_id: into_id.clone(),
            })
        })
        .collect();
    let command = SvsCommand::Batch {
        batches: vec![(track_id.to_owned(), ops, changes)],
        label: "MergeNotes".to_owned(),
    };
    Ok((command, GestureReport::Merge(MergeReport { moved_pins })))
}

/// 规划跨轨拖动：源轨 `.delete` 使源 pin 死进墓地，目标轨 `.insert` 插入清除 `melismaFlag` 的副本。
pub fn plan_drag(
    ws: &SvsWorkspace,
    from_track_id: &str,
    note_id: &str,
    to_track_id: &str,
    new_id: &str,
    span_start: u64,
    span_end: u64,
) -> Result<(SvsCommand, GestureReport), GestureError> {
    if from_track_id == to_track_id {
        return Err(GestureError::SameTrack(from_track_id.to_owned()));
    }
    if span_start >= span_end {
        return Err(GestureError::InvalidSpan(span_start, span_end));
    }
    let from_track = fetch_svs_track(ws, from_track_id)?;
    let to_track = fetch_svs_track(ws, to_track_id)?;
    let from_notes = track_notes(from_track);
    let Some(src_note) = find_note(&from_notes, note_id) else {
        return Err(GestureError::UnknownNote(note_id.to_owned()));
    };
    if to_track.space.seen.iter().any(|id| id == new_id) {
        return Err(GestureError::DuplicateId(new_id.to_owned()));
    }
    let dest_notes = track_notes(to_track);
    if dest_notes
        .iter()
        .any(|note| spans_overlap(note.start_tick, note.end_tick, span_start, span_end))
    {
        return Err(GestureError::NoteOverlap(span_start, span_end));
    }

    let copied_note = PinNote {
        id: new_id.to_owned(),
        start_tick: span_start,
        end_tick: span_end,
        pitch: src_note.pitch.clone(),
        lyric: src_note.lyric.clone(),
        explicit_phonemes: src_note.explicit_phonemes.clone(),
        melisma_flag: false,
    };
    let after_id = insertion_after(&copied_note, to_track);
    let from_changes: SideChanges<PinNote, PinPayload> = SideChanges {
        elements: vec![(note_id.to_owned(), Delta::Delete)],
        span_snapshot: vec![(note_id.to_owned(), Delta::Delete)],
        patches_remove: Vec::new(),
        patches_add: Vec::new(),
    };
    let to_changes: SideChanges<PinNote, PinPayload> = SideChanges {
        elements: vec![(
            new_id.to_owned(),
            Delta::Upsert(TrackElement::Content(copied_note)),
        )],
        span_snapshot: vec![(
            new_id.to_owned(),
            Delta::Upsert(span_of(span_start, span_end)),
        )],
        patches_remove: Vec::new(),
        patches_add: Vec::new(),
    };
    let batches: Vec<TrackBatch<PinNote, PinPayload>> = vec![
        (
            from_track_id.to_owned(),
            vec![Op::Delete {
                id: note_id.to_owned(),
            }],
            from_changes,
        ),
        (
            to_track_id.to_owned(),
            vec![Op::Insert {
                id: new_id.to_owned(),
                after_id,
            }],
            to_changes,
        ),
    ];
    let command = SvsCommand::Batch {
        batches,
        label: "DragNoteAcrossTracks".to_owned(),
    };
    Ok((command, GestureReport::Drag))
}

pub fn plan_gesture(
    ws: &SvsWorkspace,
    gesture: &Gesture,
) -> Result<(SvsCommand, GestureReport), GestureError> {
    match gesture {
        Gesture::SplitNote {
            track_id,
            note_id,
            new_id,
            at_tick,
        } => plan_split(ws, track_id, note_id, new_id, *at_tick),
        Gesture::MergeNotes { track_id, note_ids } => plan_merge(ws, track_id, note_ids),
        Gesture::DragAcross {
            from_track_id,
            note_id,
            to_track_id,
            new_id,
            span_start,
            span_end,
        } => plan_drag(
            ws,
            from_track_id,
            note_id,
            to_track_id,
            new_id,
            *span_start,
            *span_end,
        ),
    }
}

/// 不经过历史、仅在工作区上执行手势并返回报告。
pub fn apply_gesture(
    ws: &SvsWorkspace,
    gesture: &Gesture,
) -> Result<(SvsWorkspace, GestureReport), GestureFailure> {
    let (command, report) = plan_gesture(ws, gesture).map_err(GestureFailure::Gesture)?;
    match execute_replay_default(ws, &command) {
        Ok((next, _)) => Ok((next, report)),
        Err(error) => Err(GestureFailure::History(HistoryError::ExecFailed(error))),
    }
}

/// 在统一 `SvsHistory` 上提交手势：恰好产生一条历史边，一步 `undo` 完整还原。
pub fn run_gesture(
    history: &SvsHistory,
    gesture: &Gesture,
    pin: Option<NodeId>,
) -> Result<SvsHistory, GestureFailure> {
    let (command, _) = plan_gesture(&history.present, gesture).map_err(GestureFailure::Gesture)?;
    history
        .run(
            execute_replay_default,
            &command,
            pin,
            Some(gesture.label().to_owned()),
        )
        .map_err(GestureFailure::History)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pin_lifecycle::pin_channel;
    use crate::{
        editing::{
            track::{DeadReason, TrackKind},
            workspace::default_patch_id_minter,
        },
        history::HistoryError,
        pin_lifecycle::{
            CheckStage, LifecycleError, PinBase, SvsExtras, SvsPatch, adjudicate, memberships_of,
            mk_svs_patch,
        },
        pitch::Pitch,
        temporal::transport::{TransportResult, UndefinedReason},
    };

    fn midi_pitch(semitones: i64) -> Pitch {
        Pitch::Midi(Coord::from_integer(BigInt::from(semitones)))
    }

    fn note(id: &str, start_tick: u64, end_tick: u64, melisma_flag: bool) -> PinNote {
        PinNote {
            id: id.to_owned(),
            start_tick,
            end_tick,
            pitch: midi_pitch(60),
            lyric: Some("la".to_owned()),
            explicit_phonemes: Some(vec![
                ("zh".to_owned(), "l".to_owned()),
                ("zh".to_owned(), "a".to_owned()),
            ]),
            melisma_flag,
        }
    }

    fn workspace_with_tracks(tracks: &[(&str, Vec<PinNote>)]) -> SvsWorkspace {
        let mut workspace =
            SvsWorkspace::empty("test".to_owned(), (), SvsExtras::default(), 480, None);
        for (track_id, _) in tracks {
            let track = SvsTrack::new(
                (*track_id).to_owned(),
                TrackKind::Vocal,
                (),
                SvsExtras::default(),
            );
            workspace = workspace.add_track(track).unwrap();
        }
        for (track_id, notes) in tracks {
            if notes.is_empty() {
                continue;
            }
            let ops = notes
                .iter()
                .enumerate()
                .map(|(index, note)| Op::Insert {
                    id: note.id.clone(),
                    after_id: index.checked_sub(1).map(|index| notes[index].id.clone()),
                })
                .collect();
            let changes: SideChanges<PinNote, PinPayload> = SideChanges {
                elements: notes
                    .iter()
                    .map(|note| {
                        (
                            note.id.clone(),
                            Delta::Upsert(TrackElement::Content(note.clone())),
                        )
                    })
                    .collect(),
                span_snapshot: notes
                    .iter()
                    .map(|note| {
                        (
                            note.id.clone(),
                            Delta::Upsert(span_of(note.start_tick, note.end_tick)),
                        )
                    })
                    .collect(),
                patches_remove: Vec::new(),
                patches_add: Vec::new(),
            };
            workspace = workspace
                .apply_batches(
                    workspace.edit_version,
                    &[((*track_id).to_owned(), ops, changes)],
                )
                .unwrap();
        }
        workspace
    }

    fn attached(workspace: SvsWorkspace, patches: &[SvsPatch]) -> SvsWorkspace {
        workspace
            .attach_patches(default_patch_id_minter, patches)
            .unwrap()
            .0
    }

    fn score_patch(
        id: &str,
        track_id: &str,
        note_id: &str,
        at_version: u64,
        base_digest: &str,
    ) -> SvsPatch {
        mk_svs_patch(
            id,
            track_id,
            note_id,
            pin_channel::PITCH.to_owned(),
            base_digest,
            PinPayload::ScorePitchV2(vec![(BigInt::from(60), midi_pitch(70))]),
            at_version,
        )
    }

    fn test_digest(base: &PinBase) -> String {
        match base {
            PinBase::ScoreRegionV1(base) => format!("sr:{}:{}", base.track_id, base.note_id),
            PinBase::PhonemeCorrespondenceV1(base) => format!(
                "co:{}:{}:{}:{}:{}",
                base.track_id,
                base.note_id,
                base.unit_head,
                base.members.len(),
                base.phonology_digest.as_deref().unwrap_or("")
            ),
        }
    }

    #[test]
    fn split_flags_right_child_and_joins_it_to_the_left_group() {
        let ws0 = workspace_with_tracks(&[("lead", vec![note("n1", 0, 480, false)])]);
        let (ws1, report) = apply_gesture(
            &ws0,
            &Gesture::SplitNote {
                track_id: "lead".to_owned(),
                note_id: "n1".to_owned(),
                new_id: "n1b".to_owned(),
                at_tick: 240,
            },
        )
        .unwrap();
        assert_eq!(report, GestureReport::Split);
        assert_eq!(ws1.edit_version, ws0.edit_version + 1);

        let track = ws1.fetch_track("lead").unwrap();
        let notes = track_notes(track);
        assert_eq!(
            notes
                .iter()
                .map(|note| (
                    note.id.as_str(),
                    note.start_tick,
                    note.end_tick,
                    note.melisma_flag
                ))
                .collect::<Vec<_>>(),
            vec![("n1", 0, 240, false), ("n1b", 240, 480, true)]
        );
        let right = find_note(&notes, "n1b").unwrap();
        let left = find_note(&notes, "n1").unwrap();
        assert_eq!(right.pitch, left.pitch);
        assert_eq!(right.lyric, left.lyric);
        assert_eq!(right.explicit_phonemes, left.explicit_phonemes);
        let memberships = memberships_of(&notes);
        assert_eq!(memberships.len(), 2);
        assert_eq!(memberships[0].head_id, "n1");
        assert_eq!(memberships[1].head_id, "n1");
        assert_eq!(memberships[1].member_index, 1);
        assert!(memberships[1].is_continuation);
    }

    #[test]
    fn split_rejects_invalid_points_duplicate_ids_and_unknown_targets() {
        let ws0 = workspace_with_tracks(&[("lead", vec![note("n1", 0, 480, false)])]);
        let split = |ws: &SvsWorkspace, track: &str, note_id: &str, new_id: &str, at_tick| {
            apply_gesture(
                ws,
                &Gesture::SplitNote {
                    track_id: track.to_owned(),
                    note_id: note_id.to_owned(),
                    new_id: new_id.to_owned(),
                    at_tick,
                },
            )
        };
        assert_eq!(
            split(&ws0, "lead", "n1", "n1c", 480),
            Err(GestureFailure::Gesture(GestureError::InvalidSplitPoint(
                480, 0, 480
            )))
        );
        assert_eq!(
            split(&ws0, "lead", "n1", "n1c", 0),
            Err(GestureFailure::Gesture(GestureError::InvalidSplitPoint(
                0, 0, 480
            )))
        );
        let (ws1, _) = split(&ws0, "lead", "n1", "n1b", 240).unwrap();
        assert_eq!(
            split(&ws1, "lead", "n1", "n1b", 120),
            Err(GestureFailure::Gesture(GestureError::DuplicateId(
                "n1b".to_owned()
            )))
        );
        assert_eq!(
            split(&ws0, "missing", "n1", "n1c", 120),
            Err(GestureFailure::Gesture(GestureError::UnknownTrack(
                "missing".to_owned()
            )))
        );
        assert_eq!(
            split(&ws0, "lead", "ghost", "n1c", 120),
            Err(GestureFailure::Gesture(GestureError::UnknownNote(
                "ghost".to_owned()
            )))
        );
    }

    #[test]
    fn merge_keeps_into_content_relocates_pins_and_reports_moved_pins() {
        let n1 = note("n1", 0, 480, false);
        let mut n2 = note("n2", 480, 960, false);
        n2.pitch = midi_pitch(64);
        let ws0 = workspace_with_tracks(&[("lead", vec![n1.clone(), n2])]);
        let version = ws0.fetch_track("lead").unwrap().space.version;
        let patch = score_patch("p_n2", "lead", "n2", version, "sr:lead:n2");
        let ws_attached = attached(ws0, &[patch]);

        let (ws1, report) = apply_gesture(
            &ws_attached,
            &Gesture::MergeNotes {
                track_id: "lead".to_owned(),
                note_ids: vec!["n1".to_owned(), "n2".to_owned()],
            },
        )
        .unwrap();
        assert_eq!(
            report,
            GestureReport::Merge(MergeReport {
                moved_pins: vec![MovedPin {
                    patch_id: "p_n2".to_owned(),
                    channel: pin_channel::PITCH.to_owned(),
                    from_note_id: "n2".to_owned(),
                    note_id: "n1".to_owned(),
                }],
            })
        );

        let track = ws1.fetch_track("lead").unwrap();
        let notes = track_notes(track);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].id, "n1");
        assert_eq!((notes[0].start_tick, notes[0].end_tick), (0, 960));
        assert_eq!(notes[0].pitch, n1.pitch);
        assert_eq!(notes[0].lyric, n1.lyric);
        assert_eq!(notes[0].explicit_phonemes, n1.explicit_phonemes);
        assert_eq!(track.patches.len(), 1);
        assert_eq!(track.patches[0].pid(), "p_n2");
        assert_eq!(track.patches[0].note_id(), "n1");
        assert!(track.dead_patches.is_empty());

        let issues = adjudicate(
            &test_digest,
            "lead",
            &notes,
            None,
            None,
            &track.patches,
            &SvsExtras::default(),
        );
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].stage, CheckStage::Probe);
        assert_eq!(issues[0].patch_id.as_deref(), Some("p_n2"));
        assert_eq!(issues[0].note_id.as_deref(), Some("n1"));
        assert_eq!(issues[0].channel, Some(pin_channel::PITCH.to_owned()));
        assert_eq!(issues[0].reason, LifecycleError::BaseChanged);
    }

    #[test]
    fn merge_rejects_empty_unknown_and_non_adjacent_selections() {
        let ws = workspace_with_tracks(&[(
            "lead",
            vec![
                note("n1", 0, 480, false),
                note("n2", 480, 960, false),
                note("n3", 960, 1440, false),
            ],
        )]);
        let merge = |ids: Vec<&str>| {
            apply_gesture(
                &ws,
                &Gesture::MergeNotes {
                    track_id: "lead".to_owned(),
                    note_ids: ids.into_iter().map(str::to_owned).collect(),
                },
            )
        };
        assert_eq!(
            merge(vec![]),
            Err(GestureFailure::Gesture(GestureError::EmptySelection))
        );
        assert_eq!(
            merge(vec!["n1", "ghost"]),
            Err(GestureFailure::Gesture(GestureError::UnknownNote(
                "ghost".to_owned()
            )))
        );
        assert_eq!(
            merge(vec!["n1", "n3"]),
            Err(GestureFailure::Gesture(GestureError::IdsNotAdjacent(vec![
                "n1".to_owned(),
                "n3".to_owned()
            ])))
        );
        assert_eq!(
            merge(vec!["n2", "n1"]),
            Err(GestureFailure::Gesture(GestureError::IdsNotAdjacent(vec![
                "n2".to_owned(),
                "n1".to_owned()
            ])))
        );
    }

    #[test]
    fn drag_copies_content_clears_melisma_kills_source_pins_and_keeps_dead_ids() {
        let mut source = note("s1", 480, 720, true);
        source.pitch = midi_pitch(67);
        let ws0 = workspace_with_tracks(&[
            ("lead", vec![note("n1", 0, 480, false), source.clone()]),
            ("harmony", vec![note("h0", 480, 720, false)]),
        ]);
        let version = ws0.fetch_track("lead").unwrap().space.version;
        let patch = score_patch("p_s1", "lead", "s1", version, "sr:lead:s1");
        let ws_attached = attached(ws0, &[patch]);

        let (ws1, report) = apply_gesture(
            &ws_attached,
            &Gesture::DragAcross {
                from_track_id: "lead".to_owned(),
                note_id: "s1".to_owned(),
                to_track_id: "harmony".to_owned(),
                new_id: "m1".to_owned(),
                span_start: 0,
                span_end: 240,
            },
        )
        .unwrap();
        assert_eq!(report, GestureReport::Drag);

        let from_track = ws1.fetch_track("lead").unwrap();
        assert_eq!(
            track_notes(from_track)
                .iter()
                .map(|note| note.id.as_str())
                .collect::<Vec<_>>(),
            vec!["n1"]
        );
        assert!(from_track.patches.is_empty());
        assert_eq!(from_track.dead_patches.len(), 1);
        assert_eq!(from_track.dead_patches[0].0.pid(), "p_s1");
        match &from_track.dead_patches[0].1 {
            DeadReason::TransportResult(result) => match result.as_ref() {
                TransportResult::Undefined(UndefinedReason::Deleted(id)) => {
                    assert_eq!(id, "s1")
                }
                other => panic!("unexpected transport result: {other:?}"),
            },
            other => panic!("unexpected dead reason: {other:?}"),
        }

        let to_track = ws1.fetch_track("harmony").unwrap();
        let dest_notes = track_notes(to_track);
        let copied = find_note(&dest_notes, "m1").unwrap();
        assert_eq!((copied.start_tick, copied.end_tick), (0, 240));
        assert_eq!(copied.pitch, source.pitch);
        assert_eq!(copied.lyric, source.lyric);
        assert_eq!(copied.explicit_phonemes, source.explicit_phonemes);
        assert!(!copied.melisma_flag);
        assert!(to_track.patches.is_empty());
        assert_eq!(
            to_track
                .space
                .ids
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            vec!["m1", "h0"]
        );

        let reused_tombstone = apply_gesture(
            &ws1,
            &Gesture::SplitNote {
                track_id: "lead".to_owned(),
                note_id: "n1".to_owned(),
                new_id: "s1".to_owned(),
                at_tick: 240,
            },
        );
        assert_eq!(
            reused_tombstone,
            Err(GestureFailure::Gesture(GestureError::DuplicateId(
                "s1".to_owned()
            )))
        );
    }

    #[test]
    fn drag_rejects_same_track_bad_span_overlap_and_duplicate_destination_ids() {
        let ws = workspace_with_tracks(&[
            ("lead", vec![note("n1", 0, 480, false)]),
            (
                "harmony",
                vec![note("h1", 100, 200, false), note("h2", 600, 700, false)],
            ),
        ]);
        let drag = |from: &str, note_id: &str, to: &str, new_id: &str, start, end| {
            apply_gesture(
                &ws,
                &Gesture::DragAcross {
                    from_track_id: from.to_owned(),
                    note_id: note_id.to_owned(),
                    to_track_id: to.to_owned(),
                    new_id: new_id.to_owned(),
                    span_start: start,
                    span_end: end,
                },
            )
        };
        assert_eq!(
            drag("lead", "n1", "lead", "x", 0, 240),
            Err(GestureFailure::Gesture(GestureError::SameTrack(
                "lead".to_owned()
            )))
        );
        assert_eq!(
            drag("lead", "n1", "harmony", "x", 480, 480),
            Err(GestureFailure::Gesture(GestureError::InvalidSpan(480, 480)))
        );
        assert_eq!(
            drag("lead", "n1", "harmony", "x", 0, 240),
            Err(GestureFailure::Gesture(GestureError::NoteOverlap(0, 240)))
        );
        assert_eq!(
            drag("lead", "n1", "harmony", "h1", 300, 400),
            Err(GestureFailure::Gesture(GestureError::DuplicateId(
                "h1".to_owned()
            )))
        );
        assert_eq!(
            drag("lead", "ghost", "harmony", "x", 300, 400),
            Err(GestureFailure::Gesture(GestureError::UnknownNote(
                "ghost".to_owned()
            )))
        );
        assert_eq!(
            drag("lead", "n1", "missing", "x", 300, 400),
            Err(GestureFailure::Gesture(GestureError::UnknownTrack(
                "missing".to_owned()
            )))
        );
    }

    fn undo_present(history: &SvsHistory) -> Result<SvsWorkspace, HistoryError<WorkspaceError>> {
        history
            .undo(execute_replay_default)
            .map(|history| history.present)
    }

    #[test]
    fn each_gesture_commits_one_edge_and_one_undo_restores_the_original() {
        let split_base = workspace_with_tracks(&[("lead", vec![note("n1", 0, 480, false)])]);
        let split_history = SvsHistory::new(split_base.clone(), 100, 100);
        let split_next = run_gesture(
            &split_history,
            &Gesture::SplitNote {
                track_id: "lead".to_owned(),
                note_id: "n1".to_owned(),
                new_id: "n1b".to_owned(),
                at_tick: 240,
            },
            Some(0),
        )
        .unwrap();
        assert_eq!((split_next.seq, split_next.cursor), (1, 1));
        assert_eq!(split_next.nodes.len(), 2);
        assert_eq!(split_next.nodes[1].1.label.as_deref(), Some("split_note"));
        assert_eq!(undo_present(&split_next).unwrap(), split_base);

        let merge_base = workspace_with_tracks(&[(
            "lead",
            vec![note("n1", 0, 480, false), note("n2", 480, 960, false)],
        )]);
        let version = merge_base.fetch_track("lead").unwrap().space.version;
        let merge_base = attached(
            merge_base,
            &[score_patch("p_n2", "lead", "n2", version, "sr:lead:n2")],
        );
        let merge_history = SvsHistory::new(merge_base.clone(), 100, 100);
        let merge_next = run_gesture(
            &merge_history,
            &Gesture::MergeNotes {
                track_id: "lead".to_owned(),
                note_ids: vec!["n1".to_owned(), "n2".to_owned()],
            },
            Some(0),
        )
        .unwrap();
        assert_eq!((merge_next.seq, merge_next.cursor), (1, 1));
        assert_eq!(merge_next.nodes.len(), 2);
        assert_eq!(merge_next.nodes[1].1.label.as_deref(), Some("merge_notes"));
        assert_ne!(merge_next.present, merge_base);
        assert_eq!(undo_present(&merge_next).unwrap(), merge_base);

        let drag_base = workspace_with_tracks(&[
            (
                "lead",
                vec![note("n1", 0, 480, false), note("n1b", 240, 480, true)],
            ),
            ("harmony", vec![]),
        ]);
        let drag_history = SvsHistory::new(drag_base.clone(), 100, 100);
        let drag_next = run_gesture(
            &drag_history,
            &Gesture::DragAcross {
                from_track_id: "lead".to_owned(),
                note_id: "n1b".to_owned(),
                to_track_id: "harmony".to_owned(),
                new_id: "m1".to_owned(),
                span_start: 0,
                span_end: 240,
            },
            Some(0),
        )
        .unwrap();
        assert_eq!((drag_next.seq, drag_next.cursor), (1, 1));
        assert_eq!(drag_next.nodes.len(), 2);
        assert_eq!(
            drag_next.nodes[1].1.label.as_deref(),
            Some("drag_across_tracks")
        );
        assert_ne!(drag_next.present, drag_base);
        assert_eq!(undo_present(&drag_next).unwrap(), drag_base);
    }

    #[test]
    fn history_conflicts_are_reported_as_history_failures() {
        let base = workspace_with_tracks(&[("lead", vec![note("n1", 0, 480, false)])]);
        let initial_version = base.edit_version;
        let history = SvsHistory::new(base, 100, 100);
        let gesture = Gesture::SplitNote {
            track_id: "lead".to_owned(),
            note_id: "n1".to_owned(),
            new_id: "n1b".to_owned(),
            at_tick: 240,
        };
        assert_eq!(
            run_gesture(&history, &gesture, Some(99)),
            Err(GestureFailure::History(HistoryError::StalePin {
                pin: 99,
                current: 0,
            }))
        );
        assert_eq!(history.seq, 0);
        assert_eq!(history.cursor, 0);
        assert_eq!(history.present.edit_version, initial_version);
    }

    #[test]
    fn adjacent_selection_and_overlap_helpers_follow_half_open_intervals() {
        let ids = ["n1", "n2", "n3"]
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        assert!(has_adjacent_slice(
            &["n1".to_owned(), "n2".to_owned()],
            &ids
        ));
        assert!(has_adjacent_slice(&[] as &[String], &ids));
        assert!(!has_adjacent_slice(
            &["n2".to_owned(), "n1".to_owned()],
            &ids
        ));
        assert!(!has_adjacent_slice(
            &["n1".to_owned(), "n3".to_owned()],
            &ids
        ));
        assert!(!has_adjacent_slice(&ids, &[]));
        assert!(!spans_overlap(0, 480, 480, 960));
        assert!(spans_overlap(0, 480, 479, 960));
        assert!(!spans_overlap(0, 480, 480, 480));
    }
}
