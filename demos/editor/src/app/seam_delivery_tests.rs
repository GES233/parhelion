use std::collections::BTreeMap;

use parhelion::seam::{ChannelDecl, TrackSeam};
use parhelion_app::{
    AppError, GenerationGraphRef, LocalPoint, NewNote, PinDraft, PinStatus, SvsSession,
};

use crate::adapter::chimera::ChimeraAdapter;
use crate::adapter::graph::Edit;
use crate::adapter::graph::archive::{GraphArchive, Template};
use crate::adapter::{SeamChannelDelivery, SeamDeliveryKind, SeamInputSlotSpec};
use crate::app::controller::SessionController;
use crate::project::{TrackGraphs, encode_project};
use crate::{Editor, StatusKind};

fn seam_ref(graph_id: u64) -> GenerationGraphRef {
    GenerationGraphRef {
        graph_id,
        revision: 0,
    }
}

fn archive_with_seam(graph_id: u64, spec: crate::adapter::DagSpec) -> GraphArchive {
    GraphArchive::new(
        graph_id,
        Template {
            provider: "chimera.physical".into(),
            version: "chimera.v1".into(),
            resources: BTreeMap::new(),
            spec,
        },
    )
    .unwrap()
}

fn plain_slot(name: &str, value_schema: &str) -> SeamInputSlotSpec {
    SeamInputSlotSpec {
        name: name.to_owned(),
        value_schema: value_schema.to_owned(),
        required: false,
        source: None,
        delivery: None,
    }
}

#[test]
fn bind_track_seam_rejects_builtin_delivery_channel_mismatch_with_zero_edges() {
    let session = SvsSession::new("bind-delivery-guard", "lead", 480).unwrap();
    let mut ctrl = SessionController::new(session).unwrap();
    let mut archive = archive_with_seam(4242, ChimeraAdapter::new().seam_dag_spec());
    let ref0 = seam_ref(4242);
    let kernel_schema = ChimeraAdapter::new()
        .seam_dag_spec()
        .seam
        .unwrap()
        .to_kernel();

    let bad_duration_to_pitch = TrackSeam {
        schema_id: "chimera.main.seam".into(),
        schema_version: 1,
        channels: vec![ChannelDecl {
            id: "duration".into(),
            value_schema: SeamDeliveryKind::PitchOffsets.expected_value_schema(),
        }],
        routes: vec![("duration".into(), "pitch_offset_in".into())],
    };
    assert!(
        parhelion::seam::check_compatibility(&bad_duration_to_pitch, &kernel_schema).is_empty(),
        "该失配通过内核兼容性，必须由宿主 delivery channel 预检拒绝"
    );

    let mut custom_schema = archive.resolve(ref0).unwrap().spec().seam.clone().unwrap();
    custom_schema
        .inputs
        .push(plain_slot("plain_in", "custom/v1"));
    let ref_plain = archive
        .append(0, vec![Edit::Seam(Some(custom_schema))])
        .unwrap()
        .unwrap();
    ctrl.track_graphs.insert("lead".into(), archive);

    for bad in [
        bad_duration_to_pitch,
        TrackSeam {
            schema_id: "chimera.main.seam".into(),
            schema_version: 1,
            channels: vec![ChannelDecl {
                id: "custom_dur".into(),
                value_schema: SeamDeliveryKind::DurationOverrides.expected_value_schema(),
            }],
            routes: vec![("custom_dur".into(), "duration_in".into())],
        },
    ] {
        let pin_before = ctrl.session.history_pin();
        let nodes_before = ctrl.session.history_nodes().len();
        let graphs_before = ctrl.track_graphs.len();
        assert!(matches!(
            ctrl.bind_track_seam(pin_before, "lead", Some(bad), Some(ref0)),
            Err(AppError::Rejected(_))
        ));
        assert_eq!(ctrl.session.history_pin(), pin_before);
        assert_eq!(ctrl.session.history_nodes().len(), nodes_before);
        assert_eq!(ctrl.track_graphs.len(), graphs_before);
    }

    // delivery: None 的非内置普通槽仍按原契约规则绑定，不受预检影响
    let custom_plain_seam = TrackSeam {
        schema_id: "chimera.main.seam".into(),
        schema_version: 1,
        channels: vec![ChannelDecl {
            id: "custom_plain".into(),
            value_schema: "custom/v1".into(),
        }],
        routes: vec![("custom_plain".into(), "plain_in".into())],
    };
    let ok = ctrl
        .bind_track_seam(
            ctrl.session.history_pin(),
            "lead",
            Some(custom_plain_seam.clone()),
            Some(ref_plain),
        )
        .unwrap();
    assert!(ok.changed);
    assert_eq!(
        ctrl.session.snapshot().track("lead").unwrap().seam,
        Some(custom_plain_seam)
    );
}

fn insert_two_notes(session: &mut SvsSession, track: &str) {
    for (id, start, lyric, pitch) in [("n0", 0_u64, "风", 60), ("n1", 480_u64, "吹", 64)] {
        let mut note = NewNote::new(id, start, start + 480, pitch);
        note.content.lyric = Some(lyric.to_owned());
        session
            .insert_note(session.history_pin(), track, note)
            .unwrap();
    }
}

#[test]
fn build_track_jobs_filters_by_slot_delivery_and_preserves_legacy_rules() {
    let mut editor = Editor::with_audio_mode(true);
    insert_two_notes(&mut editor.controller.session, "lead");
    let pin_host = editor.pin_host();
    editor
        .controller
        .session
        .upsert_pin(
            editor.controller.session.history_pin(),
            "lead",
            "n0",
            PinDraft::PitchOffset(vec![
                LocalPoint::from_offset_milli(0, 800),
                LocalPoint::from_offset_milli(200, -600),
            ]),
            &pin_host,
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
            &pin_host,
        )
        .unwrap();

    // 普通 seam=None 轨道保持 job_for_track 原行为
    let legacy_snap = editor.controller.session.snapshot();
    let legacy_jobs = editor
        .build_track_jobs(&legacy_snap, None, false, 0)
        .unwrap();
    let legacy_job = &legacy_jobs.iter().find(|(id, _)| id == "lead").unwrap().1;
    assert!(!legacy_job.pitch_offsets.is_empty());
    assert!(!legacy_job.duration_overrides.is_empty());

    // 构造 seam 图：pitch_offset 路由到 delivery=None 槽时 pin 仍 Effective 但不进 RenderJob
    let mut dag = ChimeraAdapter::new().seam_dag_spec();
    let mut seam_spec = dag.seam.clone().unwrap();
    seam_spec.inputs.push(plain_slot(
        "pitch_offset_plain",
        &SeamDeliveryKind::PitchOffsets.expected_value_schema(),
    ));
    dag.seam = Some(seam_spec.clone());
    let archive = archive_with_seam(7788, dag);
    let ref0 = seam_ref(7788);
    editor
        .controller
        .track_graphs
        .insert("lead".into(), archive);

    let track_seam = TrackSeam {
        schema_id: "chimera.main.seam".into(),
        schema_version: 1,
        channels: vec![
            ChannelDecl {
                id: "pitch_offset".into(),
                value_schema: SeamDeliveryKind::PitchOffsets.expected_value_schema(),
            },
            ChannelDecl {
                id: "duration".into(),
                value_schema: SeamDeliveryKind::DurationOverrides.expected_value_schema(),
            },
        ],
        routes: vec![
            ("pitch_offset".into(), "pitch_offset_plain".into()),
            ("duration".into(), "duration_in".into()),
        ],
    };
    let bound = editor
        .controller
        .bind_track_seam(
            editor.controller.session.history_pin(),
            "lead",
            Some(track_seam.clone()),
            Some(ref0),
        )
        .unwrap();
    assert!(bound.changed);

    let check = editor
        .controller
        .session
        .inspect_pins("lead", &editor.pin_host())
        .unwrap();
    assert_eq!(check.lowered_pitch_offsets.len(), 1);
    assert!(check.pins.iter().all(|p| p.status == PinStatus::Effective));

    let snap = editor.controller.session.snapshot();
    let jobs = editor.build_track_jobs(&snap, None, false, 0).unwrap();
    let job = &jobs.iter().find(|(id, _)| id == "lead").unwrap().1;
    assert!(job.graph.is_some());
    assert!(
        job.pitch_offsets.is_empty(),
        "NoDeliveryTarget 不注入 RenderJob"
    );
    assert_eq!(job.duration_overrides.len(), 1, "Delivered 渠道正常注入");
    assert!(job.score_pitches.is_empty());

    let track_view = snap.track("lead").unwrap();
    let proj = editor
        .controller
        .seam_delivery_projection(track_view, &check);
    assert_eq!(
        proj.channels.get("pitch_offset"),
        Some(&SeamChannelDelivery::NoDeliveryTarget)
    );
    assert_eq!(
        proj.channels.get("duration"),
        Some(&SeamChannelDelivery::Delivered)
    );

    // base_only 保持全空手调
    let base_jobs = editor.build_track_jobs(&snap, None, true, 0).unwrap();
    let base_job = &base_jobs.iter().find(|(id, _)| id == "lead").unwrap().1;
    assert!(base_job.pitch_offsets.is_empty() && base_job.duration_overrides.is_empty());
    assert!(base_job.graph.is_some());

    // 绑定 TrackSeam 但图未声明 seam（探索换图后）：三手调保持空，不 fallback
    editor
        .controller
        .edit_graph(
            editor.controller.session.history_pin(),
            "lead",
            vec![Edit::Seam(None)],
        )
        .unwrap();
    let unseamed_snap = editor.controller.session.snapshot();
    let unseamed_track = unseamed_snap.track("lead").unwrap();
    assert!(unseamed_track.seam.is_some());
    let unseamed_jobs = editor
        .build_track_jobs(&unseamed_snap, None, false, 0)
        .unwrap();
    let unseamed_job = &unseamed_jobs.iter().find(|(id, _)| id == "lead").unwrap().1;
    assert!(unseamed_job.pitch_offsets.is_empty());
    assert!(unseamed_job.score_pitches.is_empty());
    assert!(unseamed_job.duration_overrides.is_empty());
}

struct TempProjectPath(std::path::PathBuf);

impl TempProjectPath {
    fn new() -> Self {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/seam-load-tests");
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir.join(format!(
            "seam-load-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )))
    }
}

impl Drop for TempProjectPath {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[test]
fn load_project_now_installs_graphs_before_first_refresh_and_refreshes_dependent_caches() {
    let mut src_editor = Editor::with_audio_mode(true);
    let session = SvsSession::new("seam-load-order", "lead", 480).unwrap();
    src_editor.controller.session = session;
    insert_two_notes(&mut src_editor.controller.session, "lead");

    let mut dag = ChimeraAdapter::new().seam_dag_spec();
    let mut seam_spec = dag.seam.clone().unwrap();
    seam_spec.inputs[0].source = None;
    dag.seam = Some(seam_spec.clone());
    let archive = archive_with_seam(555, dag);
    let ref0 = seam_ref(555);
    src_editor
        .controller
        .track_graphs
        .insert("lead".into(), archive);
    src_editor
        .controller
        .bind_track_seam(
            src_editor.controller.session.history_pin(),
            "lead",
            Some(TrackSeam {
                schema_id: "chimera.main.seam".into(),
                schema_version: 1,
                channels: vec![ChannelDecl {
                    id: "pitch_offset".into(),
                    value_schema: SeamDeliveryKind::PitchOffsets.expected_value_schema(),
                }],
                routes: vec![("pitch_offset".into(), "pitch_offset_in".into())],
            }),
            Some(ref0),
        )
        .unwrap();
    src_editor
        .controller
        .session
        .upsert_pin(
            src_editor.controller.session.history_pin(),
            "lead",
            "n0",
            PinDraft::PitchOffset(vec![LocalPoint::from_offset_milli(0, 1100)]),
            &src_editor.pin_host(),
        )
        .unwrap();
    let saved_pin = src_editor.controller.session.history_pin();
    let saved_nodes = src_editor.controller.session.history_nodes().len();

    let text = encode_project(
        &src_editor.controller.session,
        &src_editor.controller.track_graphs,
        src_editor.playback.voice_body,
        src_editor.playback.pitch_engine,
        &src_editor.pin_host(),
    )
    .unwrap();
    let path = TempProjectPath::new();
    std::fs::write(&path.0, text).unwrap();

    let mut editor = Editor::with_audio_mode(true);
    editor.files.file_path_input = path.0.to_string_lossy().into_owned();
    editor.load_project_now();
    assert!(
        matches!(editor.feedback.status_kind, StatusKind::Good),
        "打开工程成功: {}",
        editor.feedback.status
    );

    // 无额外历史边，第一次 refresh_caches 即基于已装图档案算出正确 check_cache
    assert_eq!(editor.controller.session.history_pin(), saved_pin);
    assert_eq!(editor.controller.session.history_nodes().len(), saved_nodes);
    let check = editor
        .cache
        .check_cache
        .as_ref()
        .expect("check_cache 已填充");
    assert!(check.track_passed);
    assert_eq!(check.pins[0].status, PinStatus::Effective);
    assert_eq!(check.lowered_pitch_offsets.len(), 1);
    assert!(editor.cache.curves.has_effective_human);
    assert_eq!(
        editor.cache.score_cache_key.as_ref().map(|k| &k.2),
        Some(&(Some(ref0), Some(seam_spec.clone())))
    );
    let jobs = editor
        .build_track_jobs(&editor.controller.session.snapshot(), None, false, 0)
        .unwrap();
    assert_eq!(jobs[0].1.pitch_offsets.len(), 1);

    // 保持 history_pin 与 generation_graph 引用不变，仅替换宿主图档案内容中的槽位 source：
    // score_cache_key 中的 seam schema 变化使 check_cache、curves、receipt_plan 同步失效重算。
    let mut replaced_seam = seam_spec.clone();
    replaced_seam.inputs[0].source = Some("unknown-source-slot".into());
    let mut replaced_dag = ChimeraAdapter::new().seam_dag_spec();
    replaced_dag.seam = Some(replaced_seam);
    let replaced_archive = archive_with_seam(555, replaced_dag);
    let mut graphs: TrackGraphs = editor.controller.track_graphs.clone();
    graphs.insert("lead".into(), replaced_archive);
    editor.controller.track_graphs = graphs;
    editor.refresh_caches();

    let check_after = editor.cache.check_cache.as_ref().unwrap();
    assert_eq!(
        editor.controller.session.history_pin(),
        saved_pin,
        "替换图档案本身不产生历史边"
    );
    assert_eq!(
        editor
            .controller
            .session
            .snapshot()
            .track("lead")
            .unwrap()
            .generation_graph,
        Some(ref0),
        "轨道 generation_graph 引用未变"
    );
    assert_ne!(
        check_after.pins[0].status,
        PinStatus::Effective,
        "check_cache 已按新装图档案重算而非沿用旧缓存"
    );
    assert!(check_after.lowered_pitch_offsets.is_empty());
    assert!(
        !editor.cache.curves.has_effective_human,
        "curves 同步按新 check 重算"
    );
    assert_eq!(
        editor.cache.receipt_key.as_ref().map(|key| key.2.clone()),
        Some(vec![check_after.pins[0].id.clone()]),
        "receipt_key 同步刷新为新失配 pin 集合"
    );

    // 单独换图到修复 source=None 的 seam revision -> 再 undo：仅 refresh_caches 即同步恢复/回退 check 与 curves
    let edited = editor
        .controller
        .edit_graph(
            editor.controller.session.history_pin(),
            "lead",
            vec![Edit::Seam(Some(seam_spec.clone()))],
        )
        .unwrap();
    assert!(edited.changed);
    editor.refresh_caches();
    assert_eq!(
        editor.cache.check_cache.as_ref().unwrap().pins[0].status,
        PinStatus::Effective
    );
    assert!(editor.cache.curves.has_effective_human);

    editor
        .controller
        .session
        .undo(editor.controller.session.history_pin())
        .unwrap();
    // 不经 sync_after_history_change 手动清 receipt_key，验证图 key 驱动 check/curves/receipt 同步刷新
    editor.refresh_caches();
    let restored = editor.cache.check_cache.as_ref().unwrap();
    assert_ne!(restored.pins[0].status, PinStatus::Effective);
    assert!(restored.lowered_pitch_offsets.is_empty());
    assert!(!editor.cache.curves.has_effective_human);
    assert_eq!(
        editor.cache.receipt_key.as_ref().map(|key| key.2.clone()),
        Some(vec![restored.pins[0].id.clone()])
    );
}

#[test]
fn preview_check_cache_tracks_preview_snapshot_graph_reference_and_seam() {
    let mut editor = Editor::with_audio_mode(true);
    insert_two_notes(&mut editor.controller.session, "lead");
    let pin = editor.controller.session.history_pin();
    let base_snap = editor.controller.session.snapshot();

    let mut dag = ChimeraAdapter::new().seam_dag_spec();
    dag.seam.as_mut().unwrap().inputs[0].source = Some("preview-src-a".into());
    editor
        .controller
        .track_graphs
        .insert("lead".into(), archive_with_seam(9001, dag));

    let mut snap_a = base_snap.clone();
    snap_a.tracks[0].generation_graph = Some(seam_ref(9001));
    let mut snap_b = base_snap.clone();
    snap_b.tracks[0].generation_graph = Some(GenerationGraphRef {
        graph_id: 9001,
        revision: 1,
    });

    editor.preview_node = Some((pin, snap_a));
    editor.refresh_caches();
    let key_a = editor
        .cache
        .preview_check
        .as_ref()
        .map(|entry| entry.3.clone())
        .expect("preview_check cached");
    assert!(key_a.1.is_some(), "预览 seam schema 纳入缓存 key");

    editor.preview_node = Some((pin, snap_b));
    let _ = editor.view_check_report();
    editor.refresh_caches();
    let key_b = editor.cache.preview_check.as_ref().unwrap().3.clone();
    assert_ne!(
        key_a, key_b,
        "同一历史 pin 下预览快照图引用变化触发 preview_check 重算"
    );
}
