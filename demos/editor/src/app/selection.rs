use crate::*;

impl EditorApp {
    pub fn make_draft(&self, track_id: &str, note_id: &str) -> Option<NoteDraft> {
        let snapshot = self.controller.session.snapshot();
        let note = snapshot.note(track_id, note_id)?;
        let host = self.pin_host();
        let check = self.controller.session.inspect_pins(track_id, &host).ok();
        let dur = check.as_ref().and_then(|check| {
            check
                .pins
                .iter()
                .find(|p| p.kind == parhelion_app::PinKind::Duration && p.note_id == note_id)
                .and_then(|p| p.durations.first().cloned())
        });
        let explicit_text = note
            .content
            .explicit_phonemes
            .as_ref()
            .map(|items| {
                items
                    .iter()
                    .map(|(_, code)| code.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        let dur_value = dur.as_ref().map_or(96, |s| s.duration_tick);
        let dur_index = dur.as_ref().map_or(0, |s| s.index);
        Some(NoteDraft {
            track_id: track_id.to_owned(),
            note_id: note_id.to_owned(),
            opened_pin: snapshot.history_pin,
            initial_lyric: note.content.lyric.clone().unwrap_or_default(),
            lyric: note.content.lyric.clone().unwrap_or_default(),
            initial_pitch: note.content.pitch.clone(),
            pitch: note.content.pitch.clone(),
            initial_melisma: note.content.melisma_flag,
            melisma: note.content.melisma_flag,
            initial_explicit_text: explicit_text.clone(),
            explicit_text,
            duration_index: dur_index,
            initial_duration_value: dur_value,
            duration_value: dur_value,
        })
    }

    pub fn select_single_on(&mut self, track_id: &str, note_id: &str) {
        self.editing.track = track_id.to_owned();
        self.editing.selected = vec![note_id.to_owned()];
        self.editing.draft = self.make_draft(track_id, note_id);
        self.editing.draft_error = None;
    }

    pub fn select_single(&mut self, note_id: &str) {
        let track = self.editing.track.clone();
        self.select_single_on(&track, note_id);
    }

    pub fn toggle_select(&mut self, note_id: &str) {
        if let Some(pos) = self.editing.selected.iter().position(|id| id == note_id) {
            self.editing.selected.remove(pos);
        } else {
            self.editing.selected.push(note_id.to_owned());
        }
        self.sort_selected_by_time();
        self.editing.draft = self
            .editing
            .selected
            .first()
            .and_then(|id| self.make_draft(&self.editing.track.clone(), id));
        self.editing.draft_error = None;
    }

    pub fn select_all_on_track(&mut self) {
        if self.preview_node.is_some() {
            return;
        }
        let snapshot = self.controller.session.snapshot();
        let track_id = self.editing.track.clone();
        let mut ids: Vec<String> = snapshot
            .track(&track_id)
            .map(|t| t.notes.iter().map(|n| n.id.clone()).collect())
            .unwrap_or_default();
        ids.sort_by_key(|id| {
            snapshot
                .note(&track_id, id)
                .map_or((u64::MAX, id.clone()), |n| (n.start_tick, n.id.clone()))
        });
        self.editing.draft = ids.first().and_then(|id| self.make_draft(&track_id, id));
        self.editing.selected = ids;
        self.editing.draft_error = None;
    }

    pub fn sort_selected_by_time(&mut self) {
        let snapshot = self.controller.session.snapshot();
        let track_id = self.editing.track.clone();
        self.editing.selected.sort_by_key(|id| {
            snapshot
                .note(&track_id, id)
                .map_or((u64::MAX, id.clone()), |n| (n.start_tick, n.id.clone()))
        });
    }
}
