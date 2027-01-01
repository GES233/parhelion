use std::collections::BTreeMap;

use parhelion::seam::{ChannelDecl, TrackSeam};
use parhelion_app::{GenerationGraphRef, NewNote, PinDraft, PinIssueReason, PinStatus, SvsSession};

use crate::Editor;
use crate::adapter::chimera::{ChimeraAdapter, probe_notes_for_phonemize_node};
use crate::adapter::dependencies::phonology_digest_for_node;
use crate::adapter::graph::Edit;
use crate::adapter::graph::archive::{GraphArchive, Template};
use crate::adapter::{
    AcousticAdapter, ExtraValue, GraphBoundarySpec, SeamDeliveryKind, SeamInputSlotSpec,
    SeamSourceSpec,
};
use crate::app::controller::graphs::{
    resolve_seam_source_node_in, source_phonology_in, source_probe_in,
};
use crate::project::TrackGraphs;

fn hang_node(id: &str) -> crate::adapter::StageNodeSpec {
    let mut node = ChimeraAdapter::new()
        .dag_spec()
        .stages
        .into_iter()
        .find(|s| s.id == "phonemize")
        .unwrap();
    node.id = id.into();
    node.params.insert(
        "mandarin_overlay".into(),
        ExtraValue::Text("行\thang2\n".into()),
    );
    crate::adapter::dependencies::sync_node_resources(&mut node).unwrap();
    node
}

fn xing_node(id: &str) -> crate::adapter::StageNodeSpec {
    let mut node = hang_node(id);
    node.params.insert(
        "mandarin_overlay".into(),
        ExtraValue::Text("行\txing2\n".into()),
    );
    crate::adapter::dependencies::sync_node_resources(&mut node).unwrap();
    node
}

#[test]
fn source_resolution_explicit_sources_priority_fallback_and_unknown() {
    let mut dag = ChimeraAdapter::new().dag_spec();
    dag.stages.push(hang_node("phon_a"));
    dag.stages.push(xing_node("phon_b"));
    dag.stages.push(hang_node("g2p_main"));
    dag.seam = Some(GraphBoundarySpec {
        id: "resolve-src".into(),
        version: 1,
        inputs: vec![SeamInputSlotSpec {
            name: "dur_in".into(),
            value_schema: SeamDeliveryKind::DurationOverrides.expected_value_schema(),
            required: false,
            source: Some("src_a".into()),
            delivery: None,
        }],
        sources: vec![
            SeamSourceSpec {
                name: "src_a".into(),
                node: "phon_a".into(),
                port: "phones".into(),
            },
            SeamSourceSpec {
                name: "g2p_main".into(),
                node: "phon_b".into(),
                port: "phones".into(),
            },
        ],
    });
    dag.validate().unwrap();
    let mut graphs: TrackGraphs = TrackGraphs::new();
    graphs.insert(
        "lead".into(),
        GraphArchive::new(
            8100,
            Template {
                provider: "chimera.physical".into(),
                version: "chimera.v1".into(),
                resources: BTreeMap::new(),
                spec: dag,
            },
        )
        .unwrap(),
    );
    let ref0 = GenerationGraphRef {
        graph_id: 8100,
        revision: 0,
    };

    assert_eq!(
        resolve_seam_source_node_in(&graphs, "lead", Some(ref0), "g2p_main")
            .unwrap()
            .id,
        "phon_b",
        "显式 sources 优先于同名 phonemize 节点回退"
    );
    assert_eq!(
        resolve_seam_source_node_in(&graphs, "lead", Some(ref0), "phon_a")
            .unwrap()
            .id,
        "phon_a",
        "未列入 sources 时回退同名 chimemize 节点 id"
    );
    assert_eq!(
        resolve_seam_source_node_in(&graphs, "lead", None, "src_a")
            .unwrap()
            .id,
        "phon_a",
        "None reference 按档案 revision 0 解析"
    );

    let expected_digest = phonology_digest_for_node(&hang_node("phon_a")).unwrap();
    assert_eq!(
        source_phonology_in(&graphs, "lead", Some(ref0), "src_a"),
        Some(Some(expected_digest))
    );
    assert_eq!(
        source_phonology_in(&graphs, "lead", Some(ref0), "missing_logical"),
        None,
        "未绑定逻辑来源返回外层 None（未知来源，不回退默认词表）"
    );

    let mut session = SvsSession::new("s2-resolve", "lead", 480).unwrap();
    for (id, start, lyric) in [("n1", 0_u64, "行"), ("n2", 480_u64, "风")] {
        let mut n = NewNote::new(id, start, start + 480, 60);
        n.content.lyric = Some(lyric.into());
        session
            .insert_note(session.history_pin(), "lead", n)
            .unwrap();
    }
    let notes = session.snapshot().track("lead").unwrap().notes.clone();
    let probe_a = source_probe_in(&graphs, "lead", Some(ref0), "src_a", &notes);
    assert_eq!(
        probe_a.by_note.get("n1"),
        probe_notes_for_phonemize_node(&hang_node("phon_a"), &notes)
            .by_note
            .get("n1")
    );
    assert_ne!(
        probe_a.by_note.get("n1"),
        probe_notes_for_phonemize_node(&xing_node("phon_b"), &notes)
            .by_note
            .get("n1")
    );
    let unknown_probe = source_probe_in(&graphs, "lead", Some(ref0), "missing_logical", &notes);
    assert!(unknown_probe.by_note.is_empty() && !unknown_probe.model_errors.is_empty());
}

#[test]
fn editor_host_source_switch_history_preview_and_explicit_remount() {
    let mut editor = Editor::with_audio_mode(true);
    editor.controller.session = SvsSession::new("s2-editor-source", "lead", 480).unwrap();
    for (id, start, lyric, pitch) in [("n1", 0_u64, "行", 60), ("n2", 480_u64, "风", 62)] {
        let mut n = NewNote::new(id, start, start + 480, pitch);
        n.content.lyric = Some(lyric.into());
        editor
            .controller
            .session
            .insert_note(editor.controller.session.history_pin(), "lead", n)
            .unwrap();
    }

    let mut dag = ChimeraAdapter::new().dag_spec();
    for stage in &mut dag.stages {
        if stage.id == "phonemize" {
            stage.id = "phon_a".into();
            stage.params.insert(
                "mandarin_overlay".into(),
                ExtraValue::Text("行\thang2\n".into()),
            );
        }
        crate::adapter::dependencies::sync_node_resources(stage).unwrap();
    }
    for edge in &mut dag.edges {
        if edge.from_stage == "phonemize" {
            edge.from_stage = "phon_a".into();
        }
    }
    dag.stages.push(xing_node("phon_b"));

    let seam_spec = GraphBoundarySpec {
        id: "s2-source-seam".into(),
        version: 1,
        inputs: vec![SeamInputSlotSpec {
            name: "dur_in".into(),
            value_schema: SeamDeliveryKind::DurationOverrides.expected_value_schema(),
            required: false,
            source: Some("src_a".into()),
            delivery: None,
        }],
        sources: vec![SeamSourceSpec {
            name: "src_a".into(),
            node: "phon_a".into(),
            port: "phones".into(),
        }],
    };
    dag.seam = Some(seam_spec.clone());
    dag.validate().unwrap();

    let archive = GraphArchive::new(
        9111,
        Template {
            provider: "chimera.physical".into(),
            version: "chimera.v1".into(),
            resources: BTreeMap::new(),
            spec: dag,
        },
    )
    .unwrap();
    let ref0 = GenerationGraphRef {
        graph_id: 9111,
        revision: 0,
    };
    editor
        .controller
        .track_graphs
        .insert("lead".into(), archive.clone());

    let track_seam = TrackSeam {
        schema_id: "s2-source-seam".into(),
        schema_version: 1,
        channels: vec![ChannelDecl {
            id: "duration".into(),
            value_schema: SeamDeliveryKind::DurationOverrides.expected_value_schema(),
        }],
        routes: vec![("duration".into(), "dur_in".into())],
    };
    editor
        .controller
        .bind_track_seam(
            editor.controller.session.history_pin(),
            "lead",
            Some(track_seam),
            Some(ref0),
        )
        .unwrap();
    editor
        .controller
        .session
        .upsert_pin(
            editor.controller.session.history_pin(),
            "lead",
            "n1",
            PinDraft::Duration {
                index: 0,
                duration_tick: 96,
            },
            &editor.pin_host(),
        )
        .unwrap();

    let mounted_pin = editor.controller.session.history_pin();
    let check0 = editor
        .controller
        .session
        .inspect_pins("lead", &editor.pin_host())
        .unwrap();
    assert!(check0.track_passed && check0.pins[0].status == PinStatus::Effective);
    let digest_a = check0.pins[0].base_digest.clone();

    let mut seam_spec_rev1 = seam_spec.clone();
    seam_spec_rev1.sources[0].node = "phon_b".into();
    let rev1_out = editor
        .controller
        .edit_graph(
            editor.controller.session.history_pin(),
            "lead",
            vec![Edit::Seam(Some(seam_spec_rev1))],
        )
        .unwrap();
    let rev1_pin = rev1_out.history_pin;
    let ref1 = editor
        .controller
        .session
        .snapshot()
        .track("lead")
        .unwrap()
        .generation_graph
        .unwrap();
    assert_eq!(ref1.revision, 1);

    let notes = editor
        .controller
        .session
        .snapshot()
        .track("lead")
        .unwrap()
        .notes
        .clone();
    {
        let h = editor.pin_host();
        let pa = (h.source_phonemes.unwrap())("lead", Some(ref0), "src_a", &notes);
        let pb = (h.source_phonemes.unwrap())("lead", Some(ref1), "src_a", &notes);
        assert_ne!(pa.by_note["n1"], pb.by_note["n1"]);
        assert_ne!(
            (h.source_phonology.unwrap())("lead", Some(ref0), "src_a"),
            (h.source_phonology.unwrap())("lead", Some(ref1), "src_a")
        );
        assert_eq!(
            (h.source_phonology.unwrap())("lead", Some(ref1), "no_such_source"),
            None
        );
    }

    let check1 = editor
        .controller
        .session
        .inspect_pins("lead", &editor.pin_host())
        .unwrap();
    assert_eq!(check1.pins[0].status, PinStatus::NeedsReview);
    assert!(
        check1.pins[0]
            .reasons
            .contains(&PinIssueReason::BaseChanged)
    );
    assert_eq!(
        check1.pins[0].base_digest, digest_a,
        "来源变化不得自动重签 base_digest"
    );

    // 历史节点仍引用 rev0：按 rev0 词表 probe 与来源 A digest 判 Effective
    let historical = editor
        .controller
        .session
        .inspect_pins_at(mounted_pin, "lead", &editor.pin_host())
        .unwrap();
    assert_eq!(historical.pins[0].status, PinStatus::Effective);
    assert_eq!(historical.pins[0].base_digest, digest_a);
    assert_eq!(historical.lowered_durations.len(), 1);
    let at_rev1 = editor
        .controller
        .session
        .inspect_pins_at(rev1_pin, "lead", &editor.pin_host())
        .unwrap();
    assert_eq!(at_rev1.pins[0].status, PinStatus::NeedsReview);

    // undo 回 rev0 恢复 Effective（原 base_digest 未变）
    editor
        .controller
        .session
        .undo(editor.controller.session.history_pin())
        .unwrap();
    let undone_check = editor
        .controller
        .session
        .inspect_pins("lead", &editor.pin_host())
        .unwrap();
    assert_eq!(undone_check.pins[0].status, PinStatus::Effective);
    assert_eq!(undone_check.pins[0].base_digest, digest_a);

    // redo 回 rev1 后显式重挂：按来源 B 重签并 Effective，只落 1 条历史边
    editor
        .controller
        .session
        .redo(editor.controller.session.history_pin())
        .unwrap();
    let nodes_before_remount = editor.controller.session.history_nodes().len();
    let remount = editor
        .controller
        .session
        .upsert_pin(
            editor.controller.session.history_pin(),
            "lead",
            "n1",
            PinDraft::Duration {
                index: 0,
                duration_tick: 96,
            },
            &editor.pin_host(),
        )
        .unwrap();
    assert!(remount.changed);
    assert_eq!(
        editor.controller.session.history_nodes().len(),
        nodes_before_remount + 1
    );
    let after_remount = editor
        .controller
        .session
        .inspect_pins("lead", &editor.pin_host())
        .unwrap();
    assert!(after_remount.track_passed);
    assert_eq!(after_remount.pins[0].status, PinStatus::Effective);
    assert_ne!(after_remount.pins[0].base_digest, digest_a);

    let still_historical = editor
        .controller
        .session
        .inspect_pins_at(mounted_pin, "lead", &editor.pin_host())
        .unwrap();
    assert_eq!(still_historical.pins[0].status, PinStatus::Effective);
    assert_eq!(still_historical.pins[0].base_digest, digest_a);
}
