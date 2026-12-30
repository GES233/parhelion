use num_bigint::BigInt;
use parhelion::{
    editing::{
        command::execute_replay_default,
        track::{DeadReason, Delta, SideChanges, TrackElement, TrackError, TrackKind},
        workspace::WorkspaceError,
    },
    gestures::{Gesture, GestureReport, MergeReport, MovedPin, plan_gesture, run_gesture},
    history::HistoryError,
    phonology::phonology_ref::SegmentRef,
    pin::{PinNote, describe, payload_schema},
    pin_lifecycle::{
        CheckIssue, CheckOutcome, CheckStage, LifecycleError, LoweredPayload, PinBase, PinPayload,
        ProbeInput, RepatchItemResult, RepatchItemStatus, SegmentDuration, SvsCommand, SvsExtras,
        SvsHistory, SvsTrack, SvsWorkspace, checked_probe_track, derive_base, mk_svs_patch,
        pin_channel, run_repatch, track_notes,
    },
    pitch::Pitch,
    temporal::{anchor::Anchor, coord::Coord, op::Op},
};

const TRACK_ID: &str = "lead";
const CHECKPOINT_INTERVAL: u64 = 4;
const MAX_EDGES: u64 = 100;

fn coord(value: i64) -> Coord {
    Coord::from_integer(BigInt::from(value))
}

fn note(
    id: &str,
    start_tick: u64,
    end_tick: u64,
    pitch: i64,
    lyric: &str,
    melisma_flag: bool,
) -> PinNote {
    PinNote {
        id: id.to_owned(),
        start_tick,
        end_tick,
        pitch: Pitch::Midi(coord(pitch)),
        lyric: Some(lyric.to_owned()),
        explicit_phonemes: None,
        melisma_flag,
    }
}

fn segment(member: u64) -> SegmentRef {
    SegmentRef {
        unit: "n1".to_owned(),
        member,
        index: 0,
    }
}

fn score_pitch_payload() -> PinPayload {
    PinPayload::ScorePitchV2(vec![
        (BigInt::from(60), Pitch::Midi(coord(65))),
        (BigInt::from(180), Pitch::Midi(coord(67))),
    ])
}

fn duration_payload(member: u64) -> PinPayload {
    PinPayload::PhonemeDurationV2(vec![SegmentDuration {
        segment: segment(member),
        duration_tick: BigInt::from(96),
    }])
}

/// 测试宿主的稳定摘要夹具。长度前缀保证字段边界不靠分隔符猜测。
fn encode_text(value: &str) -> String {
    format!("{}:{value}", value.len())
}

fn encode_optional_text(value: &Option<String>) -> String {
    match value {
        Some(value) => format!("some:{}", encode_text(value)),
        None => "none".to_owned(),
    }
}

fn encode_phonemes(value: &Option<Vec<(String, String)>>) -> String {
    let Some(items) = value else {
        return "none".to_owned();
    };
    let mut encoded = format!("some:{}", items.len());
    for (language, phoneme) in items {
        encoded.push(':');
        encoded.push_str(&encode_text(language));
        encoded.push(',');
        encoded.push_str(&encode_text(phoneme));
    }
    encoded
}

fn stable_digest(base: &PinBase) -> String {
    match base {
        PinBase::ScoreRegionV1(region) => format!(
            "score-region-v1|{}|{}|{}",
            encode_text(&region.track_id),
            encode_text(&region.note_id),
            encode_text(&region.coordinates),
        ),
        PinBase::PhonemeCorrespondenceV1(base) => {
            let mut encoded = format!(
                "phoneme-correspondence-v1|{}|{}|{}|{}|{}",
                encode_text(&base.track_id),
                encode_text(&base.note_id),
                encode_text(&base.unit_head),
                encode_optional_text(&base.phonology_digest),
                base.members.len(),
            );
            for member in &base.members {
                encoded.push('|');
                encoded.push_str(&encode_text(&member.note_id));
                encoded.push('|');
                encoded.push_str(&encode_optional_text(&member.lyric));
                encoded.push('|');
                encoded.push_str(&encode_phonemes(&member.phonemes));
            }
            encoded
        }
    }
}

fn split_note_phonemes(note_id: &str) -> Option<Vec<String>> {
    match note_id {
        "n1" => Some(vec!["l".to_owned(), "i".to_owned()]),
        "n1b" => Some(vec!["i".to_owned()]),
        _ => None,
    }
}

fn history_root() -> SvsHistory {
    let workspace = SvsWorkspace::empty(
        "vertical-slice".to_owned(),
        (),
        SvsExtras::default(),
        480,
        None,
    );
    let track = SvsTrack::new(
        TRACK_ID.to_owned(),
        TrackKind::Vocal,
        (),
        SvsExtras::default(),
    );
    let workspace = workspace.add_track(track).unwrap();
    assert_eq!(workspace.edit_version, 1);
    SvsHistory::new(workspace, CHECKPOINT_INTERVAL, MAX_EDGES)
}

fn history_track(history: &SvsHistory) -> &SvsTrack {
    history.present.fetch_track(TRACK_ID).unwrap()
}

/// 共享前置：vocal 轨上插入一条 tick 0..480 的音符 n1。
fn inserted_history() -> (SvsHistory, PinNote) {
    let root = history_root();
    assert_eq!((root.seq, root.cursor), (0, 0));
    let original = note("n1", 0, 480, 60, "la", false);
    let insert = SvsCommand::Batch {
        batches: vec![(
            TRACK_ID.to_owned(),
            vec![Op::Insert {
                id: "n1".to_owned(),
                after_id: None,
            }],
            SideChanges {
                elements: vec![(
                    "n1".to_owned(),
                    Delta::Upsert(TrackElement::Content(original.clone())),
                )],
                span_snapshot: vec![("n1".to_owned(), Delta::Upsert((coord(0), coord(480))))],
                patches_remove: Vec::new(),
                patches_add: Vec::new(),
            },
        )],
        label: "InsertNote".to_owned(),
    };
    let inserted = root
        .run(
            execute_replay_default,
            &insert,
            Some(root.cursor),
            Some("insert_note".to_owned()),
        )
        .unwrap();
    assert_eq!(
        (inserted.seq, inserted.cursor, inserted.present.edit_version),
        (1, 1, 2)
    );
    assert_eq!(
        track_notes(history_track(&inserted)),
        vec![original.clone()]
    );
    assert_eq!(history_track(&inserted).space.version, 1);
    (inserted, original)
}

#[test]
fn vertical_slice_insert_edit_split_undo_redo_mount_conflict_repatch() {
    // 0. 宿主先有 vocal 轨。它属于初始夹具，之后的每次写入都只经同一 SvsHistory。
    //    1. insert 由 inserted_history 完成，并已检查插入后的 History 与音符。
    let (inserted, original) = inserted_history();

    // 2. edit：改音高和歌词，保留 n1 的身份与 span。
    let edited_note = PinNote {
        pitch: Pitch::Midi(coord(62)),
        lyric: Some("li".to_owned()),
        ..original
    };
    let edit = SvsCommand::Batch {
        batches: vec![(
            TRACK_ID.to_owned(),
            Vec::new(),
            SideChanges {
                elements: vec![(
                    "n1".to_owned(),
                    Delta::Upsert(TrackElement::Content(edited_note.clone())),
                )],
                span_snapshot: Vec::new(),
                patches_remove: Vec::new(),
                patches_add: Vec::new(),
            },
        )],
        label: "EditNote".to_owned(),
    };
    let edited = inserted
        .run(
            execute_replay_default,
            &edit,
            Some(inserted.cursor),
            Some("edit_note".to_owned()),
        )
        .unwrap();
    assert_eq!(
        (edited.seq, edited.cursor, edited.present.edit_version),
        (2, 2, 3)
    );
    assert_eq!(
        track_notes(history_track(&edited)),
        vec![edited_note.clone()]
    );
    assert_eq!(history_track(&edited).space.version, 1);

    // 3. split：n1 保留左半身份，右半 n1b 自动成为 melisma 接续。
    let split = Gesture::SplitNote {
        track_id: TRACK_ID.to_owned(),
        note_id: "n1".to_owned(),
        new_id: "n1b".to_owned(),
        at_tick: 240,
    };
    let split_history = run_gesture(&edited, &split, Some(edited.cursor)).unwrap();
    assert_eq!(
        (
            split_history.seq,
            split_history.cursor,
            split_history.present.edit_version
        ),
        (3, 3, 4)
    );
    assert_eq!(
        split_history.nodes[3].1.label.as_deref(),
        Some("split_note")
    );
    let left = PinNote {
        end_tick: 240,
        ..edited_note.clone()
    };
    let right = PinNote {
        id: "n1b".to_owned(),
        start_tick: 240,
        melisma_flag: true,
        ..edited_note.clone()
    };
    let split_track = history_track(&split_history);
    assert_eq!(track_notes(split_track), vec![left, right]);
    assert_eq!(split_track.space.ids, ["n1", "n1b"]);
    assert_eq!(split_track.space.version, 2);
    assert!(split_track.patches.is_empty());

    // 4. undo/redo：间隔为 4，所以这三步没有中间 checkpoint，必须从根重放命令。
    let undone = split_history.undo(execute_replay_default).unwrap();
    assert_eq!((undone.seq, undone.cursor), (3, 2));
    assert_eq!(undone.present, edited.present);
    assert_eq!(
        track_notes(history_track(&undone)),
        vec![edited_note.clone()]
    );
    let redone = undone.redo(execute_replay_default).unwrap();
    assert_eq!((redone.seq, redone.cursor), (3, 3));
    assert_eq!(redone.present, split_history.present);
    assert_eq!(
        track_notes(history_track(&redone)),
        track_notes(split_track)
    );

    // 5. mount pin：右子挂两个 payload。底料摘要和锚点都由测试宿主显式提供。
    let redone_track = history_track(&redone);
    let redone_notes = track_notes(redone_track);
    let anchor_version = redone_track.space.version;
    let score_pitch_desc = describe(payload_schema::SCORE_PITCH_V2).expect("known schema");
    let phoneme_duration_desc =
        describe(payload_schema::PHONEME_DURATION_V2).expect("known schema");
    let pitch_base = derive_base(
        TRACK_ID,
        &redone_notes,
        None,
        None,
        "n1b",
        &score_pitch_desc,
    )
    .unwrap();
    let duration_base = derive_base(
        TRACK_ID,
        &redone_notes,
        None,
        None,
        "n1b",
        &phoneme_duration_desc,
    )
    .unwrap();
    let old_pitch_digest = stable_digest(&pitch_base);
    let old_duration_digest = stable_digest(&duration_base);
    let pitch_v1 = mk_svs_patch(
        "pitch_v1",
        TRACK_ID,
        "n1b",
        pin_channel::PITCH,
        &old_pitch_digest,
        score_pitch_payload(),
        anchor_version,
    );
    let duration_v1 = mk_svs_patch(
        "duration_v1",
        TRACK_ID,
        "n1b",
        pin_channel::DURATION,
        &old_duration_digest,
        duration_payload(1),
        anchor_version,
    );
    let attach = SvsCommand::AttachPatches {
        patches: vec![pitch_v1.clone(), duration_v1.clone()],
        label: "MountPins".to_owned(),
    };
    let mounted = redone
        .run(
            execute_replay_default,
            &attach,
            Some(redone.cursor),
            Some("mount_pins".to_owned()),
        )
        .unwrap();
    assert_eq!(
        (mounted.seq, mounted.cursor, mounted.present.edit_version),
        (4, 4, 4)
    );
    assert!(mounted.nodes[4].1.checkpoint.is_some());
    let mounted_track = history_track(&mounted);
    assert_eq!(
        mounted_track
            .patches
            .iter()
            .map(|patch| patch.pid())
            .collect::<Vec<_>>(),
        ["pitch_v1", "duration_v1"]
    );
    assert_eq!(mounted_track.patches, [pitch_v1, duration_v1]);
    assert_eq!(mounted.present.next_patch_seq, 2);
    assert_eq!(mounted_track.seen_patch_ids, ["pitch_v1", "duration_v1"]);
    assert!(
        mounted_track
            .patches
            .iter()
            .all(|patch| patch.aligned_in(&mounted_track.space))
    );

    // 挂载后的 probe 通过；lowering 以 n1b 的起点 240 平移 score 点。
    let ready = checked_probe_track(
        &stable_digest,
        mounted_track,
        None,
        None,
        &ProbeInput::default(),
    );
    let CheckOutcome::Passed(lowered) = &ready else {
        panic!("mounted pins should pass: {ready:?}");
    };
    assert_eq!(
        lowered.pitch(),
        vec![(
            "n1b".to_owned(),
            LoweredPayload::PitchPoints(vec![
                (BigInt::from(300), Pitch::Midi(coord(65))),
                (BigInt::from(420), Pitch::Midi(coord(67))),
            ]),
        )]
    );
    assert_eq!(
        lowered.duration(),
        vec![(
            "n1b".to_owned(),
            LoweredPayload::PhonemeDuration(vec![(BigInt::from(0), BigInt::from(96))]),
        )]
    );
    assert!(lowered.pitch_offset().is_empty());

    // 6. merge 吸收带 pin 的 n1b：transport 只把锚点机械改为 n1，不重签底料。
    let merge = Gesture::MergeNotes {
        track_id: TRACK_ID.to_owned(),
        note_ids: vec!["n1".to_owned(), "n1b".to_owned()],
    };
    let (_, report) = plan_gesture(&mounted.present, &merge).unwrap();
    assert_eq!(
        report,
        GestureReport::Merge(MergeReport {
            moved_pins: vec![
                MovedPin {
                    patch_id: "pitch_v1".to_owned(),
                    channel: pin_channel::PITCH.to_owned(),
                    from_note_id: "n1b".to_owned(),
                    note_id: "n1".to_owned(),
                },
                MovedPin {
                    patch_id: "duration_v1".to_owned(),
                    channel: pin_channel::DURATION.to_owned(),
                    from_note_id: "n1b".to_owned(),
                    note_id: "n1".to_owned(),
                },
            ],
        })
    );
    let merged = run_gesture(&mounted, &merge, Some(mounted.cursor)).unwrap();
    assert_eq!(
        (merged.seq, merged.cursor, merged.present.edit_version),
        (5, 5, 5)
    );
    assert_eq!(merged.nodes[5].1.label.as_deref(), Some("merge_notes"));
    assert!(merged.nodes[5].1.checkpoint.is_none());
    let merged_track = history_track(&merged);
    assert_eq!(track_notes(merged_track), vec![edited_note.clone()]);
    assert_eq!(merged_track.space.ids, ["n1"]);
    assert_eq!(merged_track.space.version, 3);
    assert_eq!(merged_track.dead_patches, []);
    assert_eq!(
        merged_track
            .patches
            .iter()
            .map(|patch| patch.pid())
            .collect::<Vec<_>>(),
        ["pitch_v1", "duration_v1"]
    );
    for (patch, old_digest) in merged_track
        .patches
        .iter()
        .zip([&old_pitch_digest, &old_duration_digest])
    {
        assert!(matches!(
            &patch.anchor,
            Anchor::Ordinal(ordinal)
                if ordinal.refs == ["n1"] && ordinal.at_version == merged_track.space.version
        ));
        assert_eq!(&patch.base_digest, old_digest);
    }
    assert_eq!(merged_track.patches[0].payload, score_pitch_payload());
    assert_eq!(merged_track.patches[1].payload, duration_payload(1));

    // 冲突必须同时显式报告：duration lowering 失败，且两个 pin 的旧底料都不再成立。
    let conflict = checked_probe_track(
        &stable_digest,
        merged_track,
        None,
        None,
        &ProbeInput::default(),
    );
    let expected_conflict = CheckOutcome::Failed(vec![
        CheckIssue {
            stage: CheckStage::Pin,
            track_id: TRACK_ID.to_owned(),
            patch_id: None,
            note_id: None,
            channel: None,
            reason: LifecycleError::SegmentRefMismatch {
                note_id: "n1".to_owned(),
                reference: segment(1),
            },
        },
        CheckIssue {
            stage: CheckStage::Probe,
            track_id: TRACK_ID.to_owned(),
            patch_id: Some("pitch_v1".to_owned()),
            note_id: Some("n1".to_owned()),
            channel: Some(pin_channel::PITCH.to_owned()),
            reason: LifecycleError::BaseChanged,
        },
        CheckIssue {
            stage: CheckStage::Probe,
            track_id: TRACK_ID.to_owned(),
            patch_id: Some("duration_v1".to_owned()),
            note_id: Some("n1".to_owned()),
            channel: Some(pin_channel::DURATION.to_owned()),
            reason: LifecycleError::BaseChanged,
        },
    ]);
    assert_eq!(conflict, expected_conflict);

    // 7. repatch：score pin 保留重签；duration pin 先机械重定向到新 member，再重签。
    let targets = vec![
        ("pitch_v1".to_owned(), "pitch_v2".to_owned()),
        ("duration_v1".to_owned(), "duration_v2".to_owned()),
    ];
    let (repatched, plan) = run_repatch(
        &stable_digest,
        &merged,
        TRACK_ID,
        None,
        None,
        &split_note_phonemes,
        &targets,
        merged.cursor,
    )
    .unwrap();
    assert_eq!(
        plan.discards,
        ["pitch_v1".to_owned(), "duration_v1".to_owned()]
    );
    assert_eq!(
        plan.results,
        vec![
            RepatchItemResult {
                patch_id: "pitch_v1".to_owned(),
                status: RepatchItemStatus::Repatched(false),
            },
            RepatchItemResult {
                patch_id: "duration_v1".to_owned(),
                status: RepatchItemStatus::Repatched(true),
            },
        ]
    );
    assert_eq!(plan.attaches.len(), 2);
    let merged_notes = track_notes(merged_track);
    let fresh_pitch_base =
        derive_base(TRACK_ID, &merged_notes, None, None, "n1", &score_pitch_desc).unwrap();
    let fresh_duration_base = derive_base(
        TRACK_ID,
        &merged_notes,
        None,
        None,
        "n1",
        &phoneme_duration_desc,
    )
    .unwrap();
    assert_eq!(plan.attaches[0].pid(), "pitch_v2");
    assert_eq!(
        plan.attaches[0].base_digest,
        stable_digest(&fresh_pitch_base)
    );
    assert_eq!(plan.attaches[0].payload, score_pitch_payload());
    assert_eq!(plan.attaches[0].anchor, merged_track.patches[0].anchor);
    assert_eq!(plan.attaches[1].pid(), "duration_v2");
    assert_eq!(
        plan.attaches[1].base_digest,
        stable_digest(&fresh_duration_base)
    );
    assert_eq!(plan.attaches[1].payload, duration_payload(0));
    assert_eq!(plan.attaches[1].anchor, merged_track.patches[1].anchor);
    assert_eq!(
        (
            repatched.seq,
            repatched.cursor,
            repatched.present.edit_version
        ),
        (6, 6, 5)
    );
    assert_eq!(repatched.nodes[6].1.label.as_deref(), Some("repatch"));
    assert!(repatched.nodes[6].1.checkpoint.is_none());
    let repatched_track = history_track(&repatched);
    assert_eq!(repatched_track.patches, plan.attaches);
    assert_eq!(
        repatched_track
            .dead_patches
            .iter()
            .map(|(patch, reason)| (patch.pid(), reason))
            .collect::<Vec<_>>(),
        [
            (
                "pitch_v1".to_owned(),
                &DeadReason::Discarded("repatch".to_owned())
            ),
            (
                "duration_v1".to_owned(),
                &DeadReason::Discarded("repatch".to_owned())
            ),
        ]
    );
    assert_eq!(
        repatched_track.seen_patch_ids,
        ["pitch_v1", "duration_v1", "pitch_v2", "duration_v2"]
    );
    assert_eq!(repatched.present.next_patch_seq, 4);

    let fixed = checked_probe_track(
        &stable_digest,
        repatched_track,
        None,
        None,
        &ProbeInput::default(),
    );
    let CheckOutcome::Passed(lowered) = &fixed else {
        panic!("explicitly repatched pins should pass: {fixed:?}");
    };
    assert_eq!(
        lowered.pitch(),
        vec![(
            "n1".to_owned(),
            LoweredPayload::PitchPoints(vec![
                (BigInt::from(60), Pitch::Midi(coord(65))),
                (BigInt::from(180), Pitch::Midi(coord(67))),
            ]),
        )]
    );
    assert_eq!(
        lowered.duration(),
        vec![(
            "n1".to_owned(),
            LoweredPayload::PhonemeDuration(vec![(BigInt::from(0), BigInt::from(96))]),
        )]
    );

    // repatch 是一步历史：撤销恢复冲突与两条旧 pin，重做必须重放命令而非只拿 checkpoint。
    let undone_repatch = repatched.undo(execute_replay_default).unwrap();
    assert_eq!((undone_repatch.seq, undone_repatch.cursor), (6, 5));
    assert_eq!(undone_repatch.present, merged.present);
    assert_eq!(
        checked_probe_track(
            &stable_digest,
            history_track(&undone_repatch),
            None,
            None,
            &ProbeInput::default(),
        ),
        expected_conflict
    );
    let redone_repatch = undone_repatch.redo(execute_replay_default).unwrap();
    assert_eq!((redone_repatch.seq, redone_repatch.cursor), (6, 6));
    assert_eq!(redone_repatch.present, repatched.present);
    let restored = redone_repatch
        .to_snapshot()
        .restore(execute_replay_default)
        .unwrap();
    assert_eq!(restored, redone_repatch);
    assert_eq!(
        redone_repatch
            .state_at(redone_repatch.cursor, execute_replay_default)
            .unwrap(),
        redone_repatch.present
    );

    // 失败隔离：stale history_pin、已死亡 ID、以及提交期 ID 冲突都不改变当前历史。
    let before_failures = redone_repatch.clone();
    let stale_target = vec![("pitch_v2".to_owned(), "pitch_stale".to_owned())];
    assert_eq!(
        run_repatch(
            &stable_digest,
            &redone_repatch,
            TRACK_ID,
            None,
            None,
            &split_note_phonemes,
            &stale_target,
            5,
        ),
        Err(LifecycleError::StalePin {
            expected: 5,
            current: 6,
        })
    );
    let dead_target = vec![("pitch_v1".to_owned(), "pitch_again".to_owned())];
    assert_eq!(
        run_repatch(
            &stable_digest,
            &redone_repatch,
            TRACK_ID,
            None,
            None,
            &split_note_phonemes,
            &dead_target,
            redone_repatch.cursor,
        ),
        Err(LifecycleError::PatchNotAlive("pitch_v1".to_owned()))
    );
    let collision_target = vec![("pitch_v2".to_owned(), "duration_v2".to_owned())];
    assert_eq!(
        run_repatch(
            &stable_digest,
            &redone_repatch,
            TRACK_ID,
            None,
            None,
            &split_note_phonemes,
            &collision_target,
            redone_repatch.cursor,
        ),
        Err(LifecycleError::CommitFailed(HistoryError::ExecFailed(
            WorkspaceError::TrackInvalid(
                TRACK_ID.to_owned(),
                TrackError::DuplicatePatchId("duration_v2".to_owned()),
            ),
        )))
    );
    assert_eq!(redone_repatch, before_failures);
    assert_eq!((redone_repatch.seq, redone_repatch.cursor), (6, 6));
}

#[test]
fn degraded_repatch_reports_the_reason_and_commits_no_edge() {
    let (inserted, _) = inserted_history();
    let inserted_track = history_track(&inserted);
    let notes = track_notes(inserted_track);
    let score_pitch_desc = describe(payload_schema::SCORE_PITCH_V2).expect("known schema");
    let base = derive_base(TRACK_ID, &notes, None, None, "n1", &score_pitch_desc).unwrap();
    let base_digest = stable_digest(&base);
    // 在 480 tick 的 n1 上合法；缩短后的左半只有 240 tick，300 将越界。
    let payload = PinPayload::ScorePitchV2(vec![(BigInt::from(300), Pitch::Midi(coord(64)))]);
    let patch = mk_svs_patch(
        "too_far",
        TRACK_ID,
        "n1",
        pin_channel::PITCH,
        &base_digest,
        payload.clone(),
        inserted_track.space.version,
    );
    let attach = SvsCommand::AttachPatches {
        patches: vec![patch],
        label: "MountFarPin".to_owned(),
    };
    let mounted = inserted
        .run(
            execute_replay_default,
            &attach,
            Some(inserted.cursor),
            Some("mount_far_pin".to_owned()),
        )
        .unwrap();
    assert_eq!((mounted.seq, mounted.cursor), (2, 2));
    assert!(matches!(
        checked_probe_track(
            &stable_digest,
            history_track(&mounted),
            None,
            None,
            &ProbeInput::default(),
        ),
        CheckOutcome::Passed(_)
    ));

    let split = Gesture::SplitNote {
        track_id: TRACK_ID.to_owned(),
        note_id: "n1".to_owned(),
        new_id: "n1b".to_owned(),
        at_tick: 240,
    };
    let shortened = run_gesture(&mounted, &split, Some(mounted.cursor)).unwrap();
    assert_eq!((shortened.seq, shortened.cursor), (3, 3));
    let shortened_track = history_track(&shortened);
    assert_eq!(track_notes(shortened_track)[0].end_tick, 240);
    assert_eq!(shortened_track.patches.len(), 1);
    let alive = &shortened_track.patches[0];
    assert_eq!(alive.pid(), "too_far");
    assert_eq!(alive.payload, payload);
    assert_eq!(alive.base_digest, base_digest);
    assert!(matches!(
        &alive.anchor,
        Anchor::Ordinal(ordinal)
            if ordinal.refs == ["n1"] && ordinal.at_version == shortened_track.space.version
    ));

    let targets = vec![("too_far".to_owned(), "too_far_v2".to_owned())];
    let (unchanged, plan) = run_repatch(
        &stable_digest,
        &shortened,
        TRACK_ID,
        None,
        None,
        &split_note_phonemes,
        &targets,
        shortened.cursor,
    )
    .unwrap();
    assert_eq!(unchanged, shortened);
    assert_eq!(unchanged.nodes.len(), 4);
    assert!(plan.discards.is_empty());
    assert!(plan.attaches.is_empty());
    assert_eq!(
        plan.results,
        vec![RepatchItemResult {
            patch_id: "too_far".to_owned(),
            status: RepatchItemStatus::Degraded(LifecycleError::PitchOffsetOutOfRange {
                note_id: "n1".to_owned(),
                offset: BigInt::from(300),
                span: BigInt::from(240),
            }),
        }]
    );
    assert_eq!(history_track(&unchanged).patches.len(), 1);
    assert_eq!(history_track(&unchanged).seen_patch_ids, ["too_far"]);
}
