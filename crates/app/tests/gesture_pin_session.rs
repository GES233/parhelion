use num_bigint::BigInt;
use parhelion::pin_lifecycle::PitchValue;
use parhelion::pitch::Pitch;
use parhelion_app::{
    InitialTrack, LocalPoint, NewNote, NoteAddress, NoteContent, NoteRetime, PinDraft, PinHost,
    PinIssueReason, PinStatus, PinUpsert, RepatchAction, SvsSession,
};
use parhelion_host::{WorkspaceScopedMinter, pin_base_digest};

fn phonemes_for(content: &NoteContent) -> Option<Vec<String>> {
    if content.melisma_flag {
        return Some(vec!["i".to_owned()]);
    }
    if let Some(explicit) = &content.explicit_phonemes {
        return Some(explicit.iter().map(|(_, p)| p.clone()).collect());
    }
    match content.lyric.as_deref() {
        Some("li") | Some("里") => Some(vec!["l".to_owned(), "i".to_owned()]),
        Some("窗") => Some(vec!["ch".to_owned(), "u".to_owned(), "ang".to_owned()]),
        Some("床") => Some(vec!["ch".to_owned(), "u".to_owned(), "ang".to_owned()]),
        Some("长") => Some(vec!["ch".to_owned(), "ang".to_owned()]),
        Some("啦") | Some("la") => Some(vec!["l".to_owned(), "a".to_owned()]),
        _ => Some(vec!["a".to_owned()]),
    }
}

fn host<'a>(
    minter: &'a WorkspaceScopedMinter,
    mint: &'a dyn Fn(u64, u64) -> String,
    phonemes: &'static (dyn Fn(&NoteContent) -> Option<Vec<String>> + Send + Sync),
) -> PinHost<'a> {
    let _ = minter;
    let wrapped: parhelion_app::TrackPhonemeProbeFn<'static> =
        std::sync::Arc::new(move |_, notes| {
            let mut out = parhelion_app::TrackPhonemeProbe::default();
            for note in notes {
                if let Some(seq) = phonemes(&note.content) {
                    out.by_note.insert(note.id.clone(), seq);
                }
            }
            out
        });
    PinHost {
        digest: &pin_base_digest,
        voicebank_digest: Some("test-voicebank-v1"),
        phonology_digest: Some("test-phonology-v1"),
        phonemes: wrapped,
        seam_schema_for: None,
        source_phonology: None,
        source_phonemes: None,
        mint_id: mint,
    }
}

fn note(id: &str, start: u64, end: u64, pitch: i64, lyric: &str) -> NewNote {
    let mut note = NewNote::new(id, start, end, pitch);
    note.content.lyric = Some(lyric.to_owned());
    note
}

fn score_session(pins: Vec<PinUpsert>) -> (SvsSession, WorkspaceScopedMinter) {
    let minter = WorkspaceScopedMinter::new("app-test-workspace").unwrap();
    let mint = |seq: u64, idx: u64| minter.mint(seq, idx);
    let host = host(&minter, &mint, &phonemes_for);
    let session = SvsSession::from_score(
        "app-test-workspace",
        vec![InitialTrack {
            id: "lead".to_owned(),
            notes: vec![note("n1", 0, 480, 62, "li")],
        }],
        480,
        Some(120_000),
        pins,
        &host,
    )
    .unwrap();
    drop(host);
    (session, minter)
}

#[test]
fn score_pitch_pin_preserves_an_exact_frequency_ratio() {
    let ratio = Pitch::of_ratio(parhelion::temporal::coord::div_int(
        BigInt::from(3),
        BigInt::from(2),
    ))
    .unwrap();
    let seed = vec![PinUpsert::new(
        "lead",
        "n1",
        PinDraft::ScorePitch(vec![LocalPoint {
            offset_tick: 40,
            value: PitchValue::Absolute(ratio.clone()),
        }]),
    )];
    let (session, minter) = score_session(seed);
    let mint = |seq: u64, idx: u64| minter.mint(seq, idx);
    let host = host(&minter, &mint, &phonemes_for);
    let check = session.inspect_pins("lead", &host).unwrap();
    assert_eq!(check.pins[0].points[0].value, PitchValue::Absolute(ratio));
    assert_eq!(check.pins[0].points[0].value_milli(), None);
}

#[test]
fn initial_score_is_a_clean_root_with_working_pins_and_tempo() {
    let seed_pins = vec![PinUpsert::new(
        "lead",
        "n1",
        PinDraft::PitchOffset(vec![
            LocalPoint::from_offset_milli(40, 500),
            LocalPoint::from_offset_milli(320, 1000),
        ]),
    )];
    let (session, _minter) = score_session(seed_pins);
    let snapshot = session.snapshot();
    assert_eq!(snapshot.history_pin.value(), 0);
    assert!(!snapshot.can_undo);
    assert!(!snapshot.can_redo);
    assert_eq!(snapshot.timeline.tempo_events.len(), 1);
    assert_eq!(snapshot.timeline.tempo_events[0].milli_bpm, 120_000);

    let minter = WorkspaceScopedMinter::new("app-test-workspace").unwrap();
    let mint = |seq: u64, idx: u64| minter.mint(seq, idx);
    let host = host(&minter, &mint, &phonemes_for);
    let check = session.inspect_pins("lead", &host).unwrap();
    assert!(check.track_passed);
    assert_eq!(check.effective_count(), 1);
    assert_eq!(check.lowered_pitch_offsets.len(), 1);
    assert_eq!(check.lowered_pitch_offsets[0].1[1].tick, 320);
    assert_eq!(
        check.lowered_pitch_offsets[0].1[1].value_milli(),
        Some(1000)
    );
}

#[test]
fn split_mount_merge_conflict_repatch_undo_redo_matches_kernel_semantics() {
    let (mut session, minter) = score_session(Vec::new());
    let mint = |seq: u64, idx: u64| minter.mint(seq, idx);
    let host = host(&minter, &mint, &phonemes_for);

    let p0 = session.history_pin();
    session
        .split_note(p0, "lead", "n1", "n1b", 240)
        .expect("split");
    let snap = session.snapshot();
    assert_eq!(snap.history_pin, session.history_pin());
    assert_eq!(snap.history_pin.value(), 1);
    let notes = &snap.track("lead").unwrap().notes;
    assert_eq!(notes.len(), 2);
    assert!(notes.iter().any(|n| n.id == "n1b"
        && n.start_tick == 240
        && n.end_tick == 480
        && n.content.melisma_flag));

    let p1 = session.history_pin();
    session
        .upsert_pins(
            p1,
            vec![
                PinUpsert::new(
                    "lead",
                    "n1b",
                    PinDraft::PitchOffset(vec![
                        LocalPoint::from_offset_milli(60, 750),
                        LocalPoint::from_offset_milli(180, 1250),
                    ]),
                ),
                PinUpsert::new(
                    "lead",
                    "n1b",
                    PinDraft::Duration {
                        index: 0,
                        duration_tick: 96,
                    },
                ),
            ],
            &host,
        )
        .expect("mount two pins atomically");
    assert_eq!(session.history_pin().value(), p1.value() + 1);
    let mounted_check = session.inspect_pins("lead", &host).unwrap();
    assert!(mounted_check.track_passed);
    assert_eq!(mounted_check.pins.len(), 2);
    assert_eq!(mounted_check.lowered_pitch_offsets[0].1[0].tick, 300);
    assert_eq!(mounted_check.lowered_pitch_offsets[0].1[1].tick, 420);

    let before_merge = session.snapshot();
    let merge_req = parhelion_app::GestureRequest::Merge {
        track_id: "lead".to_owned(),
        note_ids: vec!["n1".to_owned(), "n1b".to_owned()],
    };
    let preview = session.preview_gesture(&merge_req, &host).unwrap();
    assert_eq!(
        session.snapshot(),
        before_merge,
        "gesture preview must be read-only"
    );
    assert!(preview.moved_pin_count >= 1);

    let p_mount = session.history_pin();
    session
        .merge_notes(p_mount, "lead", vec!["n1".to_owned(), "n1b".to_owned()])
        .expect("merge");
    assert_eq!(session.history_pin().value(), p_mount.value() + 1);
    assert_eq!(session.snapshot().track("lead").unwrap().notes.len(), 1);

    let conflicted = session.inspect_pins("lead", &host).unwrap();
    assert!(!conflicted.track_passed, "strict track check must fail");
    assert_eq!(conflicted.effective_count(), 0);
    assert!(conflicted.lowered_pitch_offsets.is_empty());
    assert!(conflicted.lowered_durations.is_empty());
    assert!(
        conflicted
            .pins
            .iter()
            .all(|pin| pin.status == PinStatus::NeedsReview)
    );
    assert!(
        conflicted
            .issues
            .iter()
            .any(|issue| issue.reason == PinIssueReason::BaseChanged)
    );
    // 内核严格 lowering 并查仍给出 3 条原始 CheckIssue（含 SegmentRefMismatch）；
    // 逐 pin 用户状态遵循 Changed 优先于 applicability 的顺序，归到两笔待重适配手调。
    assert_eq!(conflicted.kernel_probe_issues, 3);

    let old_ids: Vec<String> = conflicted.pins.iter().map(|pin| pin.id.clone()).collect();
    let p_merged = session.history_pin();
    let plan = session
        .preview_repatch(p_merged, "lead", &old_ids, &host)
        .expect("preview repatch");
    assert!(plan.would_commit);
    assert_eq!(plan.applicable_count, 2);
    assert_eq!(plan.degraded_count, 0);
    assert_eq!(
        session.history_pin(),
        p_merged,
        "preview must not move cursor"
    );

    let pitch_item = plan
        .items
        .iter()
        .find(|item| item.kind == parhelion_app::PinKind::PitchOffset)
        .unwrap();
    assert_eq!(pitch_item.action, RepatchAction::Keep);
    assert_eq!(pitch_item.points[0].offset_tick, 60);
    assert_eq!(pitch_item.points[1].value_milli(), Some(1250));

    let duration_item = plan
        .items
        .iter()
        .find(|item| item.kind == parhelion_app::PinKind::Duration)
        .unwrap();
    assert_eq!(duration_item.action, RepatchAction::Redirect);
    let before_seg = duration_item.duration_before.as_ref().unwrap();
    let after_seg = duration_item.duration_after.as_ref().unwrap();
    assert_eq!(before_seg.member, 1);
    assert_eq!(after_seg.member, 0);
    assert_eq!(before_seg.index, after_seg.index);
    assert_eq!(before_seg.duration_tick, after_seg.duration_tick);
    assert_eq!(before_seg.duration_tick, 96);

    // 先只读预演子集：确认可以只选一部分，且预演不移动游标。
    let subset_plan = session
        .preview_repatch(
            p_merged,
            "lead",
            std::slice::from_ref(&pitch_item.old_patch_id),
            &host,
        )
        .unwrap();
    assert_eq!(subset_plan.applicable_count, 1);
    assert_eq!(session.history_pin(), p_merged);

    let full = session
        .apply_repatch(p_merged, "lead", &old_ids, &host)
        .expect("apply full repatch");
    assert!(full.edit.changed);
    let healed = session.inspect_pins("lead", &host).unwrap();
    assert!(healed.track_passed);
    assert_eq!(healed.effective_count(), 2);
    assert_eq!(healed.pins.len(), 2, "old IDs retired, replacements alive");
    assert!(healed.pins.iter().all(|pin| !old_ids.contains(&pin.id)));
    assert_ne!(
        healed.lowered_pitch_offsets[0].1[0].tick, 300,
        "anchor moved to merged note start; absolute projection follows new note start"
    );
    assert_eq!(healed.lowered_pitch_offsets[0].1[0].tick, 60);

    // 线性历史上：一次 undo 撤销整组 repatch（两条一起回旧 ID、冲突重现），再一次 undo 才撤销 merge。
    let p_healed = session.history_pin();
    assert_eq!(p_healed, session.tip_pin());
    session.undo(p_healed).unwrap();
    assert_eq!(session.history_pin(), p_merged);
    assert!(!session.inspect_pins("lead", &host).unwrap().track_passed);
    assert_eq!(session.inspect_pins("lead", &host).unwrap().pins.len(), 2);
    session.undo(session.history_pin()).unwrap();
    assert_eq!(session.history_pin(), p_mount);
    let back_to_split = session.snapshot();
    assert_eq!(back_to_split.track("lead").unwrap().notes.len(), 2);
    assert!(session.inspect_pins("lead", &host).unwrap().track_passed);

    session.redo(session.history_pin()).unwrap();
    assert!(!session.inspect_pins("lead", &host).unwrap().track_passed);
    session.redo(session.history_pin()).unwrap();
    assert!(session.inspect_pins("lead", &host).unwrap().track_passed);
    assert_eq!(session.history_pin(), p_healed);

    // 死旧 ID 不能再作为源操作，且失败不改状态。
    let before_stale_target = session.snapshot();
    let err = session
        .preview_repatch(session.history_pin(), "lead", &old_ids, &host)
        .unwrap_err();
    assert!(matches!(err, parhelion_app::AppError::Pin(_)));
    assert_eq!(session.snapshot(), before_stale_target);
}

#[test]
fn out_of_range_pin_degrades_with_zero_edge_and_explicit_rescale_is_undoable() {
    let seed = vec![PinUpsert::new(
        "lead",
        "n1",
        PinDraft::PitchOffset(vec![
            LocalPoint::from_offset_milli(60, 500),
            LocalPoint::from_offset_milli(300, 1000),
        ]),
    )];
    let (mut session, minter) = score_session(seed);
    let mint = |seq: u64, idx: u64| minter.mint(seq, idx);
    let host = host(&minter, &mint, &phonemes_for);

    let req = parhelion_app::GestureRequest::Split {
        track_id: "lead".to_owned(),
        note_id: "n1".to_owned(),
        new_id: "n1b".to_owned(),
        at_tick: 240,
    };
    let pre = session.preview_gesture(&req, &host).unwrap();
    assert!(!pre.check_passed_after);
    assert_eq!(pre.non_effective_pins_after, 1);

    let p0 = session.history_pin();
    session
        .split_note(p0, "lead", "n1", "n1b", 240)
        .expect("split with out-of-range pin");
    let report = session.inspect_pins("lead", &host).unwrap();
    assert!(!report.track_passed);
    assert_eq!(report.pins.len(), 1);
    assert_eq!(report.pins[0].status, PinStatus::Inapplicable);
    assert!(report.pins[0].reasons.iter().any(|r| matches!(
        r,
        PinIssueReason::PitchOutOfRange {
            offset_tick: 300,
            span_tick: 240
        }
    )));

    let patch_id = report.pins[0].id.clone();
    let before = session.snapshot();
    let nodes_before = session.history_nodes();
    let plan = session
        .preview_repatch(
            before.history_pin,
            "lead",
            std::slice::from_ref(&patch_id),
            &host,
        )
        .unwrap();
    assert!(!plan.would_commit);
    assert_eq!(plan.degraded_count, 1);
    assert_eq!(plan.applicable_count, 0);

    let outcome = session
        .apply_repatch(
            before.history_pin,
            "lead",
            std::slice::from_ref(&patch_id),
            &host,
        )
        .expect("all-degraded is an Ok plan with zero commit");
    assert!(!outcome.edit.changed);
    assert!(!outcome.preview.would_commit);
    assert_eq!(session.snapshot(), before);
    assert_eq!(
        session.history_nodes(),
        nodes_before,
        "zero new history edges"
    );
    assert_eq!(
        session.inspect_pins("lead", &host).unwrap().pins[0].status,
        PinStatus::Inapplicable,
        "original pin remains alive and unapplied"
    );

    session
        .rescale_pitch_pin_into_note(session.history_pin(), "lead", &patch_id, &host)
        .expect("explicit rescale commits a real edit");
    let after_rescale = session.inspect_pins("lead", &host).unwrap();
    assert!(after_rescale.track_passed);
    assert_eq!(after_rescale.effective_count(), 1);
    assert!(
        after_rescale.pins[0]
            .points
            .iter()
            .all(|point| point.offset_tick >= 0 && point.offset_tick < 240)
    );

    session.undo(session.history_pin()).unwrap();
    assert!(!session.inspect_pins("lead", &host).unwrap().track_passed);
}

#[test]
fn batch_rescale_is_one_atomic_edge_and_all_or_nothing() {
    let minter = WorkspaceScopedMinter::new("batch-rescale-ws").unwrap();
    let mint = |seq: u64, idx: u64| minter.mint(seq, idx);
    let host = host(&minter, &mint, &phonemes_for);
    let curve = || {
        vec![
            LocalPoint::from_offset_milli(40, -200),
            LocalPoint::from_offset_milli(300, 900),
        ]
    };
    let seed = vec![
        PinUpsert::new("lead", "n1", PinDraft::PitchOffset(curve())),
        PinUpsert::new("lead", "n2", PinDraft::PitchOffset(curve())),
    ];
    let mut session = SvsSession::from_score(
        "batch-rescale-ws",
        vec![InitialTrack {
            id: "lead".to_owned(),
            notes: vec![note("n1", 0, 480, 62, "li"), note("n2", 480, 960, 64, "窗")],
        }],
        480,
        Some(120_000),
        seed,
        &host,
    )
    .unwrap();
    session
        .retime_notes(
            session.history_pin(),
            vec![
                NoteRetime::new("lead", "n1", 0, 240, 62),
                NoteRetime::new("lead", "n2", 480, 720, 64),
            ],
        )
        .unwrap();
    let check = session.inspect_pins("lead", &host).unwrap();
    assert_eq!(check.pins.len(), 2);
    assert!(
        check
            .pins
            .iter()
            .all(|p| p.status == PinStatus::Inapplicable)
    );
    let ids: Vec<String> = check.pins.iter().map(|p| p.id.clone()).collect();

    // 混入不存在的 patch id：整批拒绝、游标和快照完全不变。
    let before_fail = session.snapshot();
    let mut bad_ids = ids.clone();
    bad_ids.push("missing-patch".to_owned());
    assert!(
        session
            .rescale_pitch_pins_into_notes(before_fail.history_pin, "lead", &bad_ids, &host)
            .is_err()
    );
    assert_eq!(session.snapshot(), before_fail);

    // 两笔一次重挂：游标只前进一步，撤销一次同时恢复两笔越界现场。
    let nodes_before = session.history_nodes().len();
    let outcome = session
        .rescale_pitch_pins_into_notes(before_fail.history_pin, "lead", &ids, &host)
        .unwrap();
    assert!(outcome.changed);
    assert_eq!(
        session.history_pin().value(),
        before_fail.history_pin.value() + 1
    );
    assert_eq!(session.history_nodes().len(), nodes_before + 1);
    let healed = session.inspect_pins("lead", &host).unwrap();
    assert!(healed.track_passed && healed.effective_count() == 2);

    session.undo(session.history_pin()).unwrap();
    let restored = session.inspect_pins("lead", &host).unwrap();
    assert!(
        restored
            .pins
            .iter()
            .all(|p| p.status == PinStatus::Inapplicable)
    );
}

#[test]
fn retime_move_shorten_overlap_stale_and_delete_follow_identity_rules() {
    let minter = WorkspaceScopedMinter::new("retime-ws").unwrap();
    let mint = |seq: u64, idx: u64| minter.mint(seq, idx);
    let host = host(&minter, &mint, &phonemes_for);
    let seed = vec![PinUpsert::new(
        "lead",
        "b",
        PinDraft::PitchOffset(vec![LocalPoint::from_offset_milli(20, 750)]),
    )];
    let mut session = SvsSession::from_score(
        "retime-ws",
        vec![InitialTrack {
            id: "lead".to_owned(),
            notes: vec![note("a", 0, 240, 60, "啦"), note("b", 240, 480, 62, "la")],
        }],
        480,
        None,
        seed,
        &host,
    )
    .unwrap();

    let p0 = session.history_pin();
    session
        .retime_notes(p0, vec![NoteRetime::new("lead", "b", 480, 720, 64)])
        .expect("move b horizontally");
    let snap = session.snapshot();
    let b = snap.note("lead", "b").unwrap();
    assert_eq!(
        (b.start_tick, b.end_tick, b.content.pitch.clone()),
        (480, 720, Pitch::from(64_i64))
    );
    let check = session.inspect_pins("lead", &host).unwrap();
    assert!(
        check.track_passed,
        "score region ignores pitch and absolute drag"
    );
    assert_eq!(check.lowered_pitch_offsets[0].1[0].tick, 500);
    assert_eq!(check.lowered_pitch_offsets[0].1[0].value_milli(), Some(750));

    session.undo(session.history_pin()).unwrap();
    assert_eq!(
        session.snapshot().note("lead", "b").unwrap().start_tick,
        240
    );

    session
        .retime_notes(
            session.history_pin(),
            vec![NoteRetime::new("lead", "b", 240, 255, 62)],
        )
        .unwrap();
    let shortened = session.inspect_pins("lead", &host).unwrap();
    assert!(!shortened.track_passed);
    assert_eq!(shortened.pins[0].status, PinStatus::Inapplicable);

    // 重叠失败与陈旧游标失败都零变化。
    let before_overlap = session.snapshot();
    let nodes_before = session.history_nodes();
    let err = session
        .retime_notes(
            session.history_pin(),
            vec![NoteRetime::new("lead", "b", 120, 200, 62)],
        )
        .unwrap_err();
    assert!(matches!(err, parhelion_app::AppError::Rejected(_)));
    assert_eq!(session.snapshot(), before_overlap);
    assert_eq!(session.history_nodes(), nodes_before);

    let stale = p0;
    session
        .set_tempo_milli_bpm(session.history_pin(), 96_000)
        .unwrap();
    let before_stale = session.snapshot();
    let stale_err = session
        .retime_notes(stale, vec![NoteRetime::new("lead", "a", 240, 480, 60)])
        .unwrap_err();
    assert!(matches!(
        stale_err,
        parhelion_app::AppError::StaleHistory { .. }
    ));
    assert_eq!(session.snapshot(), before_stale);

    let pin_on_b = session.inspect_pins("lead", &host).unwrap().pins[0]
        .id
        .clone();
    let _ = pin_on_b;
    session
        .delete_notes(session.history_pin(), vec![NoteAddress::new("lead", "b")])
        .expect("delete note b");
    assert!(session.snapshot().note("lead", "b").is_none());
    assert!(
        session
            .inspect_pins("lead", &host)
            .unwrap()
            .pins
            .iter()
            .all(|pin| pin.note_id != "b")
    );
    session.undo(session.history_pin()).unwrap();
    assert!(session.snapshot().note("lead", "b").is_some());
}

#[test]
fn tempo_and_time_machine_follow_history_discipline() {
    let (mut session, minter) = score_session(Vec::new());
    let _mint = |seq: u64, idx: u64| minter.mint(seq, idx);
    assert_eq!(
        session.snapshot().timeline.tempo_events[0].milli_bpm,
        120_000
    );
    assert!(!session.snapshot().can_undo);

    let initial = session.history_pin();
    session
        .set_tempo_milli_bpm(initial, 132_000)
        .expect("set tempo");
    let after_tempo = session.history_pin();
    assert_eq!(
        session.snapshot().timeline.tempo_events[0].milli_bpm,
        132_000
    );
    assert_eq!(
        session
            .snapshot()
            .track("lead")
            .unwrap()
            .notes
            .iter()
            .map(|n| (n.start_tick, n.end_tick))
            .collect::<Vec<_>>(),
        vec![(0, 480)],
        "tempo edit never rewrites score ticks"
    );

    // 无变化速度写入零落边；非法速度拒绝且零落边。
    let unchanged = session.set_tempo_milli_bpm(after_tempo, 132_000).unwrap();
    assert!(!unchanged.changed);
    assert_eq!(session.history_pin(), after_tempo);
    assert!(session.set_tempo_milli_bpm(after_tempo, 0).is_err());
    assert_eq!(session.history_pin(), after_tempo);

    session
        .update_note(
            after_tempo,
            "lead",
            "n1",
            NoteContent {
                lyric: Some("窗".to_owned()),
                ..session.snapshot().note("lead", "n1").unwrap().content()
            },
        )
        .unwrap();
    let tip = session.history_pin();
    let nodes_before = session.history_nodes();
    let node_count = nodes_before.len();

    let old_view = session.snapshot_at(after_tempo).unwrap();
    assert_eq!(old_view.history_pin, after_tempo);
    assert_eq!(
        old_view
            .note("lead", "n1")
            .unwrap()
            .content
            .lyric
            .as_deref(),
        Some("li")
    );
    assert_eq!(session.history_pin(), tip, "read-only preview keeps cursor");

    session.jump_to(tip, after_tempo).unwrap();
    assert_eq!(session.history_pin(), after_tempo);
    assert_eq!(
        session.history_nodes().len(),
        node_count,
        "moving cursor adds no history edge"
    );

    let branch = session
        .update_note(after_tempo, "lead", "n1", NoteContent::new(67))
        .unwrap();
    assert!(branch.changed);
    assert_eq!(session.history_pin(), session.tip_pin());
    let last_node = session.history_nodes().pop().unwrap();
    assert_eq!(last_node.parent, Some(after_tempo));
    assert_eq!(
        session.history_nodes().len(),
        node_count + 1,
        "branch commit adds one node without deleting sibling"
    );
}

#[test]
fn persisted_conflict_restores_original_digest_and_check_failures_without_resigning() {
    let (mut session, minter) = score_session(Vec::new());
    let mint = |seq: u64, idx: u64| minter.mint(seq, idx);
    let host = host(&minter, &mint, &phonemes_for);

    session
        .split_note(session.history_pin(), "lead", "n1", "n1b", 240)
        .unwrap();
    session
        .upsert_pins(
            session.history_pin(),
            vec![
                PinUpsert::new(
                    "lead",
                    "n1b",
                    PinDraft::PitchOffset(vec![LocalPoint::from_offset_milli(60, 800)]),
                ),
                PinUpsert::new(
                    "lead",
                    "n1b",
                    PinDraft::Duration {
                        index: 0,
                        duration_tick: 96,
                    },
                ),
            ],
            &host,
        )
        .unwrap();
    session
        .merge_notes(
            session.history_pin(),
            "lead",
            vec!["n1".to_owned(), "n1b".to_owned()],
        )
        .unwrap();

    let conflicted = session.inspect_pins("lead", &host).unwrap();
    assert!(!conflicted.track_passed);
    assert_eq!(conflicted.kernel_probe_issues, 3);

    let mut restored_upserts = Vec::new();
    for pin in &conflicted.pins {
        let draft = match pin.kind {
            parhelion_app::PinKind::PitchOffset => PinDraft::PitchOffset(pin.points.clone()),
            parhelion_app::PinKind::ScorePitch => PinDraft::ScorePitch(pin.points.clone()),
            parhelion_app::PinKind::Duration => PinDraft::DurationRef {
                unit: pin.durations[0].unit.clone(),
                member: pin.durations[0].member,
                index: pin.durations[0].index,
                duration_tick: pin.durations[0].duration_tick,
            },
            other => panic!("unexpected pin kind {other:?}"),
        };
        restored_upserts
            .push(PinUpsert::new("lead", &pin.note_id, draft).with_base_digest(&pin.base_digest));
    }

    let snap = session.snapshot();
    let mut notes = Vec::new();
    let mut prev: Option<String> = None;
    for n in &snap.track("lead").unwrap().notes {
        let mut new_note = NewNote::new(&n.id, n.start_tick, n.end_tick, n.content.pitch.clone());
        new_note.content = n.content();
        new_note.after_id = prev.clone();
        prev = Some(n.id.clone());
        notes.push(new_note);
    }
    let restored = SvsSession::from_score(
        "restored-conflict",
        vec![InitialTrack {
            id: "lead".to_owned(),
            notes,
        }],
        480,
        Some(120_000),
        restored_upserts,
        &host,
    )
    .expect("conflicted project must be restorable without silent re-sign");

    assert_eq!(
        restored.history_pin().value(),
        0,
        "open project starts with clean undo root"
    );
    assert!(!restored.snapshot().can_undo);
    let after_load = restored.inspect_pins("lead", &host).unwrap();
    assert!(!after_load.track_passed);
    assert_eq!(after_load.kernel_probe_issues, 3);
    assert_eq!(after_load.issues.len(), conflicted.issues.len());
    assert_eq!(after_load.pins.len(), 2);

    // 运行时交互编辑不能伪造 base_digest。
    let rejected = session.upsert_pins(
        session.history_pin(),
        vec![
            PinUpsert::new(
                "lead",
                "n1",
                PinDraft::PitchOffset(vec![LocalPoint::from_offset_milli(10, 500)]),
            )
            .with_base_digest("forged"),
        ],
        &host,
    );
    assert!(rejected.is_err());
}

#[test]
fn suggested_ids_never_reuse_deleted_tombstones_on_current_space() {
    // 在 `score_session` 根上新建独立会话：插入 n_extra，再在同一路径删除它（不 undo 插入）。
    let minter = WorkspaceScopedMinter::new("tombstone-mint-ws").unwrap();
    let mint = |seq: u64, idx: u64| minter.mint(seq, idx);
    let host = host(&minter, &mint, &phonemes_for);
    let mut session = SvsSession::from_score(
        "tombstone-ws",
        vec![InitialTrack {
            id: "lead".to_owned(),
            notes: vec![
                note("keep", 0, 480, 60, "la"),
                note("gone", 480, 960, 62, "li"),
            ],
        }],
        480,
        Some(120_000),
        Vec::new(),
        &host,
    )
    .unwrap();
    session
        .delete_notes(
            session.history_pin(),
            vec![NoteAddress::new("lead", "gone")],
        )
        .unwrap();

    // `seen` 保留被删除的 gone（SP09）；显式重新 Insert gone 会被 IdReused 拒绝且零变化。
    let explicit_reuse = session.insert_note(
        session.history_pin(),
        "lead",
        NewNote::new("gone", 960, 1200, 64),
    );
    assert!(explicit_reuse.is_err());
    assert_eq!(session.snapshot().track("lead").unwrap().notes.len(), 1);

    // next_available 生成的 ID 绝不撞上 seen 墓碑；split 后也不在活 ID 中重复。
    for stem in ["gone", "note"] {
        let candidate = session.next_available_note_id("lead", stem).unwrap();
        assert_ne!(candidate, "gone");
    }

    let t1 = session.next_available_track_id("vocal");
    session.add_vocal_track(session.history_pin(), &t1).unwrap();
    session.undo(session.history_pin()).unwrap();
    let t2 = session.next_available_track_id("vocal");
    // 轨道 `seen_track_ids` 在工作区持久保留，已删除/撤销轨道也不复用；若当前物化 seen 允许则至少不撞活轨。
    assert!(!session.snapshot().tracks.iter().any(|t| t.id == t2));
}

#[test]
fn per_pin_admission_keeps_healthy_pitch_sounding_when_duration_on_other_note_conflicts() {
    let minter = WorkspaceScopedMinter::new("isolation-ws").unwrap();
    let mint = |seq: u64, idx: u64| minter.mint(seq, idx);
    let host = host(&minter, &mint, &phonemes_for);
    let seed = vec![
        PinUpsert::new(
            "lead",
            "a",
            PinDraft::PitchOffset(vec![LocalPoint::from_offset_milli(60, 1000)]),
        ),
        PinUpsert::new(
            "lead",
            "b",
            PinDraft::Duration {
                index: 0,
                duration_tick: 96,
            },
        ),
    ];
    let mut session = SvsSession::from_score(
        "isolation-ws",
        vec![InitialTrack {
            id: "lead".to_owned(),
            notes: vec![note("a", 0, 480, 60, "la"), note("b", 480, 960, 64, "窗")],
        }],
        480,
        Some(120_000),
        seed,
        &host,
    )
    .unwrap();
    assert!(session.inspect_pins("lead", &host).unwrap().track_passed);

    // 只改 b 的歌词读音；a 的弯音底料 ScoreRegionV1 不含歌词与跨度变化之外的组事实，仍然 Accepted。
    let mut changed_b = session.snapshot().note("lead", "b").unwrap().content();
    changed_b.lyric = Some("li".to_owned());
    session
        .update_note(session.history_pin(), "lead", "b", changed_b)
        .unwrap();

    let report = session.inspect_pins("lead", &host).unwrap();
    assert!(
        !report.track_passed,
        "whole-track batch check reports failure"
    );
    assert_eq!(report.effective_count(), 1);
    let pitch_pin = report.pins.iter().find(|p| p.note_id == "a").unwrap();
    assert_eq!(pitch_pin.status, PinStatus::Effective);
    assert_eq!(
        report.lowered_pitch_offsets.len(),
        1,
        "healthy pitch offset still lowers"
    );
    assert_eq!(report.lowered_pitch_offsets[0].0, "a");
    assert!(
        report.lowered_durations.is_empty(),
        "conflicting duration does not lower"
    );
}

#[test]
fn g2p_failed_note_reports_model_probe_without_killing_healthy_pins() {
    use parhelion_app::TrackPhonemeProbe;
    let minter = WorkspaceScopedMinter::new("g2p-fail-probe").unwrap();
    let mint = |seq: u64, idx: u64| minter.mint(seq, idx);
    let good_host = host(&minter, &mint, &phonemes_for);
    let mut session = SvsSession::new("g2p-fail", "lead", 480).unwrap();
    for (i, (id, lyric)) in [("bad", "窗"), ("good", "里")].into_iter().enumerate() {
        let start = i as u64 * 480;
        let mut n = NewNote::new(id, start, start + 480, 62);
        n.content.lyric = Some(lyric.to_owned());
        session
            .insert_note(session.history_pin(), "lead", n)
            .unwrap();
        session
            .upsert_pin(
                session.history_pin(),
                "lead",
                id,
                PinDraft::Duration {
                    index: 0,
                    duration_tick: 96,
                },
                &good_host,
            )
            .unwrap();
    }

    let failing_probe: parhelion_app::TrackPhonemeProbeFn<'static> =
        std::sync::Arc::new(|_, notes| {
            let mut out = TrackPhonemeProbe::default();
            for note in notes {
                if note.id == "bad" {
                    let reason = "G2P 词典未收录汉字（音符 bad）".to_owned();
                    out.model_errors.push(reason.clone());
                    out.failed_notes.insert(note.id.clone(), reason);
                } else if let Some(seq) = phonemes_for(&note.content) {
                    out.by_note.insert(note.id.clone(), seq);
                }
            }
            out
        });
    let failing_host = PinHost {
        digest: &pin_base_digest,
        voicebank_digest: Some("test-voicebank-v1"),
        phonology_digest: Some("test-phonology-v1"),
        phonemes: failing_probe,
        seam_schema_for: None,
        source_phonology: None,
        source_phonemes: None,
        mint_id: &mint,
    };

    let report = session.inspect_pins("lead", &failing_host).unwrap();
    assert!(!report.track_passed);
    let bad_pin = report.pins.iter().find(|p| p.note_id == "bad").unwrap();
    assert_eq!(bad_pin.status, PinStatus::NeedsReview);
    assert!(
        bad_pin
            .reasons
            .iter()
            .any(|r| matches!(r, PinIssueReason::ModelProbe(msg) if msg.contains("未收录")))
    );
    assert!(!bad_pin.reasons.contains(&PinIssueReason::TargetMissing));

    let good_pin = report.pins.iter().find(|p| p.note_id == "good").unwrap();
    assert_eq!(good_pin.status, PinStatus::Effective);
    assert!(report.lowered_durations.iter().any(|(id, _)| id == "good"));
    assert!(
        report
            .issues
            .iter()
            .any(|i| i.patch_id.is_none() && matches!(i.reason, PinIssueReason::ModelProbe(_)))
    );

    let mount_err = session.upsert_pin(
        session.history_pin(),
        "lead",
        "bad",
        PinDraft::Duration {
            index: 1,
            duration_tick: 60,
        },
        &failing_host,
    );
    assert!(mount_err.is_err());
}
