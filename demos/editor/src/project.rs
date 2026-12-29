//! Demo 私有 JSON 工程文件 v5（非 NeumeCore 正式交换格式）。
//! 完整保存会话保留窗口内的历史与所有分支图引用，无声库恢复，不重新签署手调。
//! v5 增加用户明确选择的生成事实归档；v4 完整历史仍可读取。
//! v1–v3 仍按旧快照格式导入为新撤销根。

pub mod generated;
mod history;

use crate::adapter::graph::archive::{GraphArchive, SavedGraph};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub type TrackGraphs = BTreeMap<String, GraphArchive>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectHistory {
    version: u32,
    voice_body: VoiceBody,
    pitch_engine: PitchEngineKind,
    history: serde_json::Value,
    graphs: BTreeMap<String, SavedGraph>,
    #[serde(default)]
    generated: generated::GeneratedArchive,
}

use parhelion_app::{LocalPoint, NewNote, NoteContent, PinDraft, PinHost, PinUpsert, SvsSession};
use serde::{Deserialize, Serialize};

use crate::pipeline::PitchEngineKind;
use crate::synth::VoiceBody;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProjectFile {
    pub version: u32,
    pub tpqn: u64,
    #[serde(default)]
    pub project_tempo_milli_bpm: Option<u64>,
    #[serde(default)]
    pub preview_bpm: Option<f64>,
    pub voice_body: VoiceBody,
    pub pitch_engine: PitchEngineKind,
    pub tracks: Vec<SavedTrack>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavedTrack {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph: Option<SavedGraph>,
    pub id: String,
    pub notes: Vec<SavedNote>,
    #[serde(default)]
    pub pins: Vec<SavedPin>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavedNote {
    pub id: String,
    pub start_tick: u64,
    pub end_tick: u64,
    pub pitch: i64,
    pub lyric: Option<String>,
    #[serde(default)]
    pub explicit_phonemes: Option<Vec<(String, String)>>,
    #[serde(default)]
    pub melisma_flag: bool,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum SavedPinKind {
    PitchOffset,
    ScorePitch,
    Duration,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavedPin {
    pub note_id: String,
    pub kind: SavedPinKind,
    #[serde(default)]
    pub points: Vec<(i64, i64)>,
    pub duration: Option<(u64, i64)>,
    #[serde(default)]
    pub segment_unit: Option<String>,
    #[serde(default)]
    pub segment_member: Option<u64>,
    pub base_digest: String,
}

pub fn save_project(
    path: &Path,
    session: &SvsSession,
    graphs: &TrackGraphs,
    generated: &generated::GeneratedArchive,
    voice_body: VoiceBody,
    pitch_engine: PitchEngineKind,
    host: &PinHost<'_>,
) -> Result<(), String> {
    let text =
        encode_project_with_generated(session, graphs, generated, voice_body, pitch_engine, host)?;
    std::fs::write(path, text).map_err(|error| {
        if error.kind() == std::io::ErrorKind::PermissionDenied {
            format!("无权写入 {}，请换到可写目录后再保存。", path.display())
        } else {
            format!("写入工程文件失败（{}）：{error}", path.display())
        }
    })
}

#[cfg(test)]
pub fn encode_project(
    session: &SvsSession,
    graphs: &TrackGraphs,
    voice_body: VoiceBody,
    pitch_engine: PitchEngineKind,
    host: &PinHost<'_>,
) -> Result<String, String> {
    encode_project_with_generated(
        session,
        graphs,
        &generated::GeneratedArchive::default(),
        voice_body,
        pitch_engine,
        host,
    )
}

pub fn encode_project_with_generated(
    session: &SvsSession,
    graphs: &TrackGraphs,
    generated: &generated::GeneratedArchive,
    voice_body: VoiceBody,
    pitch_engine: PitchEngineKind,
    host: &PinHost<'_>,
) -> Result<String, String> {
    generated.validate()?;
    let _ = host; // Kept for source compatibility with legacy callers.
    let references = graph_references(session)?;
    let mut saved_graphs = BTreeMap::new();
    for (track, reference) in references {
        let graph = graphs
            .get(&track)
            .ok_or_else(|| format!("轨道 {track} 缺少生成图档案"))?;
        saved_graphs.insert(track, graph.saved_at(reference)?);
    }
    // Prefer the current cursor's revision when a track is currently bound.
    for track in session.snapshot().tracks {
        if let Some(reference) = track.generation_graph {
            saved_graphs.insert(track.id.clone(), graphs[&track.id].saved_at(reference)?);
        }
    }
    let project = ProjectHistory {
        version: 5,
        voice_body,
        pitch_engine,
        history: history::encode(&session.archive()),
        graphs: saved_graphs,
        generated: generated.clone(),
    };
    serde_json::to_string_pretty(&project).map_err(|error| format!("序列化工程失败：{error}"))
}

/// Enumerate every retained state, including removed tracks and undone bindings.
fn graph_references(
    session: &SvsSession,
) -> Result<Vec<(String, parhelion_app::GenerationGraphRef)>, String> {
    let mut references = Vec::new();
    let mut owners = BTreeMap::new();
    for node in session.history_nodes() {
        let snapshot = session
            .snapshot_at(node.pin)
            .map_err(|error| error.to_string())?;
        for track in snapshot.tracks {
            if let Some(reference) = track.generation_graph {
                if let Some(owner) = owners.insert(reference.graph_id, track.id.clone())
                    && owner != track.id
                {
                    return Err(format!("重复生成图身份 {}", reference.graph_id));
                }
                references.push((track.id, reference));
            }
        }
    }
    Ok(references)
}

fn decode_history(value: serde_json::Value) -> Result<LoadedProject, String> {
    let project: ProjectHistory =
        serde_json::from_value(value).map_err(|error| error.to_string())?;
    project.generated.validate()?;
    let session = SvsSession::from_archive(history::decode(project.history)?)
        .map_err(|error| format!("恢复工程历史失败：{error}"))?;
    let mut graphs = TrackGraphs::new();
    let mut ids = BTreeSet::new();
    for (track, saved) in project.graphs {
        let archive = saved.restore()?;
        if !ids.insert(archive.reference().graph_id) {
            return Err("重复生成图身份".into());
        }
        graphs.insert(track, archive);
    }
    for (track, reference) in graph_references(&session)? {
        graphs
            .get(&track)
            .ok_or_else(|| format!("轨道 {track} 缺少生成图档案"))?
            .resolve(reference)?;
    }
    let snapshot = session.snapshot();
    let initial_track = snapshot
        .tracks
        .first()
        .map(|track| track.id.clone())
        .unwrap_or_default();
    let tempo = snapshot
        .timeline
        .tempo_events
        .iter()
        .find(|event| event.tick == 0)
        .map_or(120_000, |event| event.milli_bpm);
    Ok(LoadedProject {
        generated: project.generated,
        graphs,
        session,
        project_tempo_milli_bpm: tempo,
        voice_body: project.voice_body,
        pitch_engine: project.pitch_engine,
        initial_track,
        non_effective_pins: None,
    })
}

pub struct LoadedProject {
    pub generated: generated::GeneratedArchive,
    pub graphs: TrackGraphs,
    pub session: SvsSession,
    pub project_tempo_milli_bpm: u64,
    pub voice_body: VoiceBody,
    pub pitch_engine: PitchEngineKind,
    pub initial_track: String,
    /// None means restoration deliberately did not inspect provider-dependent pins.
    pub non_effective_pins: Option<usize>,
}

pub fn load_project(path: &Path, host: &PinHost<'_>) -> Result<LoadedProject, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("读取工程文件失败（{}）：{error}", path.display()))?;
    decode_project(&text, host)
}

pub fn decode_project(text: &str, host: &PinHost<'_>) -> Result<LoadedProject, String> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|error| format!("解析工程 JSON 失败：{error}"))?;
    if matches!(
        value.get("version").and_then(serde_json::Value::as_u64),
        Some(4 | 5)
    ) {
        return decode_history(value);
    }
    let project: ProjectFile =
        serde_json::from_str(text).map_err(|error| format!("解析工程 JSON 失败：{error}"))?;
    if !(1..=3).contains(&project.version) {
        return Err(format!("不支持的工程版本 {}", project.version));
    }
    let first_track = project
        .tracks
        .first()
        .ok_or_else(|| "工程文件中没有声乐轨".to_owned())?;
    let tempo = project.project_tempo_milli_bpm.unwrap_or_else(|| {
        let bpm = project.preview_bpm.unwrap_or(120.0).clamp(40.0, 240.0);
        (bpm * 1000.0).round() as u64
    });

    let mut tracks = Vec::with_capacity(project.tracks.len());
    let mut initial_pins = Vec::new();
    let mut graphs = TrackGraphs::new();
    let mut refs = BTreeMap::new();
    let mut ids = BTreeSet::new();
    for saved_track in &project.tracks {
        if let Some(saved) = &saved_track.graph {
            if project.version < 3 {
                return Err("旧工程版本不支持生成图".into());
            }
            let archive = saved
                .clone()
                .restore()
                .map_err(|error| format!("轨道 {}：{error}", saved_track.id))?;
            let reference = archive.reference();
            if !ids.insert(reference.graph_id) {
                return Err(format!("重复生成图身份 {}", reference.graph_id));
            }
            refs.insert(saved_track.id.clone(), reference);
            graphs.insert(saved_track.id.clone(), archive);
        }
        let mut notes_sorted = saved_track.notes.clone();
        notes_sorted.sort_by_key(|n| (n.start_tick, n.id.clone()));
        let mut new_notes = Vec::with_capacity(notes_sorted.len());
        let mut previous: Option<String> = None;
        for saved in &notes_sorted {
            let mut note = NewNote::new(&saved.id, saved.start_tick, saved.end_tick, saved.pitch);
            note.content = NoteContent {
                pitch: saved.pitch,
                lyric: saved.lyric.clone(),
                explicit_phonemes: saved.explicit_phonemes.clone(),
                melisma_flag: saved.melisma_flag,
            };
            note.after_id = previous.clone();
            previous = Some(saved.id.clone());
            new_notes.push(note);
        }
        for pin in &saved_track.pins {
            let draft = match pin.kind {
                SavedPinKind::PitchOffset => PinDraft::PitchOffset(
                    pin.points
                        .iter()
                        .map(|(offset, value)| LocalPoint {
                            offset_tick: *offset,
                            value_milli: *value,
                        })
                        .collect(),
                ),
                SavedPinKind::ScorePitch => PinDraft::ScorePitch(
                    pin.points
                        .iter()
                        .map(|(offset, value)| LocalPoint {
                            offset_tick: *offset,
                            value_milli: *value,
                        })
                        .collect(),
                ),
                SavedPinKind::Duration => {
                    let (index, duration_tick) = pin
                        .duration
                        .ok_or_else(|| "工程中的时长手调缺少 duration 字段".to_owned())?;
                    match (&pin.segment_unit, pin.segment_member) {
                        (Some(unit), Some(member)) => PinDraft::DurationRef {
                            unit: unit.clone(),
                            member,
                            index,
                            duration_tick,
                        },
                        _ => PinDraft::Duration {
                            index,
                            duration_tick,
                        },
                    }
                }
            };
            let mut upsert = PinUpsert::new(&saved_track.id, &pin.note_id, draft);
            upsert.base_digest = if pin.base_digest.is_empty() {
                None
            } else {
                Some(pin.base_digest.clone())
            };
            initial_pins.push(upsert);
        }
        tracks.push(parhelion_app::InitialTrack {
            id: saved_track.id.clone(),
            notes: new_notes,
        });
    }

    let session = SvsSession::from_score_with_graphs(
        "loaded-project",
        tracks,
        project.tpqn,
        Some(tempo),
        initial_pins,
        host,
        &refs,
    )
    .map_err(|error| format!("重建工程会话失败：{error}"))?;

    let mut non_effective_pins = 0usize;
    for track in &session.snapshot().tracks {
        let check = session
            .inspect_pins(&track.id, host)
            .map_err(|error| format!("恢复手调后检查失败：{error}"))?;
        non_effective_pins += check
            .pins
            .iter()
            .filter(|pin| pin.status != parhelion_app::PinStatus::Effective)
            .count();
    }

    Ok(LoadedProject {
        generated: generated::GeneratedArchive::default(),
        graphs,
        session,
        project_tempo_milli_bpm: tempo,
        voice_body: project.voice_body,
        pitch_engine: project.pitch_engine,
        initial_track: first_track.id.clone(),
        non_effective_pins: Some(non_effective_pins),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use parhelion_host::{WorkspaceScopedMinter, pin_base_digest};

    fn phonemes(c: &NoteContent) -> Option<Vec<String>> {
        if c.melisma_flag {
            return Some(vec!["i".into()]);
        }
        if let Some(explicit) = &c.explicit_phonemes {
            return Some(explicit.iter().map(|(_, p)| p.clone()).collect());
        }
        Some(if c.lyric.as_deref() == Some("li") {
            vec!["l".into(), "i".into()]
        } else {
            vec!["l".into(), "a".into()]
        })
    }

    fn make_host<'a>(
        mint: &'a dyn Fn(u64, u64) -> String,
        ph: &'a dyn Fn(&NoteContent) -> Option<Vec<String>>,
    ) -> PinHost<'a> {
        PinHost {
            digest: &pin_base_digest,
            voicebank_digest: Some("vb-test"),
            phonology_digest: Some("ph-test"),
            phonemes: ph,
            mint_id: mint,
        }
    }

    #[test]
    fn full_history_roundtrips_without_providers_including_undone_graphs_and_dead_pins() {
        use parhelion_app::{HistoryPin, NoteAddress};
        let minter = WorkspaceScopedMinter::new("archive-test").unwrap();
        let mint = |scope, index| minter.mint(scope, index);
        let host = make_host(&mint, &phonemes);
        let unavailable = PinHost {
            digest: &|_| panic!("restore must not compute digests"),
            voicebank_digest: None,
            phonology_digest: None,
            phonemes: &|_| panic!("restore must not resolve phonology"),
            mint_id: &|_, _| panic!("restore must not mint identities"),
        };
        let mut session = SvsSession::new("archive-test", "lead", 480).unwrap();
        session
            .insert_note(session.history_pin(), "lead", NewNote::new("n", 0, 480, 60))
            .unwrap();
        let fork = session.history_pin();
        let mut graph = crate::adapter::graph::archive::test_archive();
        session
            .set_generation_graph(session.history_pin(), "lead", Some(graph.reference()))
            .unwrap();
        session
            .upsert_pin(
                session.history_pin(),
                "lead",
                "n",
                PinDraft::PitchOffset(vec![LocalPoint {
                    offset_tick: 30,
                    value_milli: 900,
                }]),
                &host,
            )
            .unwrap();
        let pinned = session.history_pin();
        session
            .delete_notes(session.history_pin(), vec![NoteAddress::new("lead", "n")])
            .unwrap();
        let deleted = session.history_pin();
        session.jump_to(session.history_pin(), fork).unwrap();
        let mut content = NoteContent::new(65);
        content.lyric = Some("li".into());
        session
            .update_note(session.history_pin(), "lead", "n", content)
            .unwrap();
        let mut node = graph.current().spec().stages[0].clone();
        node.kind = "unavailable:external-predictor".into();
        graph
            .append(0, vec![crate::adapter::graph::Edit::Replace(node)])
            .unwrap();
        session
            .set_generation_graph(session.history_pin(), "lead", Some(graph.reference()))
            .unwrap();
        session
            .set_tempo_milli_bpm(session.history_pin(), 96_000)
            .unwrap();
        let right = session.history_pin();
        let graphs = TrackGraphs::from([("lead".into(), graph)]);
        // Current state predates both graph bindings and has no active graph.
        session.jump_to(session.history_pin(), fork).unwrap();
        let encode = |session: &SvsSession| {
            encode_project(
                session,
                &graphs,
                VoiceBody::Male,
                PitchEngineKind::Portamento,
                &unavailable,
            )
            .unwrap()
        };
        let text = encode(&session);
        let mut loaded = decode_project(&text, &unavailable).unwrap();
        assert_eq!(loaded.session, session);
        assert_eq!(loaded.non_effective_pins, None);
        for node in session.history_nodes() {
            assert_eq!(
                loaded.session.snapshot_at(node.pin).unwrap(),
                session.snapshot_at(node.pin).unwrap()
            );
        }
        for pin in [pinned, deleted, right, HistoryPin::new(0)] {
            loaded
                .session
                .jump_to(loaded.session.history_pin(), pin)
                .unwrap();
            session.jump_to(session.history_pin(), pin).unwrap();
            assert_eq!(loaded.session, session);
            assert_eq!(
                loaded.session.inspect_pins("lead", &host).unwrap(),
                session.inspect_pins("lead", &host).unwrap()
            );
        }
        // Reopen again while the cursor is at the unbound root, then continue.
        let loaded_again = decode_project(&encode(&loaded.session), &unavailable).unwrap();
        assert_eq!(loaded_again.session, session);
        loaded.session.redo(loaded.session.history_pin()).unwrap();
        session.redo(session.history_pin()).unwrap();
        loaded
            .session
            .update_note(
                loaded.session.history_pin(),
                "lead",
                "n",
                NoteContent::new(69),
            )
            .unwrap();
        session
            .update_note(session.history_pin(), "lead", "n", NoteContent::new(69))
            .unwrap();
        assert_eq!(loaded.session, session);
        let mut corrupt: serde_json::Value = serde_json::from_str(&text).unwrap();
        corrupt["graphs"] = serde_json::json!({});
        assert!(decode_project(&corrupt.to_string(), &unavailable).is_err());
        let mut corrupt: serde_json::Value = serde_json::from_str(&text).unwrap();
        corrupt["history"]["nodes"][right.value() as usize][1]["record"]["tag"] = "Unknown".into();
        assert!(decode_project(&corrupt.to_string(), &unavailable).is_err());
    }

    #[test]
    fn graph_binding_roundtrips_with_history_and_rejects_mismatches() {
        let minter = WorkspaceScopedMinter::new("proj-test").unwrap();
        let mint = |scope, index| minter.mint(scope, index);
        let host = make_host(&mint, &phonemes);
        let mut session = SvsSession::new("proj-test", "lead", 480).unwrap();
        let encode = |session: &SvsSession, graphs: &TrackGraphs| {
            encode_project(
                session,
                graphs,
                VoiceBody::Male,
                PitchEngineKind::Portamento,
                &host,
            )
        };
        let mut legacy = serde_json::json!({
            "version": 1, "tpqn": 480, "voice_body": VoiceBody::Male,
            "pitch_engine": PitchEngineKind::Portamento,
            "tracks": [{"id": "lead", "notes": [], "pins": []}]
        });
        for version in [1, 2, 3] {
            legacy["version"] = version.into();
            let loaded = decode_project(&legacy.to_string(), &host).unwrap();
            assert!(loaded.graphs.is_empty());
            assert_eq!(loaded.session.history_pin().value(), 0);
        }
        let mut graph = crate::adapter::graph::archive::test_archive();
        let mut node = graph.current().spec().stages[0].clone();
        node.kind = "external:predictor".into();
        graph
            .append(0, vec![crate::adapter::graph::Edit::Replace(node)])
            .unwrap();
        let reference = graph.reference();
        let mut graphs = TrackGraphs::from([("lead".into(), graph)]);
        let unbound = encode(&session, &graphs).unwrap();
        assert!(decode_project(&unbound, &host).unwrap().graphs.is_empty());
        session
            .set_generation_graph(session.history_pin(), "lead", Some(reference))
            .unwrap();
        assert!(encode(&session, &TrackGraphs::new()).is_err());
        let text = encode(&session, &graphs).unwrap();
        let loaded = decode_project(&text, &host).unwrap();
        let snapshot = loaded.session.snapshot();
        assert_eq!(loaded.session, session);
        assert!(snapshot.can_undo);
        assert_eq!(
            snapshot.track("lead").unwrap().generation_graph,
            Some(reference)
        );
        assert_eq!(loaded.graphs["lead"].reference(), reference);
        let mut project: serde_json::Value = serde_json::from_str(&text).unwrap();
        project["graphs"]["other"] = project["graphs"]["lead"].clone();
        assert!(
            decode_project(&project.to_string(), &host)
                .err()
                .unwrap()
                .contains("重复生成图")
        );
        // Unreferenced host archives do not become project dependencies.
        graphs.insert("orphan".into(), graphs["lead"].clone());
        assert!(encode(&session, &graphs).is_ok());
    }

    #[test]
    fn graph_on_undone_track_is_saved_and_available_after_redo() {
        let minter = WorkspaceScopedMinter::new("archive-track").unwrap();
        let mint = |scope, index| minter.mint(scope, index);
        let host = make_host(&mint, &phonemes);
        let mut session = SvsSession::new("archive-track", "lead", 480).unwrap();
        let root = session.history_pin();
        session.add_vocal_track(root, "harmony").unwrap();
        let graph = crate::adapter::graph::archive::test_archive();
        session
            .set_generation_graph(session.history_pin(), "harmony", Some(graph.reference()))
            .unwrap();
        let tip = session.history_pin();
        session.jump_to(tip, root).unwrap();
        let graphs = TrackGraphs::from([("harmony".into(), graph)]);
        let text = encode_project(
            &session,
            &graphs,
            VoiceBody::Male,
            PitchEngineKind::Portamento,
            &host,
        )
        .unwrap();
        let mut loaded = decode_project(&text, &host).unwrap();
        assert_eq!(loaded.session, session);
        loaded.session.jump_to(root, tip).unwrap();
        let reference = loaded
            .session
            .snapshot()
            .track("harmony")
            .unwrap()
            .generation_graph
            .unwrap();
        assert!(loaded.graphs["harmony"].resolve(reference).is_ok());
    }

    #[test]
    fn project_roundtrip_preserves_pins_phonemes_tempo_and_clean_undo_root() {
        let minter = WorkspaceScopedMinter::new("proj-test").unwrap();
        let mint = |s: u64, i: u64| minter.mint(s, i);
        let host = make_host(&mint, &phonemes);

        let mut n1 = NewNote::new("n1", 0, 480, 62);
        n1.content = NoteContent {
            pitch: 62,
            lyric: Some("li".into()),
            explicit_phonemes: Some(vec![("zh".into(), "l".into()), ("zh".into(), "i".into())]),
            melisma_flag: false,
        };
        let pins = vec![PinUpsert::new(
            "lead",
            "n1",
            PinDraft::PitchOffset(vec![LocalPoint {
                offset_tick: 30,
                value_milli: 900,
            }]),
        )];
        let session = SvsSession::from_score(
            "proj-test",
            vec![parhelion_app::InitialTrack {
                id: "lead".into(),
                notes: vec![n1],
            }],
            480,
            Some(108_000),
            pins,
            &host,
        )
        .unwrap();
        let _ = session.history_pin();

        let json = encode_project(
            &session,
            &TrackGraphs::new(),
            VoiceBody::Male,
            PitchEngineKind::Portamento,
            &host,
        )
        .unwrap();
        let loaded = decode_project(&json, &host).unwrap();
        let snap = loaded.session.snapshot();
        assert_eq!(snap.history_pin.value(), 0);
        assert!(!snap.can_undo);
        assert_eq!(snap.timeline.tempo_events[0].milli_bpm, 108_000);
        assert_eq!(
            snap.note("lead", "n1").unwrap().content.explicit_phonemes,
            Some(vec![
                ("zh".to_owned(), "l".to_owned()),
                ("zh".to_owned(), "i".to_owned())
            ])
        );
        assert_eq!(loaded.voice_body, VoiceBody::Male);
        assert_eq!(loaded.non_effective_pins, None);
        assert_eq!(loaded.session, session);
        assert!(
            loaded
                .session
                .inspect_pins("lead", &host)
                .unwrap()
                .track_passed
        );
    }
}
