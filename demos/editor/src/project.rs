//! Demo 私有 JSON 工程文件 v3（非 NeumeCore 正式交换格式）。
//!
//! 保存：轨道音符（含显式音素与连音标志）、工程速度、试听配置与全部存活手调（含原底料摘要）。
//! 恢复：经 `SvsSession::from_score` 建立干净根 History（打开工程不污染撤销栈），
//! 原有未解决冲突与越界手调原样恢复，绝不静默重签或丢弃。

use crate::adapter::graph::archive::{GraphArchive, SavedGraph};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub type TrackGraphs = BTreeMap<String, GraphArchive>;

use parhelion_app::{
    LocalPoint, NewNote, NoteContent, PinDraft, PinHost, PinUpsert, PinView, SvsSession,
};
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

fn saved_pin_from_view(pin: &PinView) -> Option<SavedPin> {
    match pin.kind {
        parhelion_app::PinKind::PitchOffset => Some(SavedPin {
            note_id: pin.note_id.clone(),
            kind: SavedPinKind::PitchOffset,
            points: pin
                .points
                .iter()
                .map(|p| (p.offset_tick, p.value_milli))
                .collect(),
            duration: None,
            segment_unit: None,
            segment_member: None,
            base_digest: pin.base_digest.clone(),
        }),
        parhelion_app::PinKind::ScorePitch => Some(SavedPin {
            note_id: pin.note_id.clone(),
            kind: SavedPinKind::ScorePitch,
            points: pin
                .points
                .iter()
                .map(|p| (p.offset_tick, p.value_milli))
                .collect(),
            duration: None,
            segment_unit: None,
            segment_member: None,
            base_digest: pin.base_digest.clone(),
        }),
        parhelion_app::PinKind::Duration => {
            let seg = pin.durations.first()?;
            Some(SavedPin {
                note_id: pin.note_id.clone(),
                kind: SavedPinKind::Duration,
                points: Vec::new(),
                duration: Some((seg.index, seg.duration_tick)),
                segment_unit: Some(seg.unit.clone()),
                segment_member: Some(seg.member),
                base_digest: pin.base_digest.clone(),
            })
        }
        parhelion_app::PinKind::PitchCurve | parhelion_app::PinKind::ModelOutput => None,
    }
}

pub fn save_project(
    path: &Path,
    session: &SvsSession,
    graphs: &TrackGraphs,
    voice_body: VoiceBody,
    pitch_engine: PitchEngineKind,
    host: &PinHost<'_>,
) -> Result<(), String> {
    let text = encode_project(session, graphs, voice_body, pitch_engine, host)?;
    std::fs::write(path, text).map_err(|error| {
        if error.kind() == std::io::ErrorKind::PermissionDenied {
            format!("无权写入 {}，请换到可写目录后再保存。", path.display())
        } else {
            format!("写入工程文件失败（{}）：{error}", path.display())
        }
    })
}

pub fn encode_project(
    session: &SvsSession,
    graphs: &TrackGraphs,
    voice_body: VoiceBody,
    pitch_engine: PitchEngineKind,
    host: &PinHost<'_>,
) -> Result<String, String> {
    let snapshot = session.snapshot();
    if let Some(id) = graphs.keys().find(|id| snapshot.track(id).is_none()) {
        return Err(format!("生成图对应的轨道不存在：{id}"));
    }
    let tempo = snapshot
        .timeline
        .tempo_events
        .iter()
        .find(|event| event.tick == 0)
        .map(|event| event.milli_bpm)
        .unwrap_or(120_000);
    let mut tracks = Vec::with_capacity(snapshot.tracks.len());
    let mut ids = BTreeSet::new();
    for track in &snapshot.tracks {
        let graph = graphs.get(&track.id);
        if track.generation_graph != graph.map(GraphArchive::reference) {
            return Err(format!("轨道 {} 的生成图引用与档案不一致", track.id));
        }
        if let Some(reference) = track.generation_graph
            && !ids.insert(reference.graph_id)
        {
            return Err(format!("重复生成图身份 {}", reference.graph_id));
        }
        let check = session
            .inspect_pins(&track.id, host)
            .map_err(|error| format!("读取轨道手调失败：{error}"))?;
        let pins: Vec<SavedPin> = check.pins.iter().filter_map(saved_pin_from_view).collect();
        tracks.push(SavedTrack {
            graph: graph.map(|archive| archive.saved().clone()),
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
                    explicit_phonemes: note.content.explicit_phonemes.clone(),
                    melisma_flag: note.content.melisma_flag,
                })
                .collect(),
            pins,
        });
    }
    let project = ProjectFile {
        version: 3,
        tpqn: snapshot.timeline.tpqn,
        project_tempo_milli_bpm: Some(tempo),
        preview_bpm: None,
        voice_body,
        pitch_engine,
        tracks,
    };
    serde_json::to_string_pretty(&project).map_err(|error| format!("序列化工程失败：{error}"))
}

pub struct LoadedProject {
    pub graphs: TrackGraphs,
    pub session: SvsSession,
    pub project_tempo_milli_bpm: u64,
    pub voice_body: VoiceBody,
    pub pitch_engine: PitchEngineKind,
    pub initial_track: String,
    pub non_effective_pins: usize,
}

pub fn load_project(path: &Path, host: &PinHost<'_>) -> Result<LoadedProject, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("读取工程文件失败（{}）：{error}", path.display()))?;
    decode_project(&text, host)
}

pub fn decode_project(text: &str, host: &PinHost<'_>) -> Result<LoadedProject, String> {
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
        graphs,
        session,
        project_tempo_milli_bpm: tempo,
        voice_body: project.voice_body,
        pitch_engine: project.pitch_engine,
        initial_track: first_track.id.clone(),
        non_effective_pins,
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
    fn graph_binding_roundtrips_at_clean_root_and_rejects_mismatches() {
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
        let mut legacy: serde_json::Value =
            serde_json::from_str(&encode(&session, &TrackGraphs::new()).unwrap()).unwrap();
        for version in [1, 2] {
            legacy["version"] = version.into();
            assert!(
                decode_project(&legacy.to_string(), &host)
                    .unwrap()
                    .graphs
                    .is_empty()
            );
        }
        let mut graph = crate::adapter::graph::archive::test_archive();
        let mut node = graph.current().spec().stages[0].clone();
        node.kind = "external:predictor".into();
        graph
            .append(0, vec![crate::adapter::graph::Edit::Replace(node)])
            .unwrap();
        let reference = graph.reference();
        let mut graphs = TrackGraphs::from([("lead".into(), graph)]);
        assert!(encode(&session, &graphs).is_err());
        session
            .set_generation_graph(session.history_pin(), "lead", Some(reference))
            .unwrap();
        assert!(encode(&session, &TrackGraphs::new()).is_err());
        let text = encode(&session, &graphs).unwrap();
        let loaded = decode_project(&text, &host).unwrap();
        let snapshot = loaded.session.snapshot();
        assert_eq!(snapshot.history_pin.value(), 0);
        assert!(!snapshot.can_undo);
        assert_eq!(
            snapshot.track("lead").unwrap().generation_graph,
            Some(reference)
        );
        assert_eq!(loaded.graphs["lead"].reference(), reference);
        let mut project: serde_json::Value = serde_json::from_str(&text).unwrap();
        let mut duplicate = project["tracks"][0].clone();
        duplicate["id"] = "other".into();
        project["tracks"].as_array_mut().unwrap().push(duplicate);
        assert!(
            decode_project(&project.to_string(), &host)
                .err()
                .unwrap()
                .contains("重复生成图")
        );
        graphs.insert("orphan".into(), graphs["lead"].clone());
        assert!(encode(&session, &graphs).is_err());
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
        assert_eq!(loaded.non_effective_pins, 0);
        assert!(
            loaded
                .session
                .inspect_pins("lead", &host)
                .unwrap()
                .track_passed
        );
    }
}
