use super::SessionController;
use crate::adapter::AcousticAdapter;
use crate::adapter::graph::{
    Edit, GraphInstance,
    archive::{GraphArchive, Template},
};
use crate::pipeline::PitchEngineKind;
use parhelion_app::{AppError, EditOutcome, HistoryPin, TrackView};
use std::collections::BTreeMap;
use std::sync::Arc;

impl SessionController {
    pub(crate) fn adapter_for_track(
        &self,
        track_id: &str,
    ) -> Result<Arc<dyn AcousticAdapter>, String> {
        let provider = self.track_provider_for(track_id);
        self.adapters
            .get(&provider)
            .or_else(|| self.adapters.default_adapter())
            .ok_or_else(|| format!("未找到轨道 {track_id} 对应的声学引擎：{provider}"))
    }

    pub(crate) fn default_graph_for_track(&self, track_id: &str) -> Result<GraphInstance, String> {
        self.adapter_for_track(track_id)?.dag_spec().instantiate()
    }

    /// 在当前图归档的私有副本上准备模板替换；只有调用方成功提交会话后才发布归档。
    fn template_replacement_candidate(
        &self,
        track: &TrackView,
        template: &crate::adapter::DagSpec,
    ) -> Result<(GraphArchive, Option<parhelion_app::GenerationGraphRef>), AppError> {
        template.validate().map_err(AppError::Rejected)?;
        let current = match self.graph_for(track).map_err(AppError::Rejected)? {
            Some(graph) => graph,
            None => self
                .default_graph_for_track(&track.id)
                .map_err(AppError::Rejected)?,
        };
        let mut edits: Vec<_> = current
            .spec()
            .stages
            .iter()
            .map(|node| Edit::Remove(node.id.clone()))
            .collect();
        edits.extend(template.stages.iter().cloned().map(Edit::Add));
        edits.extend(template.edges.iter().cloned().map(Edit::Connect));
        edits.push(Edit::Terminal {
            stage: template.terminal_stage.clone(),
            port: template.terminal_port.clone(),
        });
        edits.push(Edit::Seam(template.seam.clone()));

        let parent = track
            .generation_graph
            .map_or(0, |reference| reference.revision);
        let mut archive = if let Some(existing) = self.track_graphs.get(&track.id) {
            existing.clone()
        } else {
            let graph_id = self
                .track_graphs
                .values()
                .map(|archive| archive.reference().graph_id)
                .max()
                .unwrap_or(0)
                .checked_add(1)
                .ok_or_else(|| AppError::Rejected("生成图身份耗尽".into()))?;
            let adapter = self
                .adapter_for_track(&track.id)
                .map_err(AppError::Rejected)?;
            GraphArchive::new(
                graph_id,
                Template {
                    provider: adapter.id().into(),
                    version: "chimera.v1".into(),
                    resources: BTreeMap::new(),
                    spec: adapter.dag_spec(),
                },
            )
            .map_err(AppError::Rejected)?
        };
        let reference = archive.append(parent, edits).map_err(AppError::Rejected)?;
        if let Some(reference) = reference {
            let candidate = archive.resolve(reference).map_err(AppError::Rejected)?;
            self.adapters
                .validate_node_params(candidate.spec())
                .map_err(AppError::Rejected)?;
        }
        Ok((archive, reference))
    }

    /// Replace a template in one graph revision; the source template and old branches remain intact.
    pub(crate) fn replace_template(
        &mut self,
        expected: HistoryPin,
        id: &str,
        template: &crate::adapter::DagSpec,
    ) -> Result<EditOutcome, AppError> {
        let current = self.session.history_pin();
        if current != expected {
            return Err(AppError::StaleHistory { expected, current });
        }
        let snapshot = self.session.snapshot();
        let track = snapshot.track(id).ok_or_else(|| AppError::TrackNotFound {
            track_id: id.into(),
        })?;
        let (archive, reference) = self.template_replacement_candidate(track, template)?;
        let Some(reference) = reference else {
            return Ok(EditOutcome {
                history_pin: expected,
                changed: false,
            });
        };
        let outcome = self
            .session
            .set_generation_graph(expected, id, Some(reference))?;
        self.track_graphs.insert(id.into(), archive);
        Ok(outcome)
    }

    /// 为当前轨道原子更换模板并绑定接缝；旧图分支保留，失败不发布候选归档。
    pub(crate) fn bind_track_seam_template(
        &mut self,
        expected: HistoryPin,
        track_id: &str,
        template: &crate::adapter::DagSpec,
        target_seam: parhelion::seam::TrackSeam,
    ) -> Result<EditOutcome, AppError> {
        let current = self.session.history_pin();
        if current != expected {
            return Err(AppError::StaleHistory { expected, current });
        }
        let snapshot = self.session.snapshot();
        let track = snapshot
            .track(track_id)
            .ok_or_else(|| AppError::TrackNotFound {
                track_id: track_id.into(),
            })?;
        let (archive, graph_change) = self.template_replacement_candidate(track, template)?;
        let reference = graph_change.or(track.generation_graph).unwrap_or_else(|| {
            parhelion_app::GenerationGraphRef {
                graph_id: archive.reference().graph_id,
                revision: 0,
            }
        });
        let boundary = archive
            .resolve(reference)
            .map_err(AppError::Rejected)?
            .spec()
            .seam
            .as_ref();
        let issues = crate::adapter::check_track_boundary_binding(&target_seam, boundary);
        if !issues.is_empty() {
            let detail = issues
                .iter()
                .map(crate::adapter::boundary_binding_issue_zh)
                .collect::<Vec<_>>()
                .join("；");
            return Err(AppError::Rejected(format!(
                "轨道 {track_id} 模板与接缝绑定预检未通过（{} 项）：{detail}",
                issues.len()
            )));
        }
        let outcome =
            self.session
                .bind_track_seam(expected, track_id, Some(target_seam), Some(reference))?;
        self.track_graphs.insert(track_id.into(), archive);
        Ok(outcome)
    }

    pub(crate) fn seam_spec_for_ref(
        &self,
        track_id: &str,
        reference: Option<parhelion_app::GenerationGraphRef>,
    ) -> Option<&crate::adapter::GraphBoundarySpec> {
        resolve_seam_spec_in(&self.track_graphs, track_id, reference)
    }

    /// 按快照轨道记录的 `(track_id, generation_graph)` 解析当时图声明的 `SeamSchema`。
    /// `None` 引用与 `graph_for` 一致解析到轨道图档案的 revision 0；找不到图或图未声明 seam 返回 `None`。
    #[allow(dead_code)]
    pub(crate) fn seam_schema_for_ref(
        &self,
        track_id: &str,
        reference: Option<parhelion_app::GenerationGraphRef>,
    ) -> Option<parhelion::seam::SeamSchema> {
        resolve_seam_schema_in(&self.track_graphs, track_id, reference)
    }

    /// 按轨道 `seam` 与该快照 `graph_for(track)` 的 `DagSpec.seam` 计算内置手调交付投影（只读纯查询）。
    pub(crate) fn seam_delivery_projection(
        &self,
        track: &TrackView,
        check: &parhelion_app::PinCheckReport,
    ) -> crate::adapter::SeamDeliveryProjection {
        if let Some(track_seam) = &track.seam
            && let Ok(Some(graph)) = self.graph_for(track)
            && let Some(seam_spec) = &graph.spec().seam
        {
            return crate::adapter::project_seam_delivery(track_seam, seam_spec, check);
        }
        crate::adapter::SeamDeliveryProjection::default()
    }

    /// 绑定/解绑轨道接缝与生成图引用：兼容时一次落一条历史边，预检失败不修改会话或图档案。
    #[allow(dead_code)]
    pub(crate) fn bind_track_seam(
        &mut self,
        expected: HistoryPin,
        track_id: &str,
        target_seam: Option<parhelion::seam::TrackSeam>,
        target_graph: Option<parhelion_app::GenerationGraphRef>,
    ) -> Result<EditOutcome, AppError> {
        if let Some(seam) = &target_seam {
            let boundary = self.seam_spec_for_ref(track_id, target_graph);
            let issues = crate::adapter::check_track_boundary_binding(seam, boundary);
            if !issues.is_empty() {
                let detail = issues
                    .iter()
                    .map(crate::adapter::boundary_binding_issue_zh)
                    .collect::<Vec<_>>()
                    .join("；");
                return Err(AppError::Rejected(format!(
                    "轨道 {track_id} 接缝边界绑定预检未通过（{} 项）：{detail}",
                    issues.len()
                )));
            }
        }
        self.session
            .bind_track_seam(expected, track_id, target_seam, target_graph)
    }

    pub(crate) fn graph_for(&self, track: &TrackView) -> Result<Option<GraphInstance>, String> {
        let Some(reference) = track.generation_graph else {
            return self
                .track_graphs
                .get(&track.id)
                .map(|archive| {
                    archive
                        .resolve(parhelion_app::GenerationGraphRef {
                            graph_id: archive.reference().graph_id,
                            revision: 0,
                        })
                        .cloned()
                        .map(Some)
                })
                .unwrap_or(Ok(None));
        };
        let archive = self
            .track_graphs
            .get(&track.id)
            .ok_or_else(|| format!("轨道 {} 缺少生成图档案", track.id))?;
        Ok(Some(archive.resolve(reference)?.clone()))
    }

    pub(crate) fn edit_graph(
        &mut self,
        expected: HistoryPin,
        id: &str,
        edits: Vec<Edit>,
    ) -> Result<EditOutcome, AppError> {
        let current = self.session.history_pin();
        if current != expected {
            return Err(AppError::StaleHistory { expected, current });
        }
        let snapshot = self.session.snapshot();
        let track = snapshot.track(id).ok_or_else(|| AppError::TrackNotFound {
            track_id: id.into(),
        })?;
        let mut candidate = match self.graph_for(track).map_err(AppError::Rejected)? {
            Some(graph) => graph,
            None => self
                .default_graph_for_track(id)
                .map_err(AppError::Rejected)?,
        };
        candidate
            .commit(edits.clone())
            .map_err(AppError::Rejected)?;
        self.adapters
            .validate_node_params(candidate.spec())
            .map_err(AppError::Rejected)?;
        let parent = track
            .generation_graph
            .map_or(0, |reference| reference.revision);
        let mut archive = if let Some(existing) = self.track_graphs.get(id) {
            existing.clone()
        } else {
            let graph_id = self
                .track_graphs
                .values()
                .map(|archive| archive.reference().graph_id)
                .max()
                .unwrap_or(0)
                .checked_add(1)
                .ok_or_else(|| AppError::Rejected("生成图身份耗尽".into()))?;
            let adapter = self.adapter_for_track(id).map_err(AppError::Rejected)?;
            GraphArchive::new(
                graph_id,
                Template {
                    provider: adapter.id().into(),
                    version: "chimera.v1".into(),
                    resources: BTreeMap::new(),
                    spec: adapter.dag_spec(),
                },
            )
            .map_err(AppError::Rejected)?
        };
        let Some(reference) = archive.append(parent, edits).map_err(AppError::Rejected)? else {
            return Ok(EditOutcome {
                history_pin: expected,
                changed: false,
            });
        };
        let outcome = self
            .session
            .set_generation_graph(expected, id, Some(reference))?;
        self.track_graphs.insert(id.into(), archive);
        Ok(outcome)
    }

    pub(crate) fn pitch_node(
        &self,
        track: &TrackView,
        fallback: PitchEngineKind,
    ) -> Result<(crate::adapter::StageNodeSpec, PitchEngineKind), String> {
        let graph = match self.graph_for(track)? {
            Some(graph) => graph,
            None => self.default_graph_for_track(&track.id)?,
        };
        let node = graph
            .spec()
            .stages
            .iter()
            .find(|node| node.id == "pitch_stage")
            .ok_or("该图没有基底唱法节点")?;
        let engine = match node.kind.as_str() {
            "chimera.pitch_stage" => fallback,
            "chimera.stepped" => PitchEngineKind::SteppedAutoTune,
            "chimera.portamento" => PitchEngineKind::Portamento,
            "chimera.default" => PitchEngineKind::ChimeraDefault,
            _ => return Err(format!("自定义唱法：{}", node.kind)),
        };
        Ok((node.clone(), engine))
    }

    pub(crate) fn track_provider_for(&self, track_id: &str) -> String {
        self.track_graphs
            .get(track_id)
            .map(|archive| archive.provider().to_owned())
            .unwrap_or_else(|| {
                self.adapters
                    .default_id()
                    .unwrap_or("chimera.physical")
                    .to_owned()
            })
    }

    pub(crate) fn set_node_parameters(
        &mut self,
        expected: HistoryPin,
        track_id: &str,
        updates: Vec<(String, String, Option<crate::adapter::ExtraValue>)>,
    ) -> Result<EditOutcome, AppError> {
        let edits = updates
            .into_iter()
            .map(|(stage, key, value)| Edit::Parameter { stage, key, value })
            .collect();
        self.edit_graph(expected, track_id, edits)
    }

    pub(crate) fn voice_body_for(
        &self,
        track: &TrackView,
        fallback: crate::synth::VoiceBody,
    ) -> crate::synth::VoiceBody {
        let Ok(Some(graph)) = self.graph_for(track) else {
            return fallback;
        };
        for node_id in ["duration_predict", "vocal_tract_render"] {
            if let Some(node) = graph.spec().stages.iter().find(|node| node.id == node_id)
                && let Some(crate::adapter::ExtraValue::Enum(name)) = node.params.get("voice_body")
                && let Some(body) = crate::synth::VoiceBody::ALL
                    .into_iter()
                    .find(|body| body.chimera_name() == name.as_str())
            {
                return body;
            }
        }
        fallback
    }

    pub(crate) fn set_track_voice_body(
        &mut self,
        expected: HistoryPin,
        track_id: &str,
        body: crate::synth::VoiceBody,
    ) -> Result<EditOutcome, AppError> {
        let value = Some(crate::adapter::ExtraValue::Enum(
            body.chimera_name().to_owned(),
        ));
        self.set_node_parameters(
            expected,
            track_id,
            vec![
                (
                    "duration_predict".into(),
                    "voice_body".into(),
                    value.clone(),
                ),
                ("vocal_tract_render".into(), "voice_body".into(), value),
            ],
        )
    }
}

pub(crate) fn resolve_seam_spec_in<'a>(
    graphs: &'a crate::project::TrackGraphs,
    track_id: &str,
    reference: Option<parhelion_app::GenerationGraphRef>,
) -> Option<&'a crate::adapter::GraphBoundarySpec> {
    let archive = graphs.get(track_id)?;
    let reference = reference.unwrap_or(parhelion_app::GenerationGraphRef {
        graph_id: archive.reference().graph_id,
        revision: 0,
    });
    let instance = archive.resolve(reference).ok()?;
    instance.spec().seam.as_ref()
}

pub(crate) fn resolve_seam_schema_in(
    graphs: &crate::project::TrackGraphs,
    track_id: &str,
    reference: Option<parhelion_app::GenerationGraphRef>,
) -> Option<parhelion::seam::SeamSchema> {
    resolve_seam_spec_in(graphs, track_id, reference).map(|seam| seam.to_kernel())
}

/// 与 `resolve_seam_spec_in` 同一图解析规则：按传入 `reference` 解析，`None` 解析到轨道档案 revision 0。
pub(crate) fn resolve_graph_instance_in(
    graphs: &crate::project::TrackGraphs,
    track_id: &str,
    reference: Option<parhelion_app::GenerationGraphRef>,
) -> Option<GraphInstance> {
    let archive = graphs.get(track_id)?;
    let reference = reference.unwrap_or(parhelion_app::GenerationGraphRef {
        graph_id: archive.reference().graph_id,
        revision: 0,
    });
    archive.resolve(reference).ok().cloned()
}

/// 逻辑来源槽名 → 目标图 revision 中的具体来源节点：显式 `sources` 优先，未列出时回退同名
/// `chimera.phonemize` 节点 id 的 `"phones"` 端口；最终只接受 `chimera.phonemize` 节点。
pub(crate) fn resolve_seam_source_node_in(
    graphs: &crate::project::TrackGraphs,
    track_id: &str,
    reference: Option<parhelion_app::GenerationGraphRef>,
    logical_source: &str,
) -> Option<crate::adapter::StageNodeSpec> {
    let instance = resolve_graph_instance_in(graphs, track_id, reference)?;
    let spec = instance.spec();
    let seam_spec = spec.seam.as_ref()?;
    if let Some(entry) = seam_spec
        .sources
        .iter()
        .find(|entry| entry.name == logical_source)
    {
        let node = spec.stages.iter().find(|node| node.id == entry.node)?;
        let port_ok = node.outputs.iter().any(|port| {
            port.name == entry.port && port.port_type == crate::adapter::PortType::Phonemes
        });
        if port_ok && node.kind == "chimera.phonemize" {
            Some(node.clone())
        } else {
            None
        }
    } else {
        let node = spec
            .stages
            .iter()
            .find(|node| node.id == logical_source && node.kind == "chimera.phonemize")?;
        let port_ok = node.outputs.iter().any(|port| {
            port.name == "phones" && port.port_type == crate::adapter::PortType::Phonemes
        });
        if port_ok { Some(node.clone()) } else { None }
    }
}

pub(crate) fn source_phonology_in(
    graphs: &crate::project::TrackGraphs,
    track_id: &str,
    reference: Option<parhelion_app::GenerationGraphRef>,
    logical_source: &str,
) -> Option<Option<String>> {
    let node = resolve_seam_source_node_in(graphs, track_id, reference, logical_source)?;
    crate::adapter::dependencies::phonology_digest_for_node(&node)
        .ok()
        .map(Some)
}

pub(crate) fn source_probe_in(
    graphs: &crate::project::TrackGraphs,
    track_id: &str,
    reference: Option<parhelion_app::GenerationGraphRef>,
    logical_source: &str,
    notes: &[parhelion_app::NoteView],
) -> parhelion_app::TrackPhonemeProbe {
    match resolve_seam_source_node_in(graphs, track_id, reference, logical_source) {
        Some(node) => crate::adapter::chimera::probe_notes_for_phonemize_node(&node, notes),
        None => parhelion_app::TrackPhonemeProbe::unsupported(format!(
            "接缝来源槽 {logical_source} 未绑定到可用的 phonemize 来源端口"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapter::chimera::ChimeraAdapter;
    use parhelion_app::{NewNote, PinDraft, PinHost, SvsSession};

    #[test]
    fn node_parameter_gesture_unifies_voice_body_history_and_rejects_invalid_params() {
        use crate::adapter::ExtraValue;
        use crate::synth::VoiceBody;

        let session = SvsSession::new("params-gesture", "lead", 480).unwrap();
        let mut ctrl = SessionController::new(session).unwrap();
        let base_pin = ctrl.session.history_pin();
        let track = ctrl.session.snapshot().tracks[0].clone();
        assert_eq!(
            ctrl.voice_body_for(&track, VoiceBody::Female),
            VoiceBody::Female
        );

        let bad_value = ctrl.set_node_parameters(
            base_pin,
            "lead",
            vec![(
                "duration_predict".into(),
                "voice_body".into(),
                Some(ExtraValue::Enum("giant".into())),
            )],
        );
        assert!(bad_value.is_err());
        assert_eq!(ctrl.session.history_pin(), base_pin);

        let bad_key = ctrl.set_node_parameters(
            base_pin,
            "lead",
            vec![(
                "phonemize".into(),
                "unknown_param".into(),
                Some(ExtraValue::Bool(true)),
            )],
        );
        assert!(bad_key.is_err());
        assert_eq!(ctrl.session.history_pin(), base_pin);

        let out = ctrl
            .set_track_voice_body(base_pin, "lead", VoiceBody::Male)
            .unwrap();
        assert!(out.changed);
        let track_after = ctrl.session.snapshot().tracks[0].clone();
        assert_eq!(
            ctrl.voice_body_for(&track_after, VoiceBody::Female),
            VoiceBody::Male
        );

        let noop = ctrl
            .set_track_voice_body(out.history_pin, "lead", VoiceBody::Male)
            .unwrap();
        assert!(!noop.changed);
        assert_eq!(noop.history_pin, out.history_pin);

        let undone = ctrl.session.undo(out.history_pin).unwrap();
        let track_undo = ctrl.session.snapshot().tracks[0].clone();
        assert_eq!(
            ctrl.voice_body_for(&track_undo, VoiceBody::Female),
            VoiceBody::Female
        );
        assert!(undone.changed);
    }
    use parhelion_host::WorkspaceScopedMinter;

    #[test]
    fn explicit_dependency_and_template_replacements_keep_old_branches_and_signatures() {
        let session = SvsSession::new("dependency-history", "lead", 480).unwrap();
        let mut ctrl = SessionController::new(session).unwrap();
        let minter = WorkspaceScopedMinter::new("dependency-history").unwrap();
        let mint = |seq: u64, idx: u64| minter.mint(seq, idx);
        let host = PinHost {
            digest: &parhelion_host::pin_base_digest,
            voicebank_digest: Some("vb-test"),
            phonology_digest: Some("ph-test"),
            phonemes: crate::phonetics::probe_from_per_note(&crate::phonetics::kernel_phonemes),
            seam_schema_for: None,
            source_phonology: None,
            source_phonemes: None,
            mint_id: &mint,
        };
        ctrl.session
            .insert_note(
                ctrl.session.history_pin(),
                "lead",
                NewNote::new("n", 0, 480, 60),
            )
            .unwrap();
        ctrl.session
            .upsert_pin(
                ctrl.session.history_pin(),
                "lead",
                "n",
                PinDraft::PitchOffset(vec![parhelion_app::LocalPoint::from_offset_milli(0, 100)]),
                &host,
            )
            .unwrap();
        let before = ctrl.session.snapshot();
        let signatures = |ctrl: &SessionController| {
            ctrl.session
                .inspect_pins("lead", &host)
                .unwrap()
                .pins
                .into_iter()
                .map(|pin| (pin.id, pin.base_digest, pin.points, pin.durations))
                .collect::<Vec<_>>()
        };
        let original_pins = signatures(&ctrl);
        let mut unavailable = ChimeraAdapter::new().dag_spec();
        unavailable.stages[0]
            .dependency
            .as_mut()
            .unwrap()
            .resources
            .insert("mandarin-overlay".into(), "not-installed".into());
        let left = ctrl
            .replace_template(before.history_pin, "lead", &unavailable)
            .unwrap()
            .history_pin;
        assert_eq!(signatures(&ctrl), original_pins);
        let old_graph = ctrl
            .graph_for(ctrl.session.snapshot().track("lead").unwrap())
            .unwrap()
            .unwrap();
        let installed = ChimeraAdapter::new().dag_spec();
        let right = ctrl
            .replace_template(left, "lead", &installed)
            .unwrap()
            .history_pin;
        assert_ne!(left, right);
        assert!(
            !ctrl
                .replace_template(right, "lead", &installed)
                .unwrap()
                .changed
        );
        ctrl.session
            .jump_to(ctrl.session.history_pin(), left)
            .unwrap();
        assert_eq!(
            ctrl.graph_for(ctrl.session.snapshot().track("lead").unwrap())
                .unwrap()
                .unwrap()
                .spec(),
            old_graph.spec()
        );
        assert_eq!(signatures(&ctrl), original_pins);
        let mut sibling = installed.clone();
        sibling
            .stages
            .iter_mut()
            .find(|n| n.id == "pitch_stage")
            .unwrap()
            .kind = "chimera.stepped".into();
        let branch = ctrl
            .replace_template(left, "lead", &sibling)
            .unwrap()
            .history_pin;
        assert_ne!(branch, right);
        ctrl.session
            .jump_to(ctrl.session.history_pin(), right)
            .unwrap();
        assert_eq!(
            ctrl.graph_for(ctrl.session.snapshot().track("lead").unwrap())
                .unwrap()
                .unwrap()
                .spec(),
            &installed
        );
        let mut invalid = installed.clone();
        invalid.edges.clear();
        assert!(ctrl.replace_template(right, "lead", &invalid).is_err());
        assert_eq!(ctrl.session.history_pin(), right);
    }

    fn replace(kind: &str) -> Vec<Edit> {
        let mut node = ChimeraAdapter::new()
            .dag_spec()
            .stages
            .into_iter()
            .find(|node| node.id == "pitch_stage")
            .unwrap();
        node.kind = kind.into();
        vec![Edit::Replace(node)]
    }

    fn rendered_kind(ctrl: &SessionController, track: &TrackView) -> Option<String> {
        let graph = ctrl.graph_for(track).unwrap()?;
        Some(
            graph
                .spec()
                .stages
                .iter()
                .find(|node| node.id == "pitch_stage")
                .unwrap()
                .kind
                .clone(),
        )
    }

    #[test]
    fn graph_history_resolves_preview_and_siblings_without_moving_cursor() {
        let session = SvsSession::new("history", "lead", 480).unwrap();
        let mut ctrl = SessionController::new(session).unwrap();
        let root = ctrl.session.history_pin();
        let left = ctrl
            .edit_graph(root, "lead", replace("chimera.stepped"))
            .unwrap()
            .history_pin;
        assert!(
            !ctrl
                .edit_graph(left, "lead", replace("chimera.stepped"))
                .unwrap()
                .changed
        );
        assert_eq!(
            ctrl.session
                .undo(ctrl.session.history_pin())
                .unwrap()
                .history_pin,
            root
        );
        assert_eq!(
            rendered_kind(&ctrl, ctrl.session.snapshot().track("lead").unwrap()).as_deref(),
            Some("chimera.pitch_stage")
        );
        assert_eq!(
            ctrl.session
                .redo(ctrl.session.history_pin())
                .unwrap()
                .history_pin,
            left
        );
        ctrl.session
            .jump_to(ctrl.session.history_pin(), root)
            .unwrap();
        let right = ctrl
            .edit_graph(
                ctrl.session.history_pin(),
                "lead",
                replace("chimera.default"),
            )
            .unwrap()
            .history_pin;
        let preview_snap = ctrl.session.snapshot_at(left).unwrap();
        assert_eq!(
            rendered_kind(&ctrl, preview_snap.track("lead").unwrap()).as_deref(),
            Some("chimera.stepped")
        );
        assert_eq!(ctrl.session.history_pin(), right);
        assert_eq!(
            rendered_kind(&ctrl, ctrl.session.snapshot().track("lead").unwrap()).as_deref(),
            Some("chimera.default")
        );
        ctrl.session
            .jump_to(ctrl.session.history_pin(), left)
            .unwrap();
        let reference = ctrl
            .session
            .snapshot()
            .track("lead")
            .unwrap()
            .generation_graph
            .unwrap();
        let archive = &ctrl.track_graphs["lead"];
        assert_ne!(reference, archive.reference());
        assert_eq!(
            archive
                .saved_at(reference)
                .unwrap()
                .restore()
                .unwrap()
                .reference(),
            reference
        );
    }

    #[test]
    fn graph_edits_are_track_local_and_fail_without_publishing() {
        let session = SvsSession::new("tracks", "lead", 480).unwrap();
        let mut ctrl = SessionController::new(session).unwrap();
        let root = ctrl.session.history_pin();
        let current = ctrl
            .session
            .add_vocal_track(root, "harmony")
            .unwrap()
            .history_pin;
        assert!(matches!(
            ctrl.edit_graph(root, "lead", replace("chimera.default")),
            Err(AppError::StaleHistory { .. })
        ));
        assert!(
            ctrl.edit_graph(current, "lead", vec![Edit::Remove("missing".into())])
                .is_err()
        );
        assert!(ctrl.track_graphs.is_empty());
        assert_eq!(ctrl.session.history_pin(), current);
        ctrl.edit_graph(current, "lead", replace("chimera.stepped"))
            .unwrap();
        assert_eq!(
            rendered_kind(&ctrl, ctrl.session.snapshot().track("harmony").unwrap()),
            None
        );
        ctrl.edit_graph(
            ctrl.session.history_pin(),
            "harmony",
            replace("chimera.default"),
        )
        .unwrap();
        let snapshot = ctrl.session.snapshot();
        let id = |track| {
            snapshot
                .track(track)
                .unwrap()
                .generation_graph
                .unwrap()
                .graph_id
        };
        assert_ne!(id("lead"), id("harmony"));
        ctrl.track_graphs.remove("harmony");
        assert!(ctrl.graph_for(snapshot.track("harmony").unwrap()).is_err());
    }
}
