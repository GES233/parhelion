use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use parhelion_app::{NoteContent, NoteView};

use super::chimera::{ChimeraAdapter, probe_notes_for_phonemize_node};
use super::execution::{Registry, Target};
use super::graph::Edit;
use super::{AcousticAdapter, ExtraValue, SeamSourceSpec};
use crate::phonetics::tokens_for_syllable;
use crate::pipeline::{Data, PitchEngineKind, RenderJob, Value, prepare_score};
use crate::synth::{VoiceBody, mandarin_lexicon_for_overlay};

fn note(id: &str, start: u64, lyric: &str) -> NoteView {
    NoteView {
        id: id.into(),
        start_tick: start,
        end_tick: start + 480,
        content: NoteContent {
            pitch: 60.into(),
            lyric: Some(lyric.into()),
            explicit_phonemes: None,
            melisma_flag: false,
        },
    }
}

fn overlay_node(id: &str, overlay: Option<&str>) -> super::StageNodeSpec {
    let mut node = ChimeraAdapter::new()
        .dag_spec()
        .stages
        .into_iter()
        .find(|s| s.id == "phonemize")
        .unwrap();
    node.id = id.into();
    if let Some(text) = overlay {
        node.params
            .insert("mandarin_overlay".into(), ExtraValue::Text(text.into()));
    }
    node
}

#[test]
fn node_lexicon_digest_cache_and_default_equivalence() {
    use super::chimera_stages::validate_stage_spec;
    use super::dependencies::{phonology_digest, phonology_digest_for_node};

    let default_node = overlay_node("phonemize", None);
    let default_digest = phonology_digest_for_node(&default_node).unwrap();
    assert_eq!(Some(default_digest.as_str()), phonology_digest());

    let notes = vec![note("n1", 0, "行"), note("n2", 480, "风")];
    let adapter = ChimeraAdapter::new();
    let graph = adapter.dag_spec().instantiate().unwrap();
    let default_probe = probe_notes_for_phonemize_node(&default_node, &notes);
    assert_eq!(
        default_probe,
        adapter.probe_track_phonemes("lead", &notes, &graph),
        "无参数默认节点 probe 与原轨道级 probe 一致"
    );

    let node_a = overlay_node("phon_a", Some("行\thang2\n"));
    let node_b = overlay_node("phon_b", Some("行\txing2\n"));
    let probe_a = probe_notes_for_phonemize_node(&node_a, &notes);
    let probe_b = probe_notes_for_phonemize_node(&node_b, &notes);
    assert_ne!(
        probe_a.by_note.get("n1"),
        probe_b.by_note.get("n1"),
        "hang2 与 xing2 overlay 必须产生不同音素序列"
    );
    assert_ne!(
        phonology_digest_for_node(&node_a).unwrap(),
        phonology_digest_for_node(&node_b).unwrap()
    );
    let same_text_other_node = overlay_node("phon_elsewhere", Some("行\thang2\n"));
    assert_eq!(
        phonology_digest_for_node(&node_a).unwrap(),
        phonology_digest_for_node(&same_text_other_node).unwrap(),
        "digest 不含节点 id"
    );

    let l1 = mandarin_lexicon_for_overlay("行\thang2\n");
    let l2 = mandarin_lexicon_for_overlay("行\thang2\n");
    assert!(Arc::ptr_eq(&l1, &l2), "同 overlay 文本命中同一 Arc 缓存");

    // 音素 token 数差异：有声母音节 vs 零声母音节
    let zhong = probe_notes_for_phonemize_node(
        &overlay_node("p1", Some("中\tzhong1\n")),
        &[note("n1", 0, "中")],
    );
    let a_only = probe_notes_for_phonemize_node(
        &overlay_node("p2", Some("中\ta1\n")),
        &[note("n1", 0, "中")],
    );
    assert_ne!(
        zhong.by_note["n1"].len(),
        a_only.by_note["n1"].len(),
        "zhong1 与 a1 音素 token 数必须不同"
    );

    // 显式 mandarin_overlay 不叠环境词典；无参数节点复用默认环境词典
    let explicit_env_text = crate::adapter::dependencies::dictionary().unwrap();
    let explicit_env_node = overlay_node("phon_env", Some(explicit_env_text));
    assert_eq!(
        phonology_digest_for_node(&explicit_env_node).unwrap(),
        phonology_digest_for_node(&default_node).unwrap(),
        "显式写出与默认相同 overlay 文本得到相同窄化 digest"
    );

    let schema_node = ChimeraAdapter::new()
        .dag_spec()
        .stages
        .into_iter()
        .find(|s| s.kind == "chimera.phonemize")
        .unwrap();
    let mut bad_param = overlay_node("phon_bad", None);
    bad_param
        .params
        .insert("mandarin_overlay".into(), ExtraValue::Int(3));
    assert!(validate_stage_spec(&schema_node, &bad_param).is_err());
    let mut bad_key = overlay_node("phon_bad2", None);
    bad_key
        .params
        .insert("other_key".into(), ExtraValue::Text("x".into()));
    assert!(validate_stage_spec(&schema_node, &bad_key).is_err());
}

#[test]
fn dag_g2p_output_matches_source_probe_per_node_lexicon() {
    use super::chimera_stages::{build_registry, validate_stage_spec};

    let mut dag = ChimeraAdapter::new().dag_spec();
    let phon_a = overlay_node("phon_a", Some("行\thang2\n"));
    let phon_b = overlay_node("phon_b", Some("行\txing2\n"));
    let schema_node = dag
        .stages
        .iter()
        .find(|s| s.kind == "chimera.phonemize")
        .unwrap()
        .clone();
    validate_stage_spec(&schema_node, &phon_a).unwrap();
    validate_stage_spec(&schema_node, &phon_b).unwrap();
    dag.stages.push(phon_a.clone());
    dag.stages.push(phon_b.clone());
    dag.validate().unwrap();

    let graph = dag.instantiate().unwrap();
    let notes = vec![note("n1", 0, "行"), note("n2", 480, "行")];
    let job = RenderJob {
        graph: Some(graph),
        notes: notes.clone(),
        tpqn: 480,
        bpm: 120.0,
        tempo: crate::RenderTempoMap::constant(480, 120.0, 0),
        body: VoiceBody::Female,
        pitch_engine: PitchEngineKind::Portamento,
        pitch_offsets: Vec::new(),
        score_pitches: Vec::new(),
        duration_overrides: Vec::new(),
        start_tick: 0,
    };
    let mut registry: Registry<Value> = Registry::new();
    build_registry(&job, &dag, &mut registry);

    let prepared = prepare_score(&job).unwrap();
    let score_value = Value(Arc::new(Data::Score(Arc::new(prepared))));
    let cancel = AtomicBool::new(false);

    for node in [&phon_a, &phon_b] {
        let plan = dag
            .compile(Target::Output(node.id.as_str(), "phones"), &registry)
            .unwrap();
        let exec = plan.execute(&score_value, &cancel);
        let output = exec.output.expect("Target::Output G2P 执行成功");
        let Data::Phones(phrases) = &*output.0 else {
            panic!("期望 Data::Phones 输出");
        };
        let flat_syls: Vec<_> = phrases.iter().flat_map(|p| p.iter()).collect();
        assert_eq!(flat_syls.len(), notes.len());
        let dag_codes: Vec<Vec<String>> = flat_syls
            .iter()
            .zip(notes.iter())
            .map(|(syl, n)| {
                tokens_for_syllable(syl, n.content.melisma_flag)
                    .into_iter()
                    .map(|t| t.code)
                    .collect()
            })
            .collect();
        let probe = probe_notes_for_phonemize_node(node, &notes);
        for (n, codes) in notes.iter().zip(dag_codes.iter()) {
            assert_eq!(
                probe.by_note.get(&n.id),
                Some(codes),
                "节点 {} 的 DAG G2P 音素序列必须与来源 probe 一致",
                node.id
            );
        }
    }

    let pa = probe_notes_for_phonemize_node(&phon_a, &notes);
    let pb = probe_notes_for_phonemize_node(&phon_b, &notes);
    assert_ne!(pa.by_note["n1"], pb.by_note["n1"]);
}

#[test]
fn dag_seam_sources_structural_validation() {
    let mut dag = ChimeraAdapter::new().dag_spec();
    let phon_b = overlay_node("phon_b", None);
    dag.stages.push(phon_b);
    dag.seam = Some(super::SeamSchemaSpec {
        id: "src-schema".into(),
        version: 1,
        inputs: vec![super::SeamInputSlotSpec {
            name: "dur_in".into(),
            value_schema: super::SeamDeliveryKind::DurationOverrides.expected_value_schema(),
            required: false,
            source: Some("g2p_main".into()),
            delivery: None,
        }],
        sources: vec![SeamSourceSpec {
            name: "g2p_main".into(),
            node: "phon_b".into(),
            port: "phones".into(),
        }],
    });
    dag.validate().unwrap();
    assert_eq!(dag.seam.as_ref().unwrap().to_kernel().inputs.len(), 1);

    let base_graph = dag.instantiate().unwrap();
    for bad_sources in [
        vec![SeamSourceSpec {
            name: " ".into(),
            node: "phon_b".into(),
            port: "phones".into(),
        }],
        vec![
            SeamSourceSpec {
                name: "dup".into(),
                node: "phon_b".into(),
                port: "phones".into(),
            },
            SeamSourceSpec {
                name: "dup".into(),
                node: "phon_b".into(),
                port: "phones".into(),
            },
        ],
        vec![SeamSourceSpec {
            name: "s".into(),
            node: "missing_node".into(),
            port: "phones".into(),
        }],
        vec![SeamSourceSpec {
            name: "s".into(),
            node: "phon_b".into(),
            port: "missing_port".into(),
        }],
        vec![SeamSourceSpec {
            name: "s".into(),
            node: "pitch_stage".into(),
            port: "base".into(),
        }],
    ] {
        let mut bad = dag.clone();
        bad.seam.as_mut().unwrap().sources = bad_sources;
        assert!(bad.validate().is_err());
        assert!(bad.instantiate().is_err());
        assert!(
            base_graph
                .clone()
                .commit(vec![Edit::Seam(bad.seam.clone())])
                .is_err()
        );
    }
}
