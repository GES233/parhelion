//! 自动化接缝验收夹具：在当前会话同一棵可撤销 History 上新增独立验收轨、4 个兄弟图 revision 与绑定/手调。
//! 不替换会话、不清空其它轨道或图档案；日常编辑走 `use_chimera_seam_template`，本模块不出现在普通 UI 或无 demo-harness 构建中。

use std::collections::BTreeMap;

use parhelion::seam::TrackSeam;
use parhelion_app::{GenerationGraphRef, LocalPoint, NewNote, PinDraft, PinUpsert};

use crate::adapter::chimera::ChimeraAdapter;
use crate::adapter::graph::Edit;
use crate::adapter::graph::archive::{GraphArchive, Template};
use crate::adapter::{AcousticAdapter, DagSpec, ExtraValue, GraphBoundarySpec, SeamSourceSpec};
use crate::app::seam_form::default_track_seam_for_spec;
use crate::*;

fn demo_rev0_dag() -> DagSpec {
    let mut dag = ChimeraAdapter::new().seam_dag_spec();
    let seam = dag.seam.as_mut().expect("seam_dag_spec 声明 seam");
    for slot in &mut seam.inputs {
        if slot.name == "duration_in" {
            slot.source = Some("src_a".to_owned());
        }
    }
    seam.sources = vec![SeamSourceSpec {
        name: "src_a".to_owned(),
        node: "phonemize".to_owned(),
        port: "phones".to_owned(),
    }];
    dag.validate().expect("演示 rev0 图通过 DAG 校验");
    dag
}

fn demo_seam_rev2(rev0_seam: &GraphBoundarySpec) -> GraphBoundarySpec {
    let mut seam = rev0_seam.clone();
    for slot in &mut seam.inputs {
        if slot.name == "duration_in" {
            slot.name = "duration_fix_in".to_owned();
        }
    }
    seam
}

fn demo_seam_rev3(rev0_seam: &GraphBoundarySpec) -> GraphBoundarySpec {
    let mut seam = rev0_seam.clone();
    let mut fix_slot = None;
    for slot in &mut seam.inputs {
        if slot.name == "duration_in" {
            slot.delivery = None;
            let mut renamed = slot.clone();
            renamed.name = "duration_fix_in".to_owned();
            fix_slot = Some(renamed);
        }
    }
    if let Some(slot) = fix_slot {
        seam.inputs.push(slot);
    }
    seam
}

impl EditorApp {
    /// 在当前 `SvsSession` 同一棵 History 上追加一条新演示轨（含 2 音符）并绑定演示图 rev0、挂载两笔 pin，
    /// 净增 5 条可撤销历史边（加轨 1 + 插音符 2 + 绑定 1 + 批量挂手调 1）。返回最后一步挂载的 `EditOutcome`。
    pub(crate) fn load_seam_demo(&mut self) -> Result<EditOutcome, AppError> {
        if self.preview_node.is_some() {
            return Err(AppError::Rejected("请先退出历史预览".to_owned()));
        }

        let snap = self.controller.session.snapshot();
        let mut idx = 0_usize;
        let demo_track_id = loop {
            let candidate = if idx == 0 {
                "seam_demo".to_owned()
            } else {
                format!("seam_demo_{}", idx + 1)
            };
            if snap.track(&candidate).is_none() {
                break candidate;
            }
            idx += 1;
        };
        drop(snap);

        let demo_before_pin = self.controller.session.history_pin();
        let track_pin = self
            .controller
            .session
            .add_vocal_track(demo_before_pin, demo_track_id.clone())?
            .history_pin;

        let mut note_xing = NewNote::new("d_xing", 0, 480, 60);
        note_xing.content.lyric = Some("行".to_owned());
        let n1_pin = self
            .controller
            .session
            .insert_note(track_pin, &demo_track_id, note_xing)?
            .history_pin;

        let mut note_feng = NewNote::new("d_feng", 480, 960, 64);
        note_feng.content.lyric = Some("风".to_owned());
        let n2_pin = self
            .controller
            .session
            .insert_note(n1_pin, &demo_track_id, note_feng)?
            .history_pin;

        let graph_id = self
            .controller
            .track_graphs
            .values()
            .map(|archive| archive.reference().graph_id)
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or_else(|| AppError::InvariantViolation("生成图身份耗尽".into()))?;

        let rev0_dag = demo_rev0_dag();
        let rev0_seam = rev0_dag.seam.clone().expect("rev0 seam present");
        let mut archive = GraphArchive::new(
            graph_id,
            Template {
                provider: ChimeraAdapter::new().id().to_owned(),
                version: "seam-demo.v1".to_owned(),
                resources: BTreeMap::new(),
                spec: rev0_dag,
            },
        )
        .map_err(AppError::Rejected)?;

        let rev1_ref = archive
            .append(
                0,
                vec![Edit::Parameter {
                    stage: "phonemize".to_owned(),
                    key: "mandarin_overlay".to_owned(),
                    value: Some(ExtraValue::Text("行\thang2\n".to_owned())),
                }],
            )
            .map_err(AppError::Rejected)?
            .ok_or_else(|| AppError::InvariantViolation("演示 rev1 参数变更未生效".into()))?;
        let rev2_ref = archive
            .append(0, vec![Edit::Seam(Some(demo_seam_rev2(&rev0_seam)))])
            .map_err(AppError::Rejected)?
            .ok_or_else(|| AppError::InvariantViolation("演示 rev2 seam 变更未生效".into()))?;
        let rev3_ref = archive
            .append(0, vec![Edit::Seam(Some(demo_seam_rev3(&rev0_seam)))])
            .map_err(AppError::Rejected)?
            .ok_or_else(|| AppError::InvariantViolation("演示 rev3 seam 变更未生效".into()))?;
        if rev1_ref.revision != 1 || rev2_ref.revision != 2 || rev3_ref.revision != 3 {
            return Err(AppError::InvariantViolation(format!(
                "演示 revision 序号异常: {rev1_ref:?}, {rev2_ref:?}, {rev3_ref:?}"
            )));
        }

        let rev0_ref = GenerationGraphRef {
            graph_id: archive.reference().graph_id,
            revision: 0,
        };
        self.controller
            .track_graphs
            .insert(demo_track_id.clone(), archive);

        let initial_seam: TrackSeam = {
            let snap = self.controller.session.snapshot();
            let track = snap
                .track(&demo_track_id)
                .ok_or_else(|| AppError::TrackNotFound {
                    track_id: demo_track_id.clone(),
                })?;
            default_track_seam_for_spec(track, &rev0_seam)
        };
        self.controller.bind_track_seam(
            n2_pin,
            &demo_track_id,
            Some(initial_seam),
            Some(rev0_ref),
        )?;

        // 绑定后 pin_host 解析到 rev0 图与来源端口，按来源 src_a 一次批量挂载两笔 pin（落 1 条边）
        let host = self.pin_host();
        let bind_pin = self.controller.session.history_pin();
        let last = self.controller.session.upsert_pins(
            bind_pin,
            vec![
                PinUpsert::new(
                    &demo_track_id,
                    "d_xing",
                    PinDraft::Duration {
                        index: 0,
                        duration_tick: 108,
                    },
                ),
                PinUpsert::new(
                    &demo_track_id,
                    "d_feng",
                    PinDraft::PitchOffset(vec![
                        LocalPoint::from_offset_milli(0, 650),
                        LocalPoint::from_offset_milli(180, -450),
                    ]),
                ),
            ],
            &host,
        )?;

        self.editing.track = demo_track_id;
        self.panels.inspector_tab = InspectorTab::Seam;
        self.displayed_pin = self.controller.session.history_pin();
        self.reload_seam_form();
        self.refresh_caches();
        self.flash(
            "已装载接缝自动化验收夹具（新增验收轨，可连续撤销退回）",
            StatusKind::Good,
        );
        Ok(last)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use parhelion::seam::SeamIssue;
    use parhelion_app::{PinIssueReason, PinStatus};

    use crate::adapter::SeamChannelDelivery;

    use super::*;

    fn job_for_track(editor: &Editor, track_id: &str) -> RenderJob {
        let snap = editor.controller.session.snapshot();
        let jobs = editor
            .build_track_jobs(&snap, None, false, 0)
            .expect("渲染任务可构建");
        jobs.into_iter()
            .find(|(id, _)| id == track_id)
            .map(|(_, job)| job)
            .unwrap_or_else(|| panic!("轨道 {track_id} 的 RenderJob 存在"))
    }

    fn demo_pin_digests(editor: &Editor, track_id: &str) -> (String, String) {
        let check = editor
            .controller
            .session
            .inspect_pins(track_id, &editor.pin_host())
            .unwrap();
        let dur = check
            .pins
            .iter()
            .find(|p| p.channel == "duration")
            .unwrap()
            .base_digest
            .clone();
        let pitch = check
            .pins
            .iter()
            .find(|p| p.channel == "pitch_offset")
            .unwrap()
            .base_digest
            .clone();
        (dur, pitch)
    }

    #[test]
    fn seam_demo_appends_five_undoable_edges_preserves_existing_project_and_roundtrips() {
        let mut editor = Editor::with_audio_mode(true);
        editor.load_scene(DemoScene::Studio);
        editor
            .controller
            .session
            .set_tempo_milli_bpm(editor.controller.session.history_pin(), 118_000)
            .unwrap();
        let graph_out = editor
            .controller
            .edit_graph(
                editor.controller.session.history_pin(),
                "lead",
                vec![crate::adapter::graph::Edit::Parameter {
                    stage: "duration_predict".into(),
                    key: "voice_body".into(),
                    value: Some(ExtraValue::Enum("male".into())),
                }],
            )
            .unwrap();
        assert!(graph_out.changed);

        let demo_before_pin = editor.controller.session.history_pin();
        let before_nodes = editor.controller.session.history_nodes().len();
        let before_tracks = editor.controller.session.snapshot().tracks;
        let before_generated = editor.files.generated.clone();
        let before_archive_keys: BTreeSet<String> =
            editor.controller.track_graphs.keys().cloned().collect();
        assert!(before_archive_keys.contains("lead"));
        let lead_saved_before =
            serde_json::to_string(editor.controller.track_graphs["lead"].saved()).unwrap();
        let lead_check_before = editor
            .controller
            .session
            .inspect_pins("lead", &editor.pin_host())
            .unwrap();

        let out = editor.load_seam_demo().unwrap();
        assert!(out.changed);
        let demo_tid = editor.editing.track.clone();
        assert_eq!(demo_tid, "seam_demo");
        assert_ne!(demo_tid, "lead");
        assert_eq!(editor.panels.inspector_tab, InspectorTab::Seam);
        assert_eq!(
            editor.controller.session.history_nodes().len(),
            before_nodes + 5,
            "演示自身净增 5 条边（加轨1+插音符2+绑定1+批量挂手调1）"
        );
        assert_eq!(
            editor.controller.session.history_pin().value(),
            demo_before_pin.value() + 5
        );
        assert_eq!(out.history_pin, editor.controller.session.history_pin());

        let after_snap = editor.controller.session.snapshot();
        let after_lead = after_snap.track("lead").unwrap();
        let before_lead = before_tracks.iter().find(|t| t.id == "lead").unwrap();
        assert_eq!(after_lead.notes, before_lead.notes, "原轨道音符完全未动");
        assert_eq!(after_lead.seam, before_lead.seam);
        assert_eq!(editor.files.generated, before_generated, "不触碰 generated");
        for key in &before_archive_keys {
            assert!(editor.controller.track_graphs.contains_key(key));
        }
        assert_eq!(
            serde_json::to_string(editor.controller.track_graphs["lead"].saved()).unwrap(),
            lead_saved_before,
            "原轨道图档案不被覆盖"
        );

        let check = editor
            .controller
            .session
            .inspect_pins(&demo_tid, &editor.pin_host())
            .unwrap();
        assert!(check.track_passed, "演示轨 rev0 整轨通过: {check:#?}");
        assert_eq!(check.pins.len(), 2);
        assert!(check.pins.iter().all(|p| p.status == PinStatus::Effective));
        let track_view = after_snap.track(&demo_tid).unwrap();
        let rev0_gid = track_view.generation_graph.unwrap().graph_id;
        let proj = editor
            .controller
            .seam_delivery_projection(track_view, &check);
        assert_eq!(
            proj.channels.get("duration"),
            Some(&SeamChannelDelivery::Delivered)
        );
        assert_eq!(
            proj.channels.get("pitch_offset"),
            Some(&SeamChannelDelivery::Delivered)
        );
        let job = job_for_track(&editor, &demo_tid);
        assert!(!job.duration_overrides.is_empty() && !job.pitch_offsets.is_empty());

        let host = editor.pin_host();
        let text = crate::project::encode_project(
            &editor.controller.session,
            &editor.controller.track_graphs,
            editor.playback.voice_body,
            editor.playback.pitch_engine,
            &host,
        )
        .unwrap();
        let loaded = crate::project::decode_project(&text, &host).unwrap();
        assert!(loaded.graphs.contains_key("lead") && loaded.graphs.contains_key(&demo_tid));
        assert_eq!(
            loaded.session.snapshot().track(&demo_tid).unwrap().seam,
            track_view.seam
        );
        let orig_arc = &editor.controller.track_graphs[&demo_tid];
        let load_arc = &loaded.graphs[&demo_tid];
        assert_eq!(load_arc.revision_refs().len(), 4);
        for rev in 0..4 {
            let reference = GenerationGraphRef {
                graph_id: rev0_gid,
                revision: rev,
            };
            assert_eq!(
                load_arc.resolve(reference).unwrap().spec().seam,
                orig_arc.resolve(reference).unwrap().spec().seam
            );
        }

        for _ in 0..5 {
            let cur = editor.controller.session.history_pin();
            assert_ne!(cur, demo_before_pin);
            editor.controller.session.undo(cur).unwrap();
        }
        assert_eq!(editor.controller.session.history_pin(), demo_before_pin);
        assert_eq!(editor.controller.session.snapshot().tracks, before_tracks);
        let lead_check_after = editor
            .controller
            .session
            .inspect_pins("lead", &editor.pin_host())
            .unwrap();
        assert_eq!(
            lead_check_after, lead_check_before,
            "undo 回演示前 pin 检查后完全恢复"
        );
    }

    #[test]
    fn seam_demo_four_revision_journey_via_production_form_methods() {
        let mut editor = Editor::with_audio_mode(true);
        editor.load_seam_demo().unwrap();
        let demo_tid = editor.editing.track.clone();

        let initial_snap = editor.controller.session.snapshot();
        let initial_seam = initial_snap.track(&demo_tid).unwrap().seam.clone().unwrap();
        let gid = initial_snap
            .track(&demo_tid)
            .unwrap()
            .generation_graph
            .unwrap()
            .graph_id;
        let r0 = GenerationGraphRef {
            graph_id: gid,
            revision: 0,
        };
        let r1 = GenerationGraphRef {
            graph_id: gid,
            revision: 1,
        };
        let r2 = GenerationGraphRef {
            graph_id: gid,
            revision: 2,
        };
        let r3 = GenerationGraphRef {
            graph_id: gid,
            revision: 3,
        };
        assert_eq!(
            initial_snap.track(&demo_tid).unwrap().generation_graph,
            Some(r0)
        );

        let (dur_digest0, _pitch_digest0) = demo_pin_digests(&editor, &demo_tid);
        let dur_note_id = "d_xing".to_owned();
        let notes0 = initial_snap.track(&demo_tid).unwrap().notes.clone();
        let probe_codes = |editor: &Editor, reference: GenerationGraphRef| {
            let h = editor.pin_host();
            (h.source_phonemes.unwrap())(&demo_tid, Some(reference), "src_a", &notes0)
                .by_note
                .get(&dur_note_id)
                .cloned()
                .unwrap()
        };
        let codes_rev0 = probe_codes(&editor, r0);
        assert!(!codes_rev0.is_empty());

        // rev1：mandarin_overlay 改词表 -> digest 与真实 probe 音素序列都变，duration BaseChanged
        editor.ensure_seam_form();
        editor.cycle_seam_form_target_graph();
        assert_eq!(editor.panels.seam.target_graph, Some(r1));
        editor.submit_seam_form_explore_switch().unwrap();
        let snap1 = editor.controller.session.snapshot();
        assert_eq!(snap1.track(&demo_tid).unwrap().generation_graph, Some(r1));
        assert_eq!(
            snap1.track(&demo_tid).unwrap().seam.as_ref(),
            Some(&initial_seam)
        );
        let c1 = editor
            .controller
            .session
            .inspect_pins(&demo_tid, &editor.pin_host())
            .unwrap();
        let dur1 = c1.pins.iter().find(|p| p.channel == "duration").unwrap();
        assert_eq!(dur1.status, PinStatus::NeedsReview);
        assert!(dur1.reasons.contains(&PinIssueReason::BaseChanged));
        assert_eq!(dur1.base_digest, dur_digest0);
        assert!(
            c1.pins
                .iter()
                .any(|p| p.channel == "pitch_offset" && p.status == PinStatus::Effective)
        );
        let codes_rev1 = probe_codes(&editor, r1);
        assert_ne!(
            codes_rev1, codes_rev0,
            "rev1 hang2 overlay 改变来源 probe 音素序列"
        );

        // rev2：局部槽失配 -> 按目标图修线 -> 原子绑定恢复原 base_digest
        editor.cycle_seam_form_target_graph();
        assert_eq!(editor.panels.seam.target_graph, Some(r2));
        editor.submit_seam_form_explore_switch().unwrap();
        assert_eq!(
            editor
                .controller
                .session
                .snapshot()
                .track(&demo_tid)
                .unwrap()
                .seam
                .as_ref(),
            Some(&initial_seam)
        );
        let c2 = editor
            .controller
            .session
            .inspect_pins(&demo_tid, &editor.pin_host())
            .unwrap();
        assert!(!c2.track_passed);
        let dur2 = c2.pins.iter().find(|p| p.channel == "duration").unwrap();
        assert_ne!(dur2.status, PinStatus::Effective);
        assert!(dur2.reasons.iter().any(|reason| matches!(
            reason,
            PinIssueReason::SeamIncompatible(issues)
                if issues.iter().any(|i| matches!(i, SeamIssue::UnknownTargetSlot(t) if t == "duration_in"))
        )));
        assert!(
            c2.pins
                .iter()
                .any(|p| p.channel == "pitch_offset" && p.status == PinStatus::Effective)
        );

        assert!(editor.seam_form_reset_to_target());
        editor.submit_seam_form_bind().unwrap();
        let repaired_seam = editor
            .controller
            .session
            .snapshot()
            .track(&demo_tid)
            .unwrap()
            .seam
            .clone()
            .unwrap();
        let c2_fixed = editor
            .controller
            .session
            .inspect_pins(&demo_tid, &editor.pin_host())
            .unwrap();
        assert!(c2_fixed.track_passed);
        let dur_fixed = c2_fixed
            .pins
            .iter()
            .find(|p| p.channel == "duration")
            .unwrap();
        assert_eq!(dur_fixed.status, PinStatus::Effective);
        assert_eq!(dur_fixed.base_digest, dur_digest0);

        // rev3：delivery=None -> Effective 且 track_passed，但不送入 RenderJob
        editor.ensure_seam_form();
        assert!(!editor.panels.seam.user_edited);
        editor.cycle_seam_form_target_graph();
        assert_eq!(editor.panels.seam.target_graph, Some(r3));
        editor.submit_seam_form_explore_switch().unwrap();
        let c3 = editor
            .controller
            .session
            .inspect_pins(&demo_tid, &editor.pin_host())
            .unwrap();
        assert!(c3.track_passed);
        let dur3 = c3.pins.iter().find(|p| p.channel == "duration").unwrap();
        assert_eq!(dur3.status, PinStatus::Effective);
        assert_eq!(dur3.base_digest, dur_digest0);
        let track3 = editor
            .controller
            .session
            .snapshot()
            .track(&demo_tid)
            .unwrap()
            .clone();
        assert_eq!(track3.generation_graph, Some(r3));
        let proj3 = editor.controller.seam_delivery_projection(&track3, &c3);
        assert_eq!(
            proj3.channels.get("duration"),
            Some(&SeamChannelDelivery::NoDeliveryTarget)
        );
        let job3 = job_for_track(&editor, &demo_tid);
        assert!(job3.duration_overrides.is_empty());
        assert!(!job3.pitch_offsets.is_empty());

        editor
            .controller
            .session
            .undo(editor.controller.session.history_pin())
            .unwrap();
        let after_undo = editor
            .controller
            .session
            .snapshot()
            .track(&demo_tid)
            .unwrap()
            .clone();
        assert_eq!(after_undo.generation_graph, Some(r2));
        assert_eq!(after_undo.seam.as_ref(), Some(&repaired_seam));
    }

    #[test]
    fn load_seam_demo_rejects_preview_without_modifying_history_and_second_call_uses_new_id() {
        let mut editor = Editor::with_audio_mode(true);
        editor.load_seam_demo().unwrap();
        let pin = editor.controller.session.history_pin();
        let nodes = editor.controller.session.history_nodes().len();
        editor.preview_node = Some((pin, editor.controller.session.snapshot()));
        let err = editor.load_seam_demo().unwrap_err();
        assert!(matches!(err, AppError::Rejected(_)));
        assert_eq!(editor.controller.session.history_pin(), pin);
        assert_eq!(editor.controller.session.history_nodes().len(), nodes);

        editor.preview_node = None;
        editor.load_seam_demo().unwrap();
        assert_eq!(
            editor.editing.track, "seam_demo_2",
            "id 冲突时自动递增新轨 id"
        );
        assert!(
            editor
                .controller
                .session
                .snapshot()
                .track("seam_demo")
                .is_some()
        );
        assert!(
            editor
                .controller
                .session
                .snapshot()
                .track("seam_demo_2")
                .is_some()
        );
    }
}
