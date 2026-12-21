use std::path::Path;

use parhelion_app::{NewNote, NoteContent, SessionSnapshot, SvsSession};
use serde::{Deserialize, Serialize};

use crate::pipeline::PitchEngineKind;
use crate::synth::VoiceBody;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProjectFile {
    pub version: u32,
    pub tpqn: u64,
    pub preview_bpm: f64,
    pub voice_body: VoiceBody,
    pub pitch_engine: PitchEngineKind,
    pub tracks: Vec<SavedTrack>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavedTrack {
    pub id: String,
    pub notes: Vec<SavedNote>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavedNote {
    pub id: String,
    pub start_tick: u64,
    pub end_tick: u64,
    pub pitch: i64,
    pub lyric: Option<String>,
    pub melisma_flag: bool,
}

pub fn save_project(
    path: &Path,
    snapshot: &SessionSnapshot,
    preview_bpm: f64,
    voice_body: VoiceBody,
    pitch_engine: PitchEngineKind,
) -> Result<(), String> {
    let json = encode_project(snapshot, preview_bpm, voice_body, pitch_engine)?;
    std::fs::write(path, json).map_err(|error| format!("写入工程文件失败：{error}"))
}

pub fn encode_project(
    snapshot: &SessionSnapshot,
    preview_bpm: f64,
    voice_body: VoiceBody,
    pitch_engine: PitchEngineKind,
) -> Result<String, String> {
    let project = ProjectFile {
        version: 1,
        tpqn: snapshot.timeline.tpqn,
        preview_bpm,
        voice_body,
        pitch_engine,
        tracks: snapshot
            .tracks
            .iter()
            .map(|track| SavedTrack {
                id: track.id.clone(),
                notes: track
                    .notes
                    .iter()
                    .map(|note| SavedNote {
                        id: note.id.clone(),
                        start_tick: note.start_tick,
                        end_tick: note.end_tick,
                        pitch: note.content.pitch,
                        lyric: note.content.lyric.clone(),
                        melisma_flag: note.content.melisma_flag,
                    })
                    .collect(),
            })
            .collect(),
    };
    serde_json::to_string_pretty(&project).map_err(|error| format!("序列化工程失败：{error}"))
}

pub struct LoadedProject {
    pub session: SvsSession,
    pub preview_bpm: f64,
    pub voice_body: VoiceBody,
    pub pitch_engine: PitchEngineKind,
    pub initial_track: String,
}

pub fn load_project(path: &Path) -> Result<LoadedProject, String> {
    let text =
        std::fs::read_to_string(path).map_err(|error| format!("读取工程文件失败：{error}"))?;
    decode_project(&text)
}

pub fn decode_project(text: &str) -> Result<LoadedProject, String> {
    let project: ProjectFile =
        serde_json::from_str(text).map_err(|error| format!("解析工程 JSON 失败：{error}"))?;
    let Some(first_track) = project.tracks.first() else {
        return Err("工程文件中没有声乐轨".into());
    };
    let mut session = SvsSession::new("loaded", &first_track.id, project.tpqn)
        .map_err(|error| format!("重建工程会话失败：{error}"))?;
    for track in project.tracks.iter().skip(1) {
        session
            .add_vocal_track(session.history_pin(), &track.id)
            .map_err(|error| format!("重建轨道 {} 失败：{error}", track.id))?;
    }
    for track in &project.tracks {
        let mut previous = None;
        for saved in &track.notes {
            let mut note = NewNote::new(&saved.id, saved.start_tick, saved.end_tick, saved.pitch);
            note.content = NoteContent {
                pitch: saved.pitch,
                lyric: saved.lyric.clone(),
                explicit_phonemes: None,
                melisma_flag: saved.melisma_flag,
            };
            note.after_id = previous;
            previous = Some(saved.id.clone());
            session
                .insert_note(session.history_pin(), &track.id, note)
                .map_err(|error| format!("重建音符 {} 失败：{error}", saved.id))?;
        }
    }
    Ok(LoadedProject {
        session,
        preview_bpm: project.preview_bpm.clamp(40.0, 240.0),
        voice_body: project.voice_body,
        pitch_engine: project.pitch_engine,
        initial_track: first_track.id.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_roundtrip_preserves_tracks_notes_and_preview_settings() {
        let mut session = SvsSession::new("test", "lead", 480).expect("session");
        session
            .add_vocal_track(session.history_pin(), "harmony")
            .expect("add track");
        let mut n1 = NewNote::new("n1", 0, 480, 60);
        n1.content.lyric = Some("风".into());
        session
            .insert_note(session.history_pin(), "lead", n1)
            .expect("insert n1");
        let mut n2 = NewNote::new("n2", 480, 960, 64);
        n2.content.lyric = Some("吹".into());
        session
            .insert_note(session.history_pin(), "harmony", n2)
            .expect("insert n2");

        let json = encode_project(
            &session.snapshot(),
            132.0,
            VoiceBody::Male,
            PitchEngineKind::Portamento,
        )
        .expect("encode");

        let loaded = decode_project(&json).expect("decode");
        let snap = loaded.session.snapshot();
        assert_eq!(snap.tracks.len(), 2);
        assert_eq!(snap.tracks[0].id, "lead");
        assert_eq!(snap.tracks[0].notes[0].content.lyric.as_deref(), Some("风"));
        assert_eq!(snap.tracks[1].id, "harmony");
        assert_eq!(snap.tracks[1].notes[0].content.pitch, 64);
        assert_eq!(loaded.preview_bpm, 132.0);
        assert_eq!(loaded.voice_body, VoiceBody::Male);
        assert_eq!(loaded.pitch_engine, PitchEngineKind::Portamento);
    }
}
