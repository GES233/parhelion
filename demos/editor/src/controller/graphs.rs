use super::*;
use crate::adapter::graph::{
    Edit, GraphInstance,
    archive::{GraphArchive, Template},
};
use crate::pipeline::PitchEngineKind;
use parhelion_app::TrackView;

impl SessionController {
    pub(crate) fn graph_for(&self, track: &TrackView) -> Result<Option<GraphInstance>, String> {
        let Some(reference) = track.generation_graph else {
            return Ok(None);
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
        assert_eq!(rendered_kind(&editor), None);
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
