use std::collections::BTreeMap;

use parhelion::seam::{ChannelDecl, TrackSeam};
use parhelion_app::{
    AppError, GenerationGraphRef, NewNote, NoteView, PinDraft, PinHost, PinIssueReason, PinStatus,
    SvsSession, TrackPhonemeProbe,
};
use parhelion_host::{WorkspaceScopedMinter, pin_base_digest};

use crate::adapter::chimera::ChimeraAdapter;
use crate::adapter::graph::Edit;
use crate::adapter::graph::archive::{GraphArchive, Template};
use crate::adapter::{
    AcousticAdapter, DagSpec, PortSpec, PortType, SeamInputSlotSpec, SeamSchemaSpec,
};
use crate::pipeline::PitchEngineKind;
use crate::project::{TrackGraphs, decode_project, encode_project};
use crate::synth::VoiceBody;

use super::controller::{SessionController, resolve_seam_schema_in};

fn seam_schema_spec(source: &str) -> SeamSchemaSpec {
    SeamSchemaSpec {
        id: "studio-mix-seam".to_owned(),
        version: 1,
        inputs: vec![SeamInputSlotSpec {
            name: "dur_in".to_owned(),
            value_schema: "phoneme_duration_v2".to_owned(),
            required: false,
            source: Some(source.to_owned()),
        }],
    }
}

fn graph_dag(source: &str) -> DagSpec {
    DagSpec {
        stages: vec![crate::adapter::StageNodeSpec {
            dependency: None,
            id: "render".to_owned(),
            kind: "mock.seam_render".to_owned(),
            params: Default::default(),
            label: "Render".to_owned(),
            inputs: vec![PortSpec::score_input()],
            outputs: vec![PortSpec::required("pcm", PortType::Waveform)],
            supported_pins: vec![],
        }],
        edges: vec![],
        terminal_stage: "render".to_owned(),
        terminal_port: "pcm".to_owned(),
        seam: Some(seam_schema_spec(source)),
    }
}

fn track_seam() -> TrackSeam {
    TrackSeam {
        schema_id: "studio-mix-seam".to_owned(),
        schema_version: 1,
        channels: vec![ChannelDecl {
            id: "duration".to_owned(),
            value_schema: "phoneme_duration_v2".to_owned(),
        }],
        routes: vec![("duration".to_owned(), "dur_in".to_owned())],
    }
}

type SourcePhBox = Box<dyn Fn(&str) -> Option<Option<String>>>;
type SourceProbeBox = Box<dyn Fn(&str, &str, &[NoteView]) -> TrackPhonemeProbe>;

struct TestPorts {
    mint: Box<dyn Fn(u64, u64) -> String>,
    source_ph: SourcePhBox,
    source_probe: SourceProbeBox,
}

impl TestPorts {
    fn new() -> Self {
        let minter = WorkspaceScopedMinter::new("seam-editor-e2e").unwrap();
        let mint = move |seq: u64, idx: u64| minter.mint(seq, idx);
        Self {
            mint: Box::new(mint),
            source_ph: Box::new(|s| match s {
                "srcA" => Some(Some("ph/editor/srcA".to_owned())),
                "srcB" => Some(Some("ph/editor/srcB".to_owned())),
                _ => None,
            }),
            source_probe: Box::new(|_, source, notes| {
                let mut out = TrackPhonemeProbe::default();
                for note in notes {
                    let codes = if source == "srcB" {
                        vec!["b0".into(), "b1".into(), "b2".into()]
                    } else {
                        vec!["a0".into(), "a1".into()]
                    };
                    out.by_note.insert(note.id.clone(), codes);
                }
                out
            }),
        }
    }

    fn host<'a>(
        &'a self,
        graphs: &'a TrackGraphs,
        phonemes: parhelion_app::TrackPhonemeProbeFn<'a>,
    ) -> PinHost<'a> {
        let schema_fn = move |track_id: &str, reference: Option<GenerationGraphRef>| {
            resolve_seam_schema_in(graphs, track_id, reference)
        };
        let schema_ref: parhelion_app::SeamSchemaForFn<'a> = Box::leak(Box::new(schema_fn));
        PinHost {
            digest: &pin_base_digest,
            voicebank_digest: Some("vb/editor/seam-test"),
            phonology_digest: Some("ph/editor/default"),
            phonemes,
            seam_schema_for: Some(schema_ref),
            source_phonology: Some(&*self.source_ph),
            source_phonemes: Some(&*self.source_probe),
            mint_id: &*self.mint,
        }
    }
}

#[test]
fn graph_seam_spec_and_edit_seam_roundtrip_and_optional_json_key() {
    let default_dag = ChimeraAdapter::new().dag_spec();
    assert!(default_dag.seam.is_none());
    let json = serde_json::to_value(&default_dag).unwrap();
    assert!(json.get("seam").is_none(), "seam=None 不得写入 JSON 键");

    let dag = graph_dag("srcA");
    dag.validate().unwrap();
    let spec = dag.seam.as_ref().unwrap();
    assert_eq!(spec.to_kernel().inputs[0].source.as_deref(), Some("srcA"));
    assert_eq!(SeamSchemaSpec::from_kernel(&spec.to_kernel()), *spec);

    let mut bad = graph_dag("srcA");
    bad.seam.as_mut().unwrap().id.clear();
    assert!(bad.validate().is_err());

    let mut archive = GraphArchive::new(
        5,
        Template {
            provider: "mock.seam".into(),
            version: "v1".into(),
            resources: BTreeMap::new(),
            spec: dag,
        },
    )
    .unwrap();
    let r1 = archive
        .append(0, vec![Edit::Seam(Some(seam_schema_spec("srcB")))])
        .unwrap()
        .unwrap();
    assert_eq!(
        archive.resolve(r1).unwrap().spec().seam,
        Some(seam_schema_spec("srcB"))
    );
    let rev0 = GenerationGraphRef {
        graph_id: 5,
        revision: 0,
    };
    assert_eq!(
        archive.resolve(rev0).unwrap().spec().seam,
        Some(seam_schema_spec("srcA"))
    );
    let saved_text = serde_json::to_string(archive.saved()).unwrap();
    let restored: crate::adapter::graph::archive::SavedGraph =
        serde_json::from_str(&saved_text).unwrap();
    let restored = restored.restore().unwrap();
    assert_eq!(
        restored.resolve(rev0).unwrap().spec().seam,
        Some(seam_schema_spec("srcA"))
    );
    assert_eq!(
        restored.resolve(r1).unwrap().spec().seam,
        Some(seam_schema_spec("srcB"))
    );
}

#[test]
fn editor_pin_host_seam_ports_do_not_fabricate_unknown_sources() {
    let editor = crate::Editor::with_audio_mode(true);
    let track = editor.controller.session.snapshot().tracks[0].clone();
    assert_eq!(track.seam, None, "默认 Chimera 轨道不伪造非空 seam");
    let host = editor.pin_host();
    assert!(host.seam_schema_for.is_some());
    assert!(host.source_phonology.is_some());
    assert!(host.source_phonemes.is_some());
    assert_eq!((host.seam_schema_for.unwrap())("lead", None), None);
    assert_eq!(
        (host.source_phonology.unwrap())("definitely-missing-source"),
        None
    );
    let probe = (host.source_phonemes.unwrap())("lead", "definitely-missing-source", &[]);
    assert!(
        !probe.model_errors.is_empty(),
        "未知来源 probe 显式 unsupported"
    );
}

#[test]
fn session_controller_bind_switch_undo_and_project_persistence_keep_sources() {
    let mut session = SvsSession::new("seam-editor-e2e", "lead", 480).unwrap();
    session
        .insert_note(
            session.history_pin(),
            "lead",
            NewNote::new("n1", 0, 480, 60),
        )
        .unwrap();
    let mut ctrl = SessionController::new(session).unwrap();

    // 同一图档案两个 revision：rev0 seam source=srcA，rev1 seam source=srcB
    let mut archive = GraphArchive::new(
        77,
        Template {
            provider: "mock.seam".to_owned(),
            version: "v1".to_owned(),
            resources: BTreeMap::new(),
            spec: graph_dag("srcA"),
        },
    )
    .unwrap();
    let ref_a = GenerationGraphRef {
        graph_id: 77,
        revision: 0,
    };
    let ref_b = archive
        .append(0, vec![Edit::Seam(Some(seam_schema_spec("srcB")))])
        .unwrap()
        .unwrap();
    assert_eq!(ref_b.revision, 1);
    ctrl.track_graphs.insert("lead".to_owned(), archive);

    let ports = TestPorts::new();
    let phonemes = crate::phonetics::probe_from_per_note(&crate::phonetics::kernel_phonemes);
    let graphs_snapshot = ctrl.track_graphs.clone();
    let host = ports.host(&graphs_snapshot, phonemes);

    // 1. 绑定图 A -> 挂载 pin -> Effective
    let bind_a = ctrl
        .bind_track_seam(
            ctrl.session.history_pin(),
            "lead",
            Some(track_seam()),
            Some(ref_a),
        )
        .unwrap();
    assert!(bind_a.changed);
    let track_a = ctrl.session.snapshot().track("lead").unwrap().clone();
    assert_eq!(track_a.seam.as_ref(), Some(&track_seam()));
    assert_eq!(track_a.generation_graph, Some(ref_a));
    // SessionController 自身解析辅助精确到 revision
    assert_eq!(
        ctrl.seam_schema_for_ref("lead", Some(ref_a))
            .unwrap()
            .inputs[0]
            .source
            .as_deref(),
        Some("srcA")
    );
    // 与 graph_for 一致：None 引用解析到档案 revision 0（此时档案 current 已是 revision 1）
    assert_eq!(
        ctrl.seam_schema_for_ref("lead", None).unwrap().inputs[0]
            .source
            .as_deref(),
        Some("srcA")
    );

    ctrl.session
        .upsert_pin(
            ctrl.session.history_pin(),
            "lead",
            "n1",
            PinDraft::Duration {
                index: 0,
                duration_tick: 150,
            },
            &host,
        )
        .unwrap();
    let report_a = ctrl.session.inspect_pins("lead", &host).unwrap();
    assert!(report_a.track_passed);
    assert_eq!(report_a.pins[0].status, PinStatus::Effective);
    let signed_digest = report_a.pins[0].base_digest.clone();

    // 2. 一次绑定切到图 B（槽 source=srcB）：只落一条边，pin 非生效且未重签
    let edges_before_switch = ctrl.session.history_nodes().len();
    let switch = ctrl
        .bind_track_seam(
            ctrl.session.history_pin(),
            "lead",
            Some(track_seam()),
            Some(ref_b),
        )
        .unwrap();
    assert!(switch.changed);
    assert_eq!(ctrl.session.history_nodes().len(), edges_before_switch + 1);
    let after_switch = ctrl.session.snapshot().track("lead").unwrap().clone();
    assert_eq!(after_switch.generation_graph, Some(ref_b));
    assert_eq!(after_switch.seam.as_ref(), Some(&track_seam()));
    let report_b = ctrl.session.inspect_pins("lead", &host).unwrap();
    assert!(!report_b.track_passed);
    assert_eq!(report_b.pins[0].status, PinStatus::NeedsReview);
    assert_eq!(report_b.pins[0].reasons, vec![PinIssueReason::BaseChanged]);
    assert_eq!(report_b.pins[0].base_digest, signed_digest, "未自动重签");

    // 兼容性预检失败：schema_version 不匹配 -> 不落边、不改图绑定
    let mut wrong_version = track_seam();
    wrong_version.schema_version = 99;
    let pin_before_reject = ctrl.session.history_pin();
    assert!(matches!(
        ctrl.bind_track_seam(pin_before_reject, "lead", Some(wrong_version), Some(ref_b),),
        Err(AppError::Rejected(_))
    ));
    assert_eq!(ctrl.session.history_pin(), pin_before_reject);

    // 3. 一次 undo：图引用与接缝绑定一起回到图 A，pin 恢复 Effective
    let undone = ctrl.session.undo(pin_before_reject).unwrap();
    assert!(undone.changed);
    let track_undo = ctrl.session.snapshot().track("lead").unwrap().clone();
    assert_eq!(track_undo.generation_graph, Some(ref_a));
    assert_eq!(track_undo.seam.as_ref(), Some(&track_seam()));
    let report_undo = ctrl.session.inspect_pins("lead", &host).unwrap();
    assert!(report_undo.track_passed);
    assert_eq!(report_undo.pins[0].status, PinStatus::Effective);
    assert_eq!(report_undo.pins[0].base_digest, signed_digest);

    // 4. 生产工程 JSON 持久化往返：TrackSeam 与 DagSpec.seam 均恢复，恢复不需要 PinHost
    let text = encode_project(
        &ctrl.session,
        &ctrl.track_graphs,
        VoiceBody::Female,
        PitchEngineKind::Portamento,
        &host,
    )
    .unwrap();
    assert!(text.contains("studio-mix-seam"));
    assert!(text.contains("srcA") && text.contains("srcB"));

    let loaded = decode_project(&text, &host).unwrap();
    assert_eq!(loaded.session, ctrl.session);
    let loaded_track = loaded.session.snapshot().track("lead").unwrap().clone();
    assert_eq!(loaded_track.seam, Some(track_seam()));
    assert_eq!(loaded_track.generation_graph, Some(ref_a));

    let graphs_b = loaded.graphs["lead"]
        .resolve(ref_b)
        .unwrap()
        .spec()
        .seam
        .as_ref()
        .map(SeamSchemaSpec::to_kernel)
        .unwrap();
    assert_eq!(
        graphs_b.inputs[0].source.as_deref(),
        Some("srcB"),
        "图 B revision 的 seam spec 完整持久化恢复"
    );
    assert_eq!(loaded.graphs["lead"].reference(), ref_a);

    let loaded_phonemes = crate::phonetics::probe_from_per_note(&crate::phonetics::kernel_phonemes);
    let loaded_host = ports.host(&loaded.graphs, loaded_phonemes);
    let loaded_report = loaded.session.inspect_pins("lead", &loaded_host).unwrap();
    assert_eq!(loaded_report, report_undo);
    assert_eq!(
        ctrl.session.inspect_pins("lead", &host).unwrap(),
        loaded_report
    );
}
