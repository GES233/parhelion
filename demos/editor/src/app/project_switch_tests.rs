use crate::app::scenes::scene_session;
use crate::*;

#[test]
fn imported_project_drops_previous_interactions_and_needs_save_as() {
    let mut editor = Editor::with_audio_mode(true);
    editor.preview_node = Some((editor.displayed_pin, editor.controller.session.snapshot()));
    editor.drags.pan_drag = Some((Pos2::ZERO, 12.0, 64));
    editor.receipt.receipt_unchecked.insert("old".into());
    editor.playback.cursor_tick = 480;
    editor
        .files
        .generated
        .retain(&[project::generated::test_candidate()])
        .unwrap();
    editor.files.generated_dirty = true;
    editor.install_project(
        SvsSession::new("new", "vocal", 480).unwrap(),
        "vocal".into(),
        "import.json".into(),
        false,
    );
    assert!(editor.preview_node.is_none());
    assert!(editor.drags.pan_drag.is_none());
    assert!(editor.receipt.receipt_unchecked.is_empty());
    assert_eq!(editor.playback.cursor_tick, 0);
    assert_eq!(editor.editing.track, "vocal");
    assert!(editor.editing.selected.is_empty());
    assert!(editor.editing.draft.is_none());
    assert_eq!(editor.files.saved_history_pin, None);
    assert_eq!(editor.files.generated.entries().count(), 0);
    assert!(!editor.files.generated_dirty);
    editor.save_project_now(&egui::Context::default());
    assert_eq!(editor.files.file_modal, Some(FileModalMode::SaveAs));
    assert_eq!(editor.files.file_path_input, "import.json");
}

#[test]
fn opening_saved_score_selects_a_note_without_editing_history() {
    let mut editor = Editor::with_audio_mode(true);
    let session = scene_session(DemoScene::Studio, &editor.pin_host());
    let pin = session.history_pin();
    editor.install_project(session, "lead".into(), "saved.json".into(), true);
    assert_eq!(editor.files.saved_history_pin, Some(pin));
    assert_eq!(editor.controller.session.history_pin(), pin);
    assert_eq!(editor.displayed_pin, pin);
    assert_eq!(editor.editing.selected.len(), 1);
    assert!(editor.editing.draft.is_some());
}
