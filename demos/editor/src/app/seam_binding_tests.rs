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
    AcousticAdapter, DagSpec, GraphBoundarySpec, PortSpec, PortType, SeamInputSlotSpec,
};
use crate::pipeline::PitchEngineKind;
use crate::project::{TrackGraphs, decode_project, encode_project};
use crate::synth::VoiceBody;

use super::controller::{SessionController, resolve_seam_schema_in};

fn seam_schema_spec(source: &str) -> GraphBoundarySpec {
    GraphBoundarySpec {
        id: "studio-mix-seam".to_owned(),
        version: 1,
        inputs: vec![SeamInputSlotSpec {
            name: "dur_in".to_owned(),
            value_schema: "phoneme_duration_v2".to_owned(),
            required: false,
            source: Some(source.to_owned()),
            delivery: None,
        }],
        sources: Vec::new(),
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

type SourcePhBox = Box<dyn Fn(&str, Option<GenerationGraphRef>, &str) -> Option<Option<String>>>;
type SourceProbeBox =
    Box<dyn Fn(&str, Option<GenerationGraphRef>, &str, &[NoteView]) -> TrackPhonemeProbe>;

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
            source_ph: Box::new(|_, _, s| match s {
                "srcA" => Some(Some("ph/editor/srcA".to_owned())),
                "srcB" => Some(Some("ph/editor/srcB".to_owned())),
                _ => None,
            }),
            source_probe: Box::new(|_, _, source, notes| {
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
    assert_eq!(GraphBoundarySpec::from_kernel(&spec.to_kernel()), *spec);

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
        (host.source_phonology.unwrap())("lead", None, "definitely-missing-source"),
        None
    );
    let probe = (host.source_phonemes.unwrap())("lead", None, "definitely-missing-source", &[]);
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
        .map(GraphBoundarySpec::to_kernel)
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

fn multi_slot_spec(inputs: Vec<SeamInputSlotSpec>) -> GraphBoundarySpec {
    GraphBoundarySpec {
        id: "studio-mix-seam".to_owned(),
        version: 1,
        inputs,
        sources: Vec::new(),
    }
}

fn slot_spec(name: &str, vs: &str, source: Option<&str>) -> SeamInputSlotSpec {
    SeamInputSlotSpec {
        name: name.to_owned(),
        value_schema: vs.to_owned(),
        required: false,
        source: source.map(str::to_owned),
        delivery: None,
    }
}

fn two_channel_track_seam() -> TrackSeam {
    TrackSeam {
        schema_id: "studio-mix-seam".to_owned(),
        schema_version: 1,
        channels: vec![
            parhelion::seam::ChannelDecl {
                id: "duration".to_owned(),
                value_schema: "phoneme_duration_v2".to_owned(),
            },
            parhelion::seam::ChannelDecl {
                id: "pitch".to_owned(),
                value_schema: "pitch/v1".to_owned(),
            },
        ],
        routes: vec![
            ("duration".to_owned(), "dur_in".to_owned()),
            ("pitch".to_owned(), "pitch_in".to_owned()),
        ],
    }
}

fn dag_with_seam(seam: Option<GraphBoundarySpec>) -> DagSpec {
    DagSpec {
        seam,
        ..graph_dag("srcA")
    }
}

#[test]
fn controller_bind_track_seam_requires_declared_seam_and_strict_compatibility() {
    let session = SvsSession::new("ctrl-strict-bind", "lead", 480).unwrap();
    let mut ctrl = SessionController::new(session).unwrap();
    ctrl.session
        .insert_note(
            ctrl.session.history_pin(),
            "lead",
            NewNote::new("n1", 0, 480, 60),
        )
        .unwrap();

    let mut archive = GraphArchive::new(
        101,
        Template {
            provider: "mock.seam".to_owned(),
            version: "v1".to_owned(),
            resources: BTreeMap::new(),
            spec: graph_dag("srcA"),
        },
    )
    .unwrap();
    let ref_seam = GenerationGraphRef {
        graph_id: 101,
        revision: 0,
    };
    let ref_no_seam = archive.append(0, vec![Edit::Seam(None)]).unwrap().unwrap();
    assert!(archive.resolve(ref_no_seam).unwrap().spec().seam.is_none());
    ctrl.track_graphs.insert("lead".to_owned(), archive);

    let graph_archive_json = |ctrl: &SessionController| {
        serde_json::to_string(ctrl.track_graphs["lead"].saved()).unwrap()
    };

    let seam = track_seam();
    let mut wrong_id = seam.clone();
    wrong_id.schema_id = "other-seam-id".to_owned();
    let mut wrong_ver = seam.clone();
    wrong_ver.schema_version = 2;
    let mut wrong_vs = seam.clone();
    wrong_vs.channels[0].value_schema = "wrong_value_schema".to_owned();

    for target in [
        Some(ref_no_seam),
        Some(GenerationGraphRef {
            graph_id: 999_999,
            revision: 42,
        }),
    ] {
        let pin_before = ctrl.session.history_pin();
        let snap_before = ctrl.session.snapshot();
        let edges_before = ctrl.session.history_nodes().len();
        let archive_before = graph_archive_json(&ctrl);
        assert!(matches!(
            ctrl.bind_track_seam(pin_before, "lead", Some(seam.clone()), target),
            Err(AppError::Rejected(_))
        ));
        assert_eq!(ctrl.session.history_pin(), pin_before);
        assert_eq!(ctrl.session.snapshot(), snap_before);
        assert_eq!(ctrl.session.history_nodes().len(), edges_before);
        assert_eq!(graph_archive_json(&ctrl), archive_before);
    }

    for bad_seam in [wrong_id, wrong_ver, wrong_vs] {
        let pin_before = ctrl.session.history_pin();
        let edges_before = ctrl.session.history_nodes().len();
        let archive_before = graph_archive_json(&ctrl);
        assert!(matches!(
            ctrl.bind_track_seam(pin_before, "lead", Some(bad_seam), Some(ref_seam)),
            Err(AppError::Rejected(_))
        ));
        assert_eq!(ctrl.session.history_pin(), pin_before);
        assert_eq!(ctrl.session.history_nodes().len(), edges_before);
        assert_eq!(graph_archive_json(&ctrl), archive_before);
    }

    // 纯 SvsSession::bind_track_seam 是纯数据原子写，不做图 schema 预检
    let pure_outcome = ctrl
        .session
        .bind_track_seam(
            ctrl.session.history_pin(),
            "lead",
            Some(track_seam()),
            Some(ref_no_seam),
        )
        .unwrap();
    assert!(pure_outcome.changed);
    assert_eq!(
        ctrl.session.snapshot().track("lead").unwrap().seam,
        Some(track_seam())
    );
    ctrl.session.undo(ctrl.session.history_pin()).unwrap();

    // target_seam = None 解绑允许通过，不要求目标图声明 seam
    let unbind = ctrl
        .bind_track_seam(ctrl.session.history_pin(), "lead", None, Some(ref_no_seam))
        .unwrap();
    assert!(unbind.changed);
    let track = ctrl.session.snapshot().track("lead").unwrap().clone();
    assert_eq!(track.seam, None);
    assert_eq!(track.generation_graph, Some(ref_no_seam));
}

#[test]
fn controller_graph_switch_exploration_keeps_seam_and_undo_restores_effective_pins() {
    let mut session = SvsSession::new("ctrl-graph-explore", "lead", 480).unwrap();
    session
        .insert_note(
            session.history_pin(),
            "lead",
            NewNote::new("n1", 0, 480, 60),
        )
        .unwrap();
    session
        .insert_note(
            session.history_pin(),
            "lead",
            NewNote::new("n2", 480, 960, 62),
        )
        .unwrap();
    let mut ctrl = SessionController::new(session).unwrap();

    let initial_spec = multi_slot_spec(vec![
        slot_spec("dur_in", "phoneme_duration_v2", Some("srcA")),
        slot_spec("pitch_in", "pitch/v1", Some("srcA")),
    ]);
    let archive = GraphArchive::new(
        102,
        Template {
            provider: "mock.seam".to_owned(),
            version: "v1".to_owned(),
            resources: BTreeMap::new(),
            spec: dag_with_seam(Some(initial_spec.clone())),
        },
    )
    .unwrap();
    let ref_a = GenerationGraphRef {
        graph_id: 102,
        revision: 0,
    };
    ctrl.track_graphs.insert("lead".to_owned(), archive);

    let ports = TestPorts::new();
    let bind = ctrl
        .bind_track_seam(
            ctrl.session.history_pin(),
            "lead",
            Some(two_channel_track_seam()),
            Some(ref_a),
        )
        .unwrap();
    assert!(bind.changed);
    let seam_pinned = ctrl
        .session
        .snapshot()
        .track("lead")
        .unwrap()
        .seam
        .clone()
        .unwrap();

    {
        let phonemes = crate::phonetics::probe_from_per_note(&crate::phonetics::kernel_phonemes);
        let host = ports.host(&ctrl.track_graphs, phonemes);
        ctrl.session
            .upsert_pins(
                ctrl.session.history_pin(),
                vec![
                    parhelion_app::PinUpsert::new(
                        "lead",
                        "n1",
                        PinDraft::Duration {
                            index: 0,
                            duration_tick: 150,
                        },
                    ),
                    parhelion_app::PinUpsert::new(
                        "lead",
                        "n2",
                        PinDraft::ScorePitch(vec![parhelion_app::LocalPoint::from_midi_milli(
                            0, 62_000,
                        )]),
                    ),
                ],
                &host,
            )
            .unwrap();
    }
    let report0 = {
        let phonemes = crate::phonetics::probe_from_per_note(&crate::phonetics::kernel_phonemes);
        let host = ports.host(&ctrl.track_graphs, phonemes);
        ctrl.session.inspect_pins("lead", &host).unwrap()
    };
    assert!(report0.track_passed && report0.effective_count() == 2);
    let saved_digests: Vec<(String, String)> = report0
        .pins
        .iter()
        .map(|p| (p.channel.clone(), p.base_digest.clone()))
        .collect();

    // 1. edit_graph 切到 schema id 不匹配的新 revision：落 1 边，TrackSeam/pin 原样保留
    let mut wrong_id_spec = initial_spec.clone();
    wrong_id_spec.id = "exploration-other-seam".to_owned();
    let edit1 = ctrl
        .edit_graph(
            ctrl.session.history_pin(),
            "lead",
            vec![Edit::Seam(Some(wrong_id_spec))],
        )
        .unwrap();
    assert!(edit1.changed);
    assert_ne!(
        ctrl.session
            .snapshot()
            .track("lead")
            .unwrap()
            .generation_graph,
        Some(ref_a)
    );
    {
        let phonemes = crate::phonetics::probe_from_per_note(&crate::phonetics::kernel_phonemes);
        let host = ports.host(&ctrl.track_graphs, phonemes);
        let report = ctrl.session.inspect_pins("lead", &host).unwrap();
        assert!(!report.track_passed && report.effective_count() == 0);
        assert_eq!(report.pins.len(), 2);
        for pin in &report.pins {
            assert_eq!(pin.status, PinStatus::NeedsReview);
            assert_eq!(
                pin.reasons,
                vec![PinIssueReason::SeamIncompatible(vec![
                    parhelion::seam::SeamIssue::SchemaIdMismatch {
                        expected: "studio-mix-seam".to_owned(),
                        actual: "exploration-other-seam".to_owned(),
                    }
                ])]
            );
            assert_eq!(
                saved_digests
                    .iter()
                    .find(|(ch, _)| ch == &pin.channel)
                    .map(|(_, d)| d),
                Some(&pin.base_digest)
            );
        }
        assert_eq!(
            ctrl.session.snapshot().track("lead").unwrap().seam.as_ref(),
            Some(&seam_pinned)
        );
    }

    // 2. replace_template 换到局部 valueSchema 不匹配模板：落 1 边，duration 健康 Effective、pitch 局部失配
    let partial_template = dag_with_seam(Some(multi_slot_spec(vec![
        slot_spec("dur_in", "phoneme_duration_v2", Some("srcA")),
        slot_spec("pitch_in", "pitch/other_v9", Some("srcA")),
    ])));
    let replace = ctrl
        .replace_template(ctrl.session.history_pin(), "lead", &partial_template)
        .unwrap();
    assert!(replace.changed);
    {
        let phonemes = crate::phonetics::probe_from_per_note(&crate::phonetics::kernel_phonemes);
        let host = ports.host(&ctrl.track_graphs, phonemes);
        let report = ctrl.session.inspect_pins("lead", &host).unwrap();
        assert!(!report.track_passed);
        let dur = report
            .pins
            .iter()
            .find(|p| p.channel == "duration")
            .unwrap();
        let pitch = report.pins.iter().find(|p| p.channel == "pitch").unwrap();
        assert_eq!(dur.status, PinStatus::Effective);
        assert_eq!(pitch.status, PinStatus::NeedsReview);
        assert_eq!(
            pitch.reasons,
            vec![PinIssueReason::SeamIncompatible(vec![
                parhelion::seam::SeamIssue::ValueSchemaMismatch {
                    channel: "pitch".to_owned(),
                    slot: "pitch_in".to_owned(),
                    expected: "pitch/v1".to_owned(),
                    actual: "pitch/other_v9".to_owned(),
                }
            ])]
        );
        assert!(!report.lowered_durations.is_empty());
        assert_eq!(
            ctrl.session.snapshot().track("lead").unwrap().seam.as_ref(),
            Some(&seam_pinned)
        );
    }

    // 3. edit_graph 把图 seam 清空为 None：落 1 边保留 TrackSeam，inspect 返回 Ok(SeamSchemaUnavailable) 不 panic
    let clear = ctrl
        .edit_graph(ctrl.session.history_pin(), "lead", vec![Edit::Seam(None)])
        .unwrap();
    assert!(clear.changed);
    {
        let phonemes = crate::phonetics::probe_from_per_note(&crate::phonetics::kernel_phonemes);
        let host = ports.host(&ctrl.track_graphs, phonemes);
        let report = ctrl.session.inspect_pins("lead", &host).unwrap();
        assert!(!report.track_passed && report.effective_count() == 0);
        assert!(report.pins.iter().all(|p| matches!(
            p.reasons.as_slice(),
            [PinIssueReason::SeamSchemaUnavailable(_)]
        )));
    }

    // 线性链上连续三次 undo 逐节点真实回退：最终回到 rev0 且 pins 全 Effective
    for _ in 0..3 {
        ctrl.session.undo(ctrl.session.history_pin()).unwrap();
    }
    assert_eq!(
        ctrl.session
            .snapshot()
            .track("lead")
            .unwrap()
            .generation_graph,
        Some(ref_a)
    );
    assert_eq!(
        ctrl.session.snapshot().track("lead").unwrap().seam.as_ref(),
        Some(&seam_pinned)
    );
    {
        let phonemes = crate::phonetics::probe_from_per_note(&crate::phonetics::kernel_phonemes);
        let host = ports.host(&ctrl.track_graphs, phonemes);
        let report = ctrl.session.inspect_pins("lead", &host).unwrap();
        assert!(report.track_passed && report.effective_count() == 2);
    }
}
