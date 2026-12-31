use num_bigint::BigInt;
use parhelion::temporal::coord::Coord;
use parhelion_app::{MeterMap, NewNote, SvsSession, TempoMap, TimelineEventChange};

fn ratio(num: i64, den: i64) -> Coord {
    Coord::from_integer(BigInt::from(num)) / Coord::from_integer(BigInt::from(den))
}

#[test]
fn acceptance_scenario_maps_bar_tick_seconds_and_keeps_note_ticks() {
    let mut session = SvsSession::new("timeline", "lead", 480).unwrap();
    session
        .insert_note(
            session.history_pin(),
            "lead",
            NewNote::new("long", 8640, 9600, 60),
        )
        .unwrap();
    session
        .set_tempo_milli_bpm(session.history_pin(), 120_000)
        .unwrap();
    session
        .set_time_sig_at_bar(session.history_pin(), 5, (3, 4))
        .unwrap();
    session
        .set_tempo_at_milli_bpm(session.history_pin(), 9120, 90_000)
        .unwrap();

    let snap = session.snapshot();
    assert_eq!(snap.timeline.tpqn, 480);
    assert_eq!(snap.timeline.time_sigs, vec![(1, (4, 4)), (5, (3, 4))]);
    assert_eq!(
        snap.timeline
            .tempo_events
            .iter()
            .map(|e| (e.tick, e.milli_bpm))
            .collect::<Vec<_>>(),
        vec![(0, 120_000), (9120, 90_000)]
    );
    let note = snap.track("lead").unwrap().note("long").unwrap();
    assert_eq!((note.start_tick, note.end_tick), (8640, 9600));

    let meter = MeterMap::new(snap.timeline.tpqn, &snap.timeline.time_sigs).unwrap();
    assert_eq!(meter.bar_start_tick(5), BigInt::from(7680).into());
    assert_eq!(meter.bar_start_tick(6), BigInt::from(9120).into());
    let pos = meter.position_at_tick(&BigInt::from(9120).into());
    assert_eq!((pos.bar, pos.beat), (6, 1));

    let map = TempoMap::from_timeline(&snap.timeline, 112_000).unwrap();
    let duration = map.seconds_at_tick(9600) - map.seconds_at_tick(8640);
    assert_eq!(duration, ratio(7, 6));
}

#[test]
fn undo_redo_restore_tempo_and_time_sig_edges() {
    let mut session = SvsSession::new("undo", "lead", 480).unwrap();
    session
        .insert_note(
            session.history_pin(),
            "lead",
            NewNote::new("long", 8640, 9600, 60),
        )
        .unwrap();
    session
        .set_tempo_milli_bpm(session.history_pin(), 120_000)
        .unwrap();
    session
        .set_time_sig_at_bar(session.history_pin(), 5, (3, 4))
        .unwrap();
    let base_sigs = session.snapshot().timeline.time_sigs.clone();
    let after_sig_pin = session.history_pin();
    session
        .set_tempo_at_milli_bpm(after_sig_pin, 9120, 90_000)
        .unwrap();
    let tip = session.history_pin();

    let u1 = session.undo(tip).unwrap();
    assert!(u1.changed);
    assert_eq!(
        session
            .snapshot()
            .timeline
            .tempo_events
            .iter()
            .map(|e| (e.tick, e.milli_bpm))
            .collect::<Vec<_>>(),
        vec![(0, 120_000)]
    );
    assert_eq!(session.snapshot().timeline.time_sigs, base_sigs);

    let u2 = session.undo(u1.history_pin).unwrap();
    assert!(u2.changed);
    assert_eq!(session.snapshot().timeline.time_sigs, vec![(1, (4, 4))]);
    let note = session
        .snapshot()
        .track("lead")
        .unwrap()
        .note("long")
        .unwrap()
        .clone();
    assert_eq!((note.start_tick, note.end_tick), (8640, 9600));

    let r1 = session.redo(u2.history_pin).unwrap();
    let r2 = session.redo(r1.history_pin).unwrap();
    assert_eq!(r2.history_pin, tip);
    assert_eq!(session.snapshot().timeline.time_sigs, base_sigs);
    assert_eq!(session.snapshot().timeline.tempo_events.len(), 2);
}

#[test]
fn invalid_and_noop_timeline_edits_never_create_history_or_partial_state() {
    let mut session = SvsSession::new("empty-timeline", "lead", 480).unwrap();
    assert!(
        session
            .set_tempo_at_milli_bpm(session.history_pin(), 480, 120_000)
            .is_err()
    );
    assert!(
        session
            .set_tempo_milli_bpm(session.history_pin(), 0)
            .is_err()
    );
    assert!(
        session
            .set_time_sig_at_bar(session.history_pin(), 0, (4, 4))
            .is_err()
    );
    assert!(
        session
            .set_time_sig_at_bar(session.history_pin(), 2, (3, 0))
            .is_err()
    );
    assert!(
        session
            .remove_time_sig_at_bar(session.history_pin(), 1)
            .is_err()
    );
    assert!(
        session
            .set_time_sigs(session.history_pin(), Vec::new())
            .is_err()
    );
    assert!(
        session
            .set_time_sigs(session.history_pin(), vec![(2, (3, 4))])
            .is_err()
    );
    assert!(
        session
            .set_time_sigs(session.history_pin(), vec![(3, (3, 4)), (1, (4, 4))])
            .is_err()
    );

    let pin = session.history_pin();
    assert_eq!(
        session
            .set_time_sigs(pin, vec![(1, (4, 4))])
            .unwrap()
            .history_pin,
        pin
    );
    assert_eq!(session.history_pin(), pin);
    assert!(session.timeline_changes_at(pin).unwrap().is_empty());

    session.set_tempo_milli_bpm(pin, 120_000).unwrap();
    let after_tempo = session.history_pin();
    let outcome = session
        .set_tempo_at_milli_bpm(after_tempo, 0, 120_000)
        .unwrap();
    assert!(!outcome.changed);
    assert_eq!(outcome.history_pin, after_tempo);
    assert!(session.remove_tempo_at(after_tempo, 0).is_err());
    assert_eq!(session.history_pin(), after_tempo);
    assert!(!session.remove_tempo_at(after_tempo, 999).unwrap().changed);
    assert_eq!(session.history_pin(), after_tempo);

    session
        .set_tempo_at_milli_bpm(after_tempo, 480, 132_000)
        .unwrap();
    let changed_pin = session.history_pin();
    let same = session
        .set_tempo_at_milli_bpm(changed_pin, 480, 132_000)
        .unwrap();
    assert!(!same.changed);
    let removed = session.remove_tempo_at(changed_pin, 480).unwrap();
    assert!(removed.changed);
    assert!(
        session
            .snapshot()
            .timeline
            .tempo_events
            .iter()
            .all(|e| e.tick != 480)
    );

    let sig_pin = session.history_pin();
    session.set_time_sig_at_bar(sig_pin, 5, (3, 4)).unwrap();
    let ts_pin = session.history_pin();
    assert_eq!(
        session.timeline_changes_at(ts_pin).unwrap(),
        vec![TimelineEventChange::TimeSig {
            bar: 5,
            before: None,
            after: Some((3, 4)),
        }]
    );
    assert_eq!(
        session.timeline_changes_at(changed_pin).unwrap(),
        vec![TimelineEventChange::Tempo {
            tick: 480,
            before_milli_bpm: None,
            after_milli_bpm: Some(132_000),
        }]
    );
}

#[test]
fn branches_and_archive_keep_independent_tempo_and_time_sig_tracks() {
    let mut session = SvsSession::new("branches", "lead", 480).unwrap();
    session
        .set_tempo_milli_bpm(session.history_pin(), 120_000)
        .unwrap();
    session
        .set_time_sig_at_bar(session.history_pin(), 5, (3, 4))
        .unwrap();
    let fork_base = session.history_pin();
    session
        .set_tempo_at_milli_bpm(fork_base, 9120, 90_000)
        .unwrap();
    let branch_a_tip = session.history_pin();
    let branch_a_tempo = session.snapshot().timeline.tempo_events.clone();

    session.jump_to(branch_a_tip, fork_base).unwrap();
    session
        .set_tempo_at_milli_bpm(fork_base, 9120, 150_000)
        .unwrap();
    let branch_b_tip = session.history_pin();
    let branch_b_tempo = session.snapshot().timeline.tempo_events.clone();
    assert_ne!(branch_a_tip, branch_b_tip);
    assert_ne!(branch_a_tempo, branch_b_tempo);
    assert_eq!(
        session
            .snapshot_at(branch_a_tip)
            .unwrap()
            .timeline
            .tempo_events,
        branch_a_tempo
    );

    let restored = SvsSession::from_archive(session.archive()).unwrap();
    assert_eq!(restored, session);
    assert_eq!(
        restored
            .snapshot_at(branch_a_tip)
            .unwrap()
            .timeline
            .tempo_events,
        branch_a_tempo
    );
    assert_eq!(
        restored
            .snapshot_at(branch_b_tip)
            .unwrap()
            .timeline
            .tempo_events,
        branch_b_tempo
    );
    assert_eq!(
        restored
            .snapshot_at(branch_a_tip)
            .unwrap()
            .timeline
            .time_sigs,
        vec![(1, (4, 4)), (5, (3, 4))]
    );
}
