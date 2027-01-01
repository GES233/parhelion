//! 音符时值/位置、拆并手势、工程速度、干净工程载入与历史节点查询。

use std::collections::HashSet;

use num_bigint::BigInt;
use num_traits::ToPrimitive;
use parhelion::temporal::op::Op;
use parhelion::{
    editing::{
        command::execute_replay_default,
        track::{Delta, SideChanges, TrackElement, TrackKind},
        warp_provider::check_tempo_steps,
        workspace::{TEMPO_GLOBAL_ID, TrackBatch},
    },
    gestures::{Gesture, GestureReport, apply_gesture, plan_gesture},
    pin::PinNote,
    pin_lifecycle::{SvsCommand, SvsExtras, SvsHistory, SvsTrack, SvsWorkspace, track_notes},
    pitch::Pitch,
    temporal::coord::Coord,
};

use super::pins::{
    PinCheckReport, PinHost, PinStatus, PinUpsert, apply_initial_pins, inspect_workspace_pins,
};
use crate::{
    AppError, EditOutcome, HistoryPin, NewNote, SvsSession, map_history_error, map_workspace_error,
    note_by_id, project_snapshot,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NoteAddress {
    pub track_id: String,
    pub note_id: String,
}

impl NoteAddress {
    pub fn new(track_id: impl Into<String>, note_id: impl Into<String>) -> Self {
        Self {
            track_id: track_id.into(),
            note_id: note_id.into(),
        }
    }
}

/// 音符的新起止 tick 与音高；一次调用中多轨修改共用一条原子 History 边。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NoteRetime {
    pub track_id: String,
    pub note_id: String,
    pub start_tick: u64,
    pub end_tick: u64,
    pub pitch: Pitch,
}

impl NoteRetime {
    pub fn new(
        track_id: impl Into<String>,
        note_id: impl Into<String>,
        start_tick: u64,
        end_tick: u64,
        pitch: impl Into<Pitch>,
    ) -> Self {
        Self {
            track_id: track_id.into(),
            note_id: note_id.into(),
            start_tick,
            end_tick,
            pitch: pitch.into(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GestureRequest {
    Split {
        track_id: String,
        note_id: String,
        new_id: String,
        at_tick: u64,
    },
    Merge {
        track_id: String,
        note_ids: Vec<String>,
    },
    DragAcross {
        from_track_id: String,
        note_id: String,
        to_track_id: String,
        new_id: String,
        span_start: u64,
        span_end: u64,
    },
}

impl GestureRequest {
    fn primary_track_id(&self) -> &str {
        match self {
            Self::Split { track_id, .. } | Self::Merge { track_id, .. } => track_id,
            Self::DragAcross { to_track_id, .. } => to_track_id,
        }
    }

    fn to_gesture(&self) -> Gesture {
        match self {
            Self::Split {
                track_id,
                note_id,
                new_id,
                at_tick,
            } => Gesture::SplitNote {
                track_id: track_id.clone(),
                note_id: note_id.clone(),
                new_id: new_id.clone(),
                at_tick: *at_tick,
            },
            Self::Merge { track_id, note_ids } => Gesture::MergeNotes {
                track_id: track_id.clone(),
                note_ids: note_ids.clone(),
            },
            Self::DragAcross {
                from_track_id,
                note_id,
                to_track_id,
                new_id,
                span_start,
                span_end,
            } => Gesture::DragAcross {
                from_track_id: from_track_id.clone(),
                note_id: note_id.clone(),
                to_track_id: to_track_id.clone(),
                new_id: new_id.clone(),
                span_start: *span_start,
                span_end: *span_end,
            },
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GesturePreview {
    pub track_id: String,
    pub pins_before: usize,
    pub issues_after: usize,
    pub non_effective_pins_after: usize,
    pub moved_pin_count: usize,
    pub check_passed_after: bool,
    pub pins_after: PinCheckReport,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InitialTrack {
    pub id: String,
    pub notes: Vec<NewNote>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HistoryNodeView {
    pub pin: HistoryPin,
    pub parent: Option<HistoryPin>,
    pub label: Option<String>,
    pub has_checkpoint: bool,
}

fn tick_coord(tick: u64) -> Coord {
    Coord::from_integer(BigInt::from(tick))
}

fn span(start: u64, end: u64) -> Box<(Coord, Coord)> {
    Box::new((tick_coord(start), tick_coord(end)))
}

fn spans_overlap(a_start: u64, a_end: u64, b_start: u64, b_end: u64) -> bool {
    a_start < b_end && b_start < a_end
}

fn map_gesture_failure(failure: parhelion::gestures::GestureFailure) -> AppError {
    match failure {
        parhelion::gestures::GestureFailure::Gesture(error) => AppError::Gesture(error),
        parhelion::gestures::GestureFailure::History(error) => map_history_error(error),
    }
}

fn unique_addresses(edits: &[(String, String)]) -> Result<(), AppError> {
    let mut seen = HashSet::new();
    for (track_id, note_id) in edits {
        if !seen.insert((track_id.as_str(), note_id.as_str())) {
            return Err(AppError::Rejected(
                "同一音符地址在一批中重复出现".to_owned(),
            ));
        }
    }
    Ok(())
}

fn insert_ops_and_changes(
    notes: &[NewNote],
) -> (
    Vec<Op<String>>,
    SideChanges<PinNote, parhelion::pin_lifecycle::PinPayload>,
) {
    let mut ops = Vec::with_capacity(notes.len());
    let mut elements = Vec::with_capacity(notes.len());
    let mut spans = Vec::with_capacity(notes.len());
    let mut previous: Option<String> = None;
    for note in notes {
        ops.push(Op::Insert {
            id: note.id.clone(),
            after_id: note.after_id.clone().or_else(|| previous.clone()),
        });
        let domain = PinNote {
            id: note.id.clone(),
            start_tick: note.start_tick,
            end_tick: note.end_tick,
            pitch: note.content.pitch.clone(),
            lyric: note.content.lyric.clone(),
            explicit_phonemes: note.content.explicit_phonemes.clone(),
            melisma_flag: note.content.melisma_flag,
        };
        elements.push((
            note.id.clone(),
            Delta::Upsert(TrackElement::Content(domain)),
        ));
        spans.push((
            note.id.clone(),
            Delta::Upsert((tick_coord(note.start_tick), tick_coord(note.end_tick))),
        ));
        previous = Some(note.id.clone());
    }
    (
        ops,
        SideChanges {
            elements,
            span_snapshot: spans,
            patches_remove: Vec::new(),
            patches_add: Vec::new(),
        },
    )
}

fn tempo_element_id_at(workspace: &SvsWorkspace, tick: u64) -> Result<Option<String>, AppError> {
    let track = workspace
        .fetch_track(TEMPO_GLOBAL_ID)
        .map_err(map_workspace_error)?;
    let spans = track.latest_spans();
    for (id, element) in &track.elements_by_id {
        if !matches!(element, TrackElement::Tempo(_)) {
            continue;
        }
        if let Some((start, _)) = spans
            .iter()
            .find(|(span_id, _)| span_id == id)
            .map(|(_, span)| span)
            && (start.numer() / start.denom()).to_u64() == Some(tick)
        {
            return Ok(Some(id.clone()));
        }
    }
    Ok(None)
}

pub(crate) fn tempo_batch_at(
    workspace: &SvsWorkspace,
    tick: u64,
    milli_bpm: u64,
) -> Result<SvsCommand, AppError> {
    let track = workspace
        .fetch_track(TEMPO_GLOBAL_ID)
        .map_err(map_workspace_error)?;
    let stop = tick
        .checked_add(1)
        .ok_or_else(|| AppError::Rejected("tempo tick overflow".to_owned()))?;
    let existing_id = tempo_element_id_at(workspace, tick)?;
    let mut existing_steps = track.current_tempo_steps();
    existing_steps.retain(|(at, _)| *at != tick);
    existing_steps.push((tick, milli_bpm));
    existing_steps.sort_by_key(|(at, _)| *at);
    check_tempo_steps(Some(&existing_steps))
        .map_err(|error| AppError::Rejected(format!("{error:?}")))?;

    if let Some(id) = existing_id {
        Ok(SvsCommand::Batch {
            batches: vec![(
                TEMPO_GLOBAL_ID.to_owned(),
                Vec::new(),
                SideChanges {
                    elements: vec![(id, Delta::Upsert(TrackElement::Tempo(milli_bpm)))],
                    span_snapshot: Vec::new(),
                    patches_remove: Vec::new(),
                    patches_add: Vec::new(),
                },
            )],
            label: "set_tempo".to_owned(),
        })
    } else {
        let mut serial = track.space.seen.len() as u64;
        let id = loop {
            let candidate = format!("tempo-{serial}");
            if !track.space.seen.contains(&candidate) {
                break candidate;
            }
            serial += 1;
        };
        Ok(SvsCommand::Batch {
            batches: vec![(
                TEMPO_GLOBAL_ID.to_owned(),
                vec![Op::Insert {
                    id: id.clone(),
                    after_id: None,
                }],
                SideChanges {
                    elements: vec![(id.clone(), Delta::Upsert(TrackElement::Tempo(milli_bpm)))],
                    span_snapshot: vec![(id, Delta::Upsert((tick_coord(tick), tick_coord(stop))))],
                    patches_remove: Vec::new(),
                    patches_add: Vec::new(),
                },
            )],
            label: "set_tempo".to_owned(),
        })
    }
}

pub(crate) fn tempo_remove_batch(
    workspace: &SvsWorkspace,
    tick: u64,
) -> Result<Option<SvsCommand>, AppError> {
    let Some(id) = tempo_element_id_at(workspace, tick)? else {
        return Ok(None);
    };
    let track = workspace
        .fetch_track(TEMPO_GLOBAL_ID)
        .map_err(map_workspace_error)?;
    let remaining: Vec<_> = track
        .current_tempo_steps()
        .into_iter()
        .filter(|(at, _)| *at != tick)
        .collect();
    check_tempo_steps(Some(&remaining))
        .map_err(|error| AppError::Rejected(format!("{error:?}")))?;
    Ok(Some(SvsCommand::Batch {
        batches: vec![(
            TEMPO_GLOBAL_ID.to_owned(),
            vec![Op::Delete { id: id.clone() }],
            SideChanges {
                elements: vec![(id.clone(), Delta::Delete)],
                span_snapshot: vec![(id, Delta::Delete)],
                patches_remove: Vec::new(),
                patches_add: Vec::new(),
            },
        )],
        label: "set_tempo".to_owned(),
    }))
}

impl SvsSession {
    /// 以干净根状态载入工程（音符、速度、初始手调都不污染撤销栈）。
    pub fn from_score(
        workspace_id: impl Into<String>,
        tracks: Vec<InitialTrack>,
        tpqn: u64,
        tempo_milli_bpm: Option<u64>,
        initial_pins: Vec<PinUpsert>,
        host: &PinHost<'_>,
    ) -> Result<Self, AppError> {
        Self::from_score_with_graphs(
            workspace_id,
            tracks,
            tpqn,
            tempo_milli_bpm,
            initial_pins,
            host,
            &Default::default(),
        )
    }

    pub fn from_score_with_graphs(
        workspace_id: impl Into<String>,
        tracks: Vec<InitialTrack>,
        tpqn: u64,
        tempo_milli_bpm: Option<u64>,
        initial_pins: Vec<PinUpsert>,
        host: &PinHost<'_>,
        graphs: &std::collections::BTreeMap<String, crate::GenerationGraphRef>,
    ) -> Result<Self, AppError> {
        if tpqn == 0 {
            return Err(AppError::Rejected("tpqn must be positive".to_owned()));
        }
        if tracks.is_empty() {
            return Err(AppError::Rejected("工程至少需要一条声乐轨".to_owned()));
        }
        let mut track_ids = HashSet::new();
        for track in &tracks {
            if track.id.is_empty()
                || track.id.starts_with("global:")
                || !track_ids.insert(track.id.clone())
            {
                return Err(AppError::Rejected(
                    "轨道 ID 为空、重复或占用了全局前缀".to_owned(),
                ));
            }
        }

        if let Some(id) = graphs.keys().find(|id| !track_ids.contains(*id)) {
            return Err(AppError::TrackNotFound {
                track_id: id.clone(),
            });
        }
        let mut workspace =
            SvsWorkspace::empty(workspace_id.into(), (), SvsExtras::default(), tpqn, None);
        for track in &tracks {
            workspace = workspace
                .add_track(SvsTrack::new(
                    track.id.clone(),
                    TrackKind::Vocal,
                    (),
                    SvsExtras {
                        generation_graph: graphs.get(&track.id).copied(),
                        ..Default::default()
                    },
                ))
                .map_err(map_workspace_error)?;
        }

        for track in &tracks {
            for note in &track.notes {
                if note.start_tick >= note.end_tick {
                    return Err(AppError::Rejected(format!(
                        "音符 {} 的结束必须晚于开始",
                        note.id
                    )));
                }
            }
            if !track.notes.is_empty() {
                let (ops, changes) = insert_ops_and_changes(&track.notes);
                let command = SvsCommand::Batch {
                    batches: vec![(track.id.clone(), ops, changes)],
                    label: "load_score".to_owned(),
                };
                workspace = execute_replay_default(&workspace, &command)
                    .map(|(next, _)| next)
                    .map_err(map_workspace_error)?;
            }
            let track_ref = workspace
                .fetch_track(&track.id)
                .map_err(map_workspace_error)?;
            let mut sorted = track_notes(track_ref);
            sorted.sort_by_key(|note| (note.start_tick, note.id.clone()));
            for pair in sorted.windows(2) {
                if spans_overlap(
                    pair[0].start_tick,
                    pair[0].end_tick,
                    pair[1].start_tick,
                    pair[1].end_tick,
                ) {
                    return Err(AppError::Rejected("载入的音符区间重叠".to_owned()));
                }
            }
        }

        if let Some(milli) = tempo_milli_bpm {
            let command = tempo_batch_at(&workspace, 0, milli)?;
            workspace = execute_replay_default(&workspace, &command)
                .map(|(next, _)| next)
                .map_err(map_workspace_error)?;
        }
        let curve_channels = parhelion::pin_lifecycle::default_curve_channels();
        workspace = apply_initial_pins(&workspace, &initial_pins, host, &curve_channels)?;

        let channel_spec_signatures = crate::channel_spec_signatures_of(&curve_channels);
        Ok(Self {
            history: SvsHistory::new(
                workspace,
                parhelion::history::DEFAULT_CHECKPOINT_INTERVAL,
                parhelion::history::DEFAULT_MAX_EDGES,
            ),
            curve_channels,
            channel_spec_signatures,
        })
    }

    /// 原子横移/拉伸/改音高。重叠、非法跨度、陈旧游标或无效地址整批拒绝，零落边。
    pub fn retime_notes(
        &mut self,
        expected: HistoryPin,
        edits: Vec<NoteRetime>,
    ) -> Result<EditOutcome, AppError> {
        self.ensure_current(expected)?;
        if edits.is_empty() {
            return Ok(EditOutcome {
                history_pin: expected,
                changed: false,
            });
        }
        unique_addresses(
            &edits
                .iter()
                .map(|edit| (edit.track_id.clone(), edit.note_id.clone()))
                .collect::<Vec<_>>(),
        )?;

        let mut track_ids: Vec<String> = Vec::new();
        for edit in &edits {
            self.vocal_track(&edit.track_id)?;
            if !track_ids.contains(&edit.track_id) {
                track_ids.push(edit.track_id.clone());
            }
        }

        let mut batches: Vec<TrackBatch<PinNote, parhelion::pin_lifecycle::PinPayload>> =
            Vec::new();
        for track_id in &track_ids {
            let track = self.vocal_track(track_id)?;
            let original_notes = track_notes(track);
            let mut next_notes = original_notes.clone();
            let mut edited_ids = Vec::new();

            for edit in edits.iter().filter(|edit| &edit.track_id == track_id) {
                let note = next_notes
                    .iter_mut()
                    .find(|note| note.id == edit.note_id)
                    .ok_or_else(|| AppError::NoteNotFound {
                        track_id: track_id.clone(),
                        note_id: edit.note_id.clone(),
                    })?;
                if edit.start_tick >= edit.end_tick {
                    return Err(AppError::Rejected(format!(
                        "音符 {} 的结束必须晚于开始",
                        edit.note_id
                    )));
                }
                note.start_tick = edit.start_tick;
                note.end_tick = edit.end_tick;
                note.pitch = edit.pitch.clone();
                edited_ids.push(edit.note_id.clone());
            }

            for i in 0..next_notes.len() {
                for other in &next_notes[i + 1..] {
                    if spans_overlap(
                        next_notes[i].start_tick,
                        next_notes[i].end_tick,
                        other.start_tick,
                        other.end_tick,
                    ) {
                        return Err(AppError::Rejected(format!(
                            "音符 {} 与 {} 的时间区间重叠",
                            next_notes[i].id, other.id
                        )));
                    }
                }
            }

            // 身份序列同步到稳定时间顺序，保证后续 merge 的相邻性判断符合谱面顺序。
            let position_in_space = |id: &str| {
                track
                    .space
                    .ids
                    .iter()
                    .position(|candidate| candidate == id)
                    .unwrap_or(usize::MAX)
            };
            let mut desired_order: Vec<(u64, usize, String)> = next_notes
                .iter()
                .map(|note| {
                    (
                        note.start_tick,
                        position_in_space(&note.id),
                        note.id.clone(),
                    )
                })
                .collect();
            desired_order.sort();
            let desired_ids: Vec<String> = desired_order.into_iter().map(|(_, _, id)| id).collect();

            let mut sim_ids = track.space.ids.clone();
            let mut move_ops = Vec::new();
            for (index, id) in desired_ids.iter().enumerate() {
                let current = sim_ids
                    .iter()
                    .position(|candidate| candidate == id)
                    .ok_or_else(|| {
                        AppError::InvariantViolation(format!("音符 {id} 缺失于身份空间"))
                    })?;
                if current != index {
                    let after_id = if index == 0 {
                        None
                    } else {
                        Some(desired_ids[index - 1].clone())
                    };
                    sim_ids.remove(current);
                    sim_ids.insert(index, id.clone());
                    move_ops.push(Op::Move {
                        id: id.clone(),
                        after_id,
                    });
                }
            }

            let mut ops = move_ops;
            let mut elements = Vec::new();
            let mut span_snapshot = Vec::new();
            for note_id in &edited_ids {
                let before = original_notes
                    .iter()
                    .find(|note| &note.id == note_id)
                    .ok_or_else(|| {
                        AppError::InvariantViolation(format!("编辑前未找到音符 {note_id}"))
                    })?;
                let after = next_notes
                    .iter()
                    .find(|note| &note.id == note_id)
                    .ok_or_else(|| {
                        AppError::InvariantViolation(format!("编辑后未找到音符 {note_id}"))
                    })?;
                if before.start_tick != after.start_tick || before.end_tick != after.end_tick {
                    ops.push(Op::Retime {
                        id: note_id.clone(),
                        old_span: span(before.start_tick, before.end_tick),
                        new_span: span(after.start_tick, after.end_tick),
                    });
                    span_snapshot.push((
                        note_id.clone(),
                        Delta::Upsert((tick_coord(after.start_tick), tick_coord(after.end_tick))),
                    ));
                }
                if before != after {
                    elements.push((
                        note_id.clone(),
                        Delta::Upsert(TrackElement::Content(after.clone())),
                    ));
                }
            }
            if !ops.is_empty() || !elements.is_empty() {
                batches.push((
                    track_id.clone(),
                    ops,
                    SideChanges {
                        elements,
                        span_snapshot,
                        patches_remove: Vec::new(),
                        patches_add: Vec::new(),
                    },
                ));
            }
        }

        if batches.is_empty() {
            return Ok(EditOutcome {
                history_pin: expected,
                changed: false,
            });
        }
        self.submit(
            expected,
            SvsCommand::Batch {
                batches,
                label: "retime_notes".to_owned(),
            },
            "retime_notes",
        )
    }

    pub fn delete_notes(
        &mut self,
        expected: HistoryPin,
        addresses: Vec<NoteAddress>,
    ) -> Result<EditOutcome, AppError> {
        self.ensure_current(expected)?;
        if addresses.is_empty() {
            return Ok(EditOutcome {
                history_pin: expected,
                changed: false,
            });
        }
        unique_addresses(
            &addresses
                .iter()
                .map(|address| (address.track_id.clone(), address.note_id.clone()))
                .collect::<Vec<_>>(),
        )?;
        let mut batches: Vec<TrackBatch<PinNote, parhelion::pin_lifecycle::PinPayload>> =
            Vec::new();
        for address in &addresses {
            let track = self.vocal_track(&address.track_id)?;
            if note_by_id(track, &address.note_id).is_none() {
                return Err(AppError::NoteNotFound {
                    track_id: address.track_id.clone(),
                    note_id: address.note_id.clone(),
                });
            }
            if let Some((_, _, changes)) = batches
                .iter_mut()
                .find(|(id, _, _)| id == &address.track_id)
            {
                changes
                    .elements
                    .push((address.note_id.clone(), Delta::Delete));
                changes
                    .span_snapshot
                    .push((address.note_id.clone(), Delta::Delete));
            } else {
                batches.push((
                    address.track_id.clone(),
                    Vec::new(),
                    SideChanges {
                        elements: vec![(address.note_id.clone(), Delta::Delete)],
                        span_snapshot: vec![(address.note_id.clone(), Delta::Delete)],
                        patches_remove: Vec::new(),
                        patches_add: Vec::new(),
                    },
                ));
            }
        }
        for (track_id, ops, _) in &mut batches {
            for address in addresses
                .iter()
                .filter(|address| &address.track_id == track_id)
            {
                ops.push(Op::Delete {
                    id: address.note_id.clone(),
                });
            }
        }
        self.submit(
            expected,
            SvsCommand::Batch {
                batches,
                label: "delete_notes".to_owned(),
            },
            "delete_notes",
        )
    }

    pub fn split_note(
        &mut self,
        expected: HistoryPin,
        track_id: &str,
        note_id: &str,
        new_id: &str,
        at_tick: u64,
    ) -> Result<EditOutcome, AppError> {
        self.ensure_current(expected)?;
        self.run_gesture_request(
            expected,
            &GestureRequest::Split {
                track_id: track_id.to_owned(),
                note_id: note_id.to_owned(),
                new_id: new_id.to_owned(),
                at_tick,
            },
        )
    }

    pub fn merge_notes(
        &mut self,
        expected: HistoryPin,
        track_id: &str,
        note_ids: Vec<String>,
    ) -> Result<EditOutcome, AppError> {
        self.ensure_current(expected)?;
        self.run_gesture_request(
            expected,
            &GestureRequest::Merge {
                track_id: track_id.to_owned(),
                note_ids,
            },
        )
    }

    /// 跨轨拖动一个音符：源轨删除与目标轨插入经同一原子批提交，只落一条边。
    pub fn drag_note_across(
        &mut self,
        expected: HistoryPin,
        request: &GestureRequest,
    ) -> Result<EditOutcome, AppError> {
        self.ensure_current(expected)?;
        if !matches!(request, GestureRequest::DragAcross { .. }) {
            return Err(AppError::Rejected("需要 DragAcross 手势输入".to_owned()));
        }
        self.run_gesture_request(expected, request)
    }

    fn run_gesture_request(
        &mut self,
        expected: HistoryPin,
        request: &GestureRequest,
    ) -> Result<EditOutcome, AppError> {
        self.ensure_current(expected)?;
        let gesture = request.to_gesture();
        let label = gesture.label();
        let (command, _) =
            plan_gesture(&self.history.present, &gesture).map_err(AppError::Gesture)?;
        self.submit(expected, command, label)
    }

    /// 纯函数预演手势在「当前工作区」上的结果与手调检查；不改 History、不落边。
    pub fn preview_gesture(
        &self,
        request: &GestureRequest,
        host: &PinHost<'_>,
    ) -> Result<GesturePreview, AppError> {
        let track_id = request.primary_track_id().to_owned();
        let source_track = self
            .history
            .present
            .fetch_track(&track_id)
            .map_err(map_workspace_error)?;
        let pins_before = source_track.patches.len();
        let (next_ws, report) = apply_gesture(&self.history.present, &request.to_gesture())
            .map_err(map_gesture_failure)?;
        let pins_after = inspect_workspace_pins(&next_ws, &track_id, host, &self.curve_channels)?;
        let moved_pin_count = match report {
            GestureReport::Merge(report) => report.moved_pins.len(),
            _ => 0,
        };
        let non_effective_pins_after = pins_after
            .pins
            .iter()
            .filter(|pin| pin.status != PinStatus::Effective)
            .count();
        Ok(GesturePreview {
            track_id,
            pins_before,
            issues_after: pins_after.issues.len(),
            non_effective_pins_after,
            moved_pin_count,
            check_passed_after: pins_after.track_passed,
            pins_after,
        })
    }

    /// 通过同一 History 写入全局速度轨 tick 0 的速度事件（120 BPM = 120_000）。
    ///
    /// 非零 tick 变速使用 [`Self::set_tempo_at_milli_bpm`]。
    pub fn set_tempo_milli_bpm(
        &mut self,
        expected: HistoryPin,
        milli_bpm: u64,
    ) -> Result<EditOutcome, AppError> {
        self.set_tempo_at_milli_bpm(expected, 0, milli_bpm)
    }

    /// 生成一个不在当前物化身份空间 `seen`（含当前路径已删除 ID 墓碑）中的音符 ID。
    pub fn next_available_note_id(&self, track_id: &str, stem: &str) -> Result<String, AppError> {
        let track = self.vocal_track(track_id)?;
        let base = if stem.trim().is_empty() { "note" } else { stem };
        let mut n = 1u64;
        loop {
            let candidate = format!("{base}_{n}");
            if !track.space.seen.contains(&candidate) && !track.space.ids.contains(&candidate) {
                return Ok(candidate);
            }
            n = n.checked_add(1).ok_or_else(|| {
                AppError::InvariantViolation("note id counter overflow".to_owned())
            })?;
        }
    }

    /// 生成一个未出现在工程已见轨道 ID 中的新声乐轨 ID。
    pub fn next_available_track_id(&self, stem: &str) -> String {
        let base = if stem.trim().is_empty() {
            "vocal"
        } else {
            stem
        };
        let mut n = 1u64;
        loop {
            let candidate = format!("{base}_{n}");
            if !self.history.present.seen_track_ids.contains(&candidate) {
                return candidate;
            }
            n += 1;
        }
    }

    pub fn history_nodes(&self) -> Vec<HistoryNodeView> {
        self.history
            .nodes
            .iter()
            .map(|(id, node)| HistoryNodeView {
                pin: HistoryPin::new(*id),
                parent: node.parent.map(HistoryPin::new),
                label: node.label.clone(),
                has_checkpoint: node.checkpoint.is_some(),
            })
            .collect()
    }

    pub fn tip_pin(&self) -> HistoryPin {
        HistoryPin::new(self.history.seq)
    }

    pub fn root_pin(&self) -> HistoryPin {
        HistoryPin::new(self.history.root_seq)
    }

    /// 只读物化某个历史节点的工程快照，不移动当前游标。
    pub fn snapshot_at(&self, pin: HistoryPin) -> Result<crate::SessionSnapshot, AppError> {
        if !self.history.nodes.iter().any(|(id, _)| *id == pin.value()) {
            return Err(AppError::Rejected("历史节点不存在".to_owned()));
        }
        let workspace = self
            .history
            .state_at(pin.value(), execute_replay_default)
            .map_err(map_history_error)?;
        Ok(project_snapshot(
            &workspace,
            pin,
            pin.value() > self.history.root_seq,
            pin.value() < self.history.seq,
        ))
    }

    /// 把游标移到已存在的历史节点（不新增历史边）。仍要求调用方给出当前游标。
    pub fn jump_to(
        &mut self,
        expected: HistoryPin,
        target: HistoryPin,
    ) -> Result<EditOutcome, AppError> {
        self.ensure_current(expected)?;
        if !self
            .history
            .nodes
            .iter()
            .any(|(id, _)| *id == target.value())
        {
            return Err(AppError::Rejected("历史节点不存在".to_owned()));
        }
        let next = self
            .history
            .move_cursor(target.value(), execute_replay_default)
            .map_err(map_history_error)?;
        let changed = next.cursor != self.history.cursor;
        self.history = next;
        Ok(EditOutcome {
            history_pin: self.history_pin(),
            changed,
        })
    }
}
