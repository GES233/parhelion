use num_bigint::BigInt;
use parhelion::pitch::Pitch;
use parhelion_app::{AppError, NewNote, NoteContent, NoteEdit, SvsSession};

fn two_tracks() -> SvsSession {
    let mut session = SvsSession::new("demo", "lead", 480).unwrap();
    session
        .add_vocal_track(session.history_pin(), "harmony")
        .unwrap();
    for track in ["lead", "harmony"] {
        session
            .insert_note(session.history_pin(), track, NewNote::new("n1", 0, 480, 60))
            .unwrap();
    }
    session
}

#[test]
fn track_names_and_removal_follow_project_history() {
    let mut session = two_tracks();
    let before = session.history_pin();
    let name = Some("副歌".to_owned());
    let renamed = session
        .rename_vocal_track(before, "lead", name.clone())
        .unwrap();
    let pin = renamed.history_pin;
    assert!(renamed.changed);
    assert!(
        !session
            .rename_vocal_track(pin, "lead", name.clone())
            .unwrap()
            .changed
    );
    assert!(session.remove_vocal_track(before, "lead").is_err());
    assert!(session.remove_vocal_track(pin, "missing").is_err());
    assert_eq!(session.history_pin(), pin);
    let snapshot = session.snapshot();
    assert_eq!(snapshot.track("lead").unwrap().name, name);
    session.remove_vocal_track(pin, "lead").unwrap();
    let removed = session.snapshot();
    assert!(removed.track("lead").is_none());
    assert_eq!(removed.track("harmony"), snapshot.track("harmony"));
    session.undo(removed.history_pin).unwrap();
    assert_eq!(session.snapshot().tracks, snapshot.tracks);
    session.redo(pin).unwrap();
    assert_eq!(session.snapshot(), removed);
}

#[test]
fn note_content_round_trips_an_exact_frequency_ratio() {
    let mut session = SvsSession::new("ratio", "lead", 480).unwrap();
    let ratio = Pitch::of_ratio(parhelion::temporal::coord::div_int(
        BigInt::from(3),
        BigInt::from(2),
    ))
    .unwrap();
    session
        .insert_note(
            session.history_pin(),
            "lead",
            NewNote::new("n1", 0, 480, ratio.clone()),
        )
        .unwrap();
    assert_eq!(
        session.snapshot().note("lead", "n1").unwrap().content.pitch,
        ratio
    );
}

fn edit(track: &str, note: &str, pitch: i64) -> NoteEdit {
    NoteEdit {
        track_id: track.to_owned(),
        note_id: note.to_owned(),
        content: NoteContent::new(pitch),
    }
}

#[test]
fn track_addresses_isolate_notes_and_share_history() {
    let mut session = two_tracks();
    let before = session.snapshot();
    session
        .update_note(before.history_pin, "harmony", "n1", NoteContent::new(67))
        .unwrap();
    let after = session.snapshot();
    assert_eq!(
        after.note("lead", "n1").unwrap().content.pitch,
        Pitch::from(60_i64)
    );
    assert_eq!(
        after.note("harmony", "n1").unwrap().content.pitch,
        Pitch::from(67_i64)
    );
    assert_eq!(after.timeline, before.timeline);
    assert!(matches!(
        session.update_note(before.history_pin, "lead", "n1", NoteContent::new(62)),
        Err(AppError::StaleHistory { .. })
    ));
    assert_eq!(session.snapshot(), after);
    session.undo(after.history_pin).unwrap();
    let undone = session.snapshot();
    assert_eq!(undone.tracks, before.tracks);
    session.redo(undone.history_pin).unwrap();
    assert_eq!(session.snapshot(), after);
}

#[test]
fn a_cross_track_edit_is_one_atomic_undo_step() {
    let mut session = two_tracks();
    let mut second = NewNote::new("n2", 480, 960, 62);
    second.after_id = Some("n1".to_owned());
    session
        .insert_note(session.history_pin(), "lead", second)
        .unwrap();
    let before = session.snapshot();
    let result = session
        .update_notes(
            before.history_pin,
            vec![
                edit("lead", "n1", 61),
                edit("harmony", "n1", 68),
                edit("lead", "n2", 64),
            ],
        )
        .unwrap();
    assert_eq!(result.history_pin.value(), before.history_pin.value() + 1);
    let after = session.snapshot();
    assert_eq!(
        after.note("lead", "n1").unwrap().content.pitch,
        Pitch::from(61_i64)
    );
    assert_eq!(
        after.note("lead", "n2").unwrap().content.pitch,
        Pitch::from(64_i64)
    );
    assert_eq!(
        after.note("harmony", "n1").unwrap().content.pitch,
        Pitch::from(68_i64)
    );
    assert_eq!(after.note("lead", "n2").unwrap().start_tick, 480);
    session.undo(result.history_pin).unwrap();
    assert_eq!(session.snapshot().tracks, before.tracks);
    session.redo(session.history_pin()).unwrap();
    assert_eq!(session.snapshot(), after);
    let unchanged = session
        .update_notes(
            session.history_pin(),
            vec![edit("lead", "n1", 61), edit("harmony", "n1", 68)],
        )
        .unwrap();
    assert!(!unchanged.changed);
    assert_eq!(session.snapshot(), after);
}

#[test]
fn invalid_batches_and_track_addresses_never_partially_commit() {
    let mut session = two_tracks();
    let before = session.clone();
    for invalid in [
        edit("harmony", "missing", 62),
        edit("missing", "n1", 62),
        edit("global:tempo", "n1", 62),
    ] {
        assert!(
            session
                .update_notes(session.history_pin(), vec![edit("lead", "n1", 65), invalid])
                .is_err()
        );
        assert_eq!(session, before);
    }
    assert!(
        session
            .update_notes(
                session.history_pin(),
                vec![edit("lead", "n1", 65), edit("lead", "n1", 66)]
            )
            .is_err()
    );
    for track in ["missing", "global:tempo"] {
        assert!(matches!(
            session.insert_note(session.history_pin(), track, NewNote::new("n2", 0, 480, 60)),
            Err(AppError::TrackNotFound { .. })
        ));
    }
    assert!(
        !session
            .update_notes(session.history_pin(), vec![])
            .unwrap()
            .changed
    );
    assert_eq!(session, before);
}

#[test]
fn track_creation_is_undoable_and_time_resolution_must_be_positive() {
    assert!(SvsSession::new("demo", "lead", 0).is_err());
    let mut session = SvsSession::new("demo", "lead", 480).unwrap();
    let before = session.snapshot();
    assert_eq!(before.timeline.tpqn, 480);
    assert!(before.timeline.tempo_events.is_empty());
    session
        .add_vocal_track(before.history_pin, "harmony")
        .unwrap();
    let after = session.snapshot();
    assert_eq!(after.tracks.len(), 2);
    for id in ["lead", "global:tempo"] {
        assert!(session.add_vocal_track(session.history_pin(), id).is_err());
        assert_eq!(session.snapshot(), after);
    }
    session.undo(session.history_pin()).unwrap();
    assert_eq!(session.snapshot().tracks, before.tracks);
    session.redo(session.history_pin()).unwrap();
    assert_eq!(session.snapshot(), after);
}
