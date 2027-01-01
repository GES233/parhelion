//! Demo 私有 JSON 工程文件 v6（非 NeumeCore 正式交换格式）。
//! 完整保存会话保留窗口内的历史与所有分支图引用，无声库恢复，不重新签署手调。
//! v6 锁定节点执行依赖与默认图。不迁移未发布的旧格式。

pub mod generated;
mod history;
pub mod midi;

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

#[cfg(test)]
use parhelion_app::{LocalPoint, NewNote, NoteContent, PinDraft, PinUpsert};
use parhelion_app::{PinHost, SvsSession};
use serde::{Deserialize, Serialize};

use crate::pipeline::PitchEngineKind;
use crate::synth::VoiceBody;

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
    // Unbound historical tracks still need the exact default graph they used.
    // This is persistence data, not a new semantic history edge.
    let mut next_id = graphs
        .values()
        .map(|g| g.reference().graph_id)
        .max()
        .unwrap_or(0);
    for node in session.history_nodes() {
        for track in session
            .snapshot_at(node.pin)
            .map_err(|e| e.to_string())?
            .tracks
        {
            if saved_graphs.contains_key(&track.id) {
                continue;
            }
            let archive = if let Some(graph) = graphs.get(&track.id) {
                graph.clone()
            } else {
                use crate::adapter::AcousticAdapter;
                next_id = next_id.checked_add(1).ok_or("生成图身份耗尽")?;
                GraphArchive::new(
                    next_id,
                    crate::adapter::graph::archive::Template {
                        provider: "chimera.physical".into(),
                        version: "chimera.v1".into(),
                        resources: BTreeMap::new(),
                        spec: crate::adapter::chimera::ChimeraAdapter::new().dag_spec(),
                    },
                )?
            };
            saved_graphs.insert(track.id, archive.saved().clone());
        }
    }
    let project = ProjectHistory {
        version: 6,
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
    for node in session.history_nodes() {
        for track in session
            .snapshot_at(node.pin)
            .map_err(|e| e.to_string())?
            .tracks
        {
            if !graphs.contains_key(&track.id) {
                return Err(format!("轨道 {} 缺少锁定的默认图", track.id));
            }
        }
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
    if value.get("version").and_then(serde_json::Value::as_u64) != Some(6) {
        return Err("不支持的工程格式：需要 JSON v6；未发布旧格式不做迁移".into());
    }
    let _ = host;
    decode_history(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use parhelion_host::{WorkspaceScopedMinter, pin_base_digest};

    #[test]
    fn unbound_defaults_keep_missing_dependencies_on_load_and_resave() {
        let minter = WorkspaceScopedMinter::new("locked-default").unwrap();
        let mint = |scope, index| minter.mint(scope, index);
        let host = make_host(&mint, &phonemes);
        let mut session = SvsSession::new("locked-default", "lead", 480).unwrap();
        session
            .insert_note(session.history_pin(), "lead", NewNote::new("n", 0, 120, 60))
            .unwrap();
        let text = encode_project(
            &session,
            &TrackGraphs::new(),
            VoiceBody::Female,
            PitchEngineKind::Portamento,
            &host,
        )
        .unwrap();
        let mut value: serde_json::Value = serde_json::from_str(&text).unwrap();
        value["graphs"]["lead"]["template"]["spec"]["stages"][0]["dependency"]["resources"]["mandarin-overlay"] =
            "uninstalled-dictionary".into();
        let loaded = decode_project(&value.to_string(), &host).unwrap();
        assert_eq!(loaded.session, session);
        let default = loaded.graphs["lead"].current().clone();
        let job = crate::pipeline::RenderJob {
            graph: Some(default.clone()),
            notes: session.snapshot().track("lead").unwrap().notes.clone(),
            tpqn: 480,
            bpm: 120.0,
            tempo: crate::RenderTempoMap::constant(480, 120.0, 0),
            body: VoiceBody::Female,
            pitch_engine: PitchEngineKind::Portamento,
            pitch_offsets: Vec::new(),
            score_pitches: Vec::new(),
            duration_overrides: Vec::new(),
            start_tick: 0,
            port_deliveries: None,
        };
        let failure = crate::pipeline::run_pipeline(
            &job,
            Default::default(),
            &std::sync::atomic::AtomicBool::new(false),
        )
        .err()
        .unwrap();
        assert!(failure.contains("phonemize") && failure.contains("依赖不匹配"));
        let saved = encode_project(
            &loaded.session,
            &loaded.graphs,
            loaded.voice_body,
            loaded.pitch_engine,
            &host,
        )
        .unwrap();
        let restored = decode_project(&saved, &host).unwrap();
        assert_eq!(restored.graphs["lead"].current().spec(), default.spec());
        value["graphs"].as_object_mut().unwrap().remove("lead");
        assert!(
            decode_project(&value.to_string(), &host)
                .err()
                .unwrap()
                .contains("默认图")
        );
    }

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
        ph: &'a (dyn Fn(&NoteContent) -> Option<Vec<String>> + Send + Sync),
    ) -> PinHost<'a> {
        PinHost {
            digest: &pin_base_digest,
            voicebank_digest: Some("vb-test"),
            phonology_digest: Some("ph-test"),
            phonemes: crate::phonetics::probe_from_per_note(ph),
            seam_schema_for: None,
            source_phonology: None,
            source_phonemes: None,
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
            phonemes: std::sync::Arc::new(|_: &str, _: &[parhelion_app::NoteView]| {
                panic!("restore must not resolve phonology")
            }),
            seam_schema_for: None,
            source_phonology: None,
            source_phonemes: None,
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
                PinDraft::PitchOffset(vec![LocalPoint::from_offset_milli(30, 900)]),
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
            assert!(decode_project(&legacy.to_string(), &host).is_err());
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
        assert_eq!(decode_project(&unbound, &host).unwrap().graphs.len(), 1);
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
        session
            .rename_vocal_track(session.history_pin(), "harmony", Some("副歌".into()))
            .unwrap();
        let graph = crate::adapter::graph::archive::test_archive();
        session
            .set_generation_graph(session.history_pin(), "harmony", Some(graph.reference()))
            .unwrap();
        let tip = session.history_pin();
        let removed = session
            .remove_vocal_track(tip, "harmony")
            .unwrap()
            .history_pin;
        session.jump_to(removed, root).unwrap();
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
        assert_eq!(
            loaded
                .session
                .snapshot()
                .track("harmony")
                .unwrap()
                .name
                .as_deref(),
            Some("副歌")
        );
        loaded.session.redo(tip).unwrap();
        assert!(loaded.session.snapshot().track("harmony").is_none());
    }

    #[test]
    fn project_roundtrip_preserves_pins_phonemes_tempo_and_clean_undo_root() {
        let minter = WorkspaceScopedMinter::new("proj-test").unwrap();
        let mint = |s: u64, i: u64| minter.mint(s, i);
        let host = make_host(&mint, &phonemes);

        let mut n1 = NewNote::new("n1", 0, 480, 62);
        n1.content = NoteContent {
            pitch: 62.into(),
            lyric: Some("li".into()),
            explicit_phonemes: Some(vec![("zh".into(), "l".into()), ("zh".into(), "i".into())]),
            melisma_flag: false,
        };
        let pins = vec![PinUpsert::new(
            "lead",
            "n1",
            PinDraft::PitchOffset(vec![LocalPoint::from_offset_milli(30, 900)]),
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

    #[test]
    fn json_v6_roundtrip_preserves_segmented_tempo_time_sigs_and_branches() {
        let minter = WorkspaceScopedMinter::new("proj-timeline-test").unwrap();
        let mint = |s: u64, i: u64| minter.mint(s, i);
        let host = make_host(&mint, &phonemes);

        let mut session = SvsSession::new("proj-timeline", "lead", 480).unwrap();
        session
            .insert_note(
                session.history_pin(),
                "lead",
                NewNote::new("n0", 8400, 10080, 60),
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
        let branch_a = session.history_pin();

        session.jump_to(branch_a, session.root_pin()).unwrap();
        session
            .set_tempo_milli_bpm(session.history_pin(), 110_000)
            .unwrap();
        let branch_b = session.history_pin();
        session.jump_to(branch_b, branch_a).unwrap();

        let json = encode_project(
            &session,
            &TrackGraphs::new(),
            VoiceBody::Female,
            PitchEngineKind::Portamento,
            &host,
        )
        .unwrap();
        let loaded = decode_project(&json, &host).unwrap();
        assert_eq!(loaded.session, session);
        assert_eq!(loaded.session.history_pin(), branch_a);
        assert_eq!(
            loaded.session.snapshot().timeline.time_sigs,
            vec![(1, (4, 4)), (5, (3, 4))]
        );
        assert_eq!(
            loaded
                .session
                .snapshot_at(branch_b)
                .unwrap()
                .timeline
                .tempo_events[0]
                .milli_bpm,
            110_000
        );
        for node in session.history_nodes() {
            assert_eq!(
                loaded.session.timeline_changes_at(node.pin).unwrap(),
                session.timeline_changes_at(node.pin).unwrap()
            );
        }

        let branch_a_parent = session
            .history_nodes()
            .into_iter()
            .find(|n| n.pin == branch_a)
            .and_then(|n| n.parent)
            .unwrap();
        let mut reopened = loaded.session;
        reopened.undo(reopened.history_pin()).unwrap();
        assert!(
            reopened
                .snapshot()
                .timeline
                .tempo_events
                .iter()
                .all(|e| e.tick != 9120)
        );
        assert_eq!(reopened.history_pin(), branch_a_parent);
        reopened.redo(reopened.history_pin()).unwrap();
        assert_eq!(reopened, session);
    }

    #[test]
    fn host_v6_missing_extras_seam_decodes_as_none_without_provider_or_resign() {
        let minter = WorkspaceScopedMinter::new("v6-missing-seam").unwrap();
        let mint = |scope, index| minter.mint(scope, index);
        let host = make_host(&mint, &phonemes);
        let mut session = SvsSession::new("v6-missing-seam", "lead", 480).unwrap();
        let mut note = NewNote::new("n", 0, 480, 60);
        note.content.lyric = Some("风".into());
        session
            .insert_note(session.history_pin(), "lead", note)
            .unwrap();
        session
            .upsert_pin(
                session.history_pin(),
                "lead",
                "n",
                PinDraft::PitchOffset(vec![LocalPoint::from_offset_milli(0, 500)]),
                &host,
            )
            .unwrap();
        session
            .set_track_seam(
                session.history_pin(),
                "lead",
                Some(parhelion::seam::TrackSeam {
                    schema_id: "v6-test-seam".into(),
                    schema_version: 1,
                    channels: vec![parhelion::seam::ChannelDecl {
                        id: "pitch_offset".into(),
                        value_schema: "pitch_offset_v2".into(),
                    }],
                    routes: vec![],
                }),
            )
            .unwrap();

        let text = encode_project(
            &session,
            &TrackGraphs::new(),
            VoiceBody::Female,
            PitchEngineKind::Portamento,
            &host,
        )
        .unwrap();
        let normal = decode_project(&text, &host).unwrap();
        assert_eq!(normal.session, session, "显式 seam 正常往返");

        let poison_digest = |_: &parhelion::pin_lifecycle::PinBase| -> String {
            panic!("decode_project 不得调用 PinHost.digest")
        };
        let poison_mint =
            |_: u64, _: u64| -> String { panic!("decode_project 不得调用 PinHost.mint_id") };
        let poison_phonemes: parhelion_app::TrackPhonemeProbeFn<'_> =
            std::sync::Arc::new(|_, _| panic!("decode_project 不得调用 PinHost.phonemes"));
        let poison_host = PinHost {
            digest: &poison_digest,
            voicebank_digest: None,
            phonology_digest: None,
            phonemes: poison_phonemes,
            seam_schema_for: None,
            source_phonology: None,
            source_phonemes: None,
            mint_id: &poison_mint,
        };
        let intact_poison = decode_project(&text, &poison_host).unwrap();
        assert_eq!(
            intact_poison.session, session,
            "显式 seam 解码不调用 PinHost"
        );

        let mut legacy_value: serde_json::Value = serde_json::from_str(&text).unwrap();
        let raw_text = serde_json::to_string(&legacy_value).unwrap();
        assert!(
            raw_text.contains("PutTrackExtras"),
            "历史里应含 PutTrackExtras 命令记录"
        );

        fn strip_extras_seam(v: &mut serde_json::Value, count: &mut usize) {
            match v {
                serde_json::Value::Object(map) => {
                    if map.contains_key("unimplemented")
                        && map.contains_key("generation_graph")
                        && map.remove("seam").is_some()
                    {
                        *count += 1;
                    }
                    for child in map.values_mut() {
                        strip_extras_seam(child, count);
                    }
                }
                serde_json::Value::Array(items) => {
                    for child in items {
                        strip_extras_seam(child, count);
                    }
                }
                _ => {}
            }
        }
        let mut removed = 0;
        strip_extras_seam(&mut legacy_value, &mut removed);
        assert!(
            removed >= 2,
            "轨道 extras 与命令 extras 的 seam 键均被移除，实际 {removed}"
        );

        let legacy_text = serde_json::to_string(&legacy_value).unwrap();
        let loaded = decode_project(&legacy_text, &poison_host)
            .expect("缺 seam 键的旧 v6 应能解码且全程不调用 PinHost");
        assert!(
            loaded
                .session
                .snapshot()
                .tracks
                .iter()
                .all(|t| t.seam.is_none()),
            "缺 seam 键全部按未绑定 None 处理"
        );
        assert_eq!(
            loaded.session.history_nodes().len(),
            session.history_nodes().len(),
            "历史节点结构保持"
        );
        // 原签名原样保留（恢复默认通道后 pin 原 base_digest 不变、无需重签）
        let restored_check = loaded.session.inspect_pins("lead", &host).unwrap();
        assert_eq!(restored_check.pins.len(), 1);
        let orig_check = session.inspect_pins("lead", &host).unwrap();
        assert_eq!(
            restored_check.pins[0].base_digest,
            orig_check.pins[0].base_digest
        );
        assert_eq!(
            restored_check.pins[0].status,
            parhelion_app::PinStatus::Effective
        );

        for bad_ver in [5_u32, 7_u32] {
            let mut bad_v = legacy_value.clone();
            bad_v["version"] = serde_json::json!(bad_ver);
            assert!(decode_project(&bad_v.to_string(), &poison_host).is_err());
        }
        let mut extra_root = legacy_value.clone();
        extra_root["unexpected_field"] = serde_json::json!(true);
        assert!(decode_project(&extra_root.to_string(), &poison_host).is_err());

        let mut extra_extras = legacy_value.clone();
        fn inject_extras_extra(v: &mut serde_json::Value, done: &mut bool) {
            match v {
                serde_json::Value::Object(map) => {
                    if !*done
                        && map.contains_key("unimplemented")
                        && map.contains_key("generation_graph")
                    {
                        map.insert("extra_extras_key".into(), serde_json::json!(1));
                        *done = true;
                    }
                    for child in map.values_mut() {
                        inject_extras_extra(child, done);
                    }
                }
                serde_json::Value::Array(items) => {
                    for child in items {
                        inject_extras_extra(child, done);
                    }
                }
                _ => {}
            }
        }
        let mut injected = false;
        inject_extras_extra(&mut extra_extras, &mut injected);
        assert!(injected);
        assert!(decode_project(&extra_extras.to_string(), &poison_host).is_err());
    }
}
