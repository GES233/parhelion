use super::*;
use crate::adapter::graph::{
    Edit, GraphInstance,
    archive::{GraphArchive, Template},
};
use crate::pipeline::PitchEngineKind;
use parhelion_app::TrackView;

impl SessionController {
    /// Replace a template in one graph revision; the source template and old branches remain intact.
    pub(crate) fn replace_template(
        &mut self,
        expected: HistoryPin,
        id: &str,
        template: &crate::adapter::DagSpec,
    ) -> Result<EditOutcome, AppError> {
        template.validate().map_err(AppError::Rejected)?;
        let snapshot = self.session.snapshot();
        let track = snapshot.track(id).ok_or_else(|| AppError::TrackNotFound {
            track_id: id.into(),
        })?;
        let current = self
            .graph_for(track)
            .map_err(AppError::Rejected)?
            .unwrap_or(
                ChimeraAdapter::new()
                    .dag_spec()
                    .instantiate()
                    .map_err(AppError::Rejected)?,
            );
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
        self.edit_graph(expected, id, edits)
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
        self.graph_for(track).map_err(AppError::Rejected)?;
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
            let adapter = ChimeraAdapter::new();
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
            None => {
                static TEMPLATE: std::sync::LazyLock<Result<GraphInstance, String>> =
                    std::sync::LazyLock::new(|| ChimeraAdapter::new().dag_spec().instantiate());
                TEMPLATE.clone()?
            }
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
}

impl EditorController {
    pub fn edit_graph(&mut self, edits: Vec<Edit>) -> Result<EditOutcome, AppError> {
        let expected = self.ensure_writable()?;
        self.core
            .edit_graph(expected, &self.state.active_track_id, edits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_dependency_and_template_replacements_keep_old_branches_and_signatures() {
        let mut editor = EditorController::new("dependency-history", "lead", 480).unwrap();
        editor
            .core
            .session
            .insert_note(
                editor.snapshot().history_pin,
                "lead",
                NewNote::new("n", 0, 480, 60),
            )
            .unwrap();
        editor
            .upsert_pin(
                "n",
                PinDraft::PitchOffset(vec![parhelion_app::LocalPoint {
                    offset_tick: 0,
                    value_milli: 100,
                }]),
            )
            .unwrap();
        let before = editor.snapshot();
        let signatures = |editor: &EditorController| {
            editor
                .inspect_active_track_pins()
                .unwrap()
                .pins
                .into_iter()
                .map(|pin| (pin.id, pin.base_digest, pin.points, pin.durations))
                .collect::<Vec<_>>()
        };
        let original_pins = signatures(&editor);
        let mut unavailable = ChimeraAdapter::new().dag_spec();
        unavailable.stages[0]
            .dependency
            .as_mut()
            .unwrap()
            .resources
            .insert("mandarin-overlay".into(), "not-installed".into());
        let left = editor
            .core
            .replace_template(before.history_pin, "lead", &unavailable)
            .unwrap()
            .history_pin;
        assert_eq!(signatures(&editor), original_pins);
        let old_graph = editor
            .core
            .graph_for(editor.snapshot().track("lead").unwrap())
            .unwrap()
            .unwrap();
        let installed = ChimeraAdapter::new().dag_spec();
        let right = editor
            .core
            .replace_template(left, "lead", &installed)
            .unwrap()
            .history_pin;
        assert_ne!(left, right);
        assert!(
            !editor
                .core
                .replace_template(right, "lead", &installed)
                .unwrap()
                .changed
        );
        editor.jump_to(left).unwrap();
        assert_eq!(
            editor
                .core
                .graph_for(editor.snapshot().track("lead").unwrap())
                .unwrap()
                .unwrap()
                .spec(),
            old_graph.spec()
        );
        assert_eq!(signatures(&editor), original_pins);
        let mut sibling = installed.clone();
        sibling
            .stages
            .iter_mut()
            .find(|n| n.id == "pitch_stage")
            .unwrap()
            .kind = "chimera.stepped".into();
        let branch = editor
            .core
            .replace_template(left, "lead", &sibling)
            .unwrap()
            .history_pin;
        assert_ne!(branch, right);
        editor.jump_to(right).unwrap();
        assert_eq!(
            editor
                .core
                .graph_for(editor.snapshot().track("lead").unwrap())
                .unwrap()
                .unwrap()
                .spec(),
            &installed
        );
        let mut invalid = installed.clone();
        invalid.edges.clear();
        assert!(
            editor
                .core
                .replace_template(right, "lead", &invalid)
                .is_err()
        );
        assert_eq!(editor.snapshot().history_pin, right);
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

    fn rendered_kind(editor: &EditorController) -> Option<String> {
        let graph = editor.build_render_request(0).unwrap().graph?;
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
        let mut editor = EditorController::new("history", "lead", 480).unwrap();
        let root = editor.snapshot().history_pin;
        let left = editor
            .edit_graph(replace("chimera.stepped"))
            .unwrap()
            .history_pin;
        assert!(
            !editor
                .edit_graph(replace("chimera.stepped"))
                .unwrap()
                .changed
        );
        assert_eq!(editor.undo().unwrap().history_pin, root);
        assert_eq!(
            rendered_kind(&editor).as_deref(),
            Some("chimera.pitch_stage")
        );
        assert_eq!(editor.redo().unwrap().history_pin, left);
        editor.jump_to(root).unwrap();
        let right = editor
            .edit_graph(replace("chimera.default"))
            .unwrap()
            .history_pin;
        editor.enter_history_preview(left).unwrap();
        assert_eq!(rendered_kind(&editor).as_deref(), Some("chimera.stepped"));
        assert!(editor.edit_graph(replace("chimera.portamento")).is_err());
        assert_eq!(editor.snapshot().history_pin, right);
        editor.exit_history_preview();
        assert_eq!(rendered_kind(&editor).as_deref(), Some("chimera.default"));
        editor.jump_to(left).unwrap();
        let reference = editor
            .snapshot()
            .track("lead")
            .unwrap()
            .generation_graph
            .unwrap();
        let archive = &editor.core.track_graphs["lead"];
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
        let mut editor = EditorController::new("tracks", "lead", 480).unwrap();
        let root = editor.snapshot().history_pin;
        let current = editor
            .core
            .session
            .add_vocal_track(root, "harmony")
            .unwrap()
            .history_pin;
        assert!(matches!(
            editor
                .core
                .edit_graph(root, "lead", replace("chimera.default")),
            Err(AppError::StaleHistory { .. })
        ));
        assert!(
            editor
                .edit_graph(vec![Edit::Remove("missing".into())])
                .is_err()
        );
        assert!(editor.core.track_graphs.is_empty());
        assert_eq!(editor.snapshot().history_pin, current);
        editor.edit_graph(replace("chimera.stepped")).unwrap();
        editor.state.active_track_id = "harmony".into();
        assert_eq!(rendered_kind(&editor), None);
        editor.edit_graph(replace("chimera.default")).unwrap();
        let snapshot = editor.snapshot();
        let id = |track| {
            snapshot
                .track(track)
                .unwrap()
                .generation_graph
                .unwrap()
                .graph_id
        };
        assert_ne!(id("lead"), id("harmony"));
        editor.core.track_graphs.remove("harmony");
        assert!(editor.build_render_request(0).is_err());
    }
}
