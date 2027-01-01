use parhelion::seam::{ChannelDecl, TrackSeam};
use parhelion_app::GenerationGraphRef;

use crate::adapter::chimera::ChimeraAdapter;
use crate::app::controller::graphs::resolve_seam_spec_in;
use crate::app::seam_form::{default_track_seam_for_spec, empty_draft_track_seam};
use crate::app::state::SeamPanelDraft;
use crate::*;

impl EditorApp {
    fn build_seam_draft_from_current(&self) -> SeamPanelDraft {
        let snap = self.controller.session.snapshot();
        let track_id = self.editing.track.clone();
        let opened_pin = snap.history_pin;
        let Some(track) = snap.track(&track_id) else {
            return SeamPanelDraft {
                initialized: true,
                track_id,
                opened_pin,
                target_graph: None,
                seam: empty_draft_track_seam(),
                user_edited: false,
            };
        };
        let target_graph = track.generation_graph;
        let seam = match &track.seam {
            Some(committed) => committed.clone(),
            None => resolve_seam_spec_in(&self.controller.track_graphs, &track_id, target_graph)
                .map(|spec| default_track_seam_for_spec(track, spec))
                .unwrap_or_else(empty_draft_track_seam),
        };
        SeamPanelDraft {
            initialized: true,
            track_id,
            opened_pin,
            target_graph,
            seam,
            user_edited: false,
        }
    }

    pub(crate) fn ensure_seam_form(&mut self) {
        let uninitialized =
            !self.panels.seam.initialized || self.panels.seam.track_id != self.editing.track;
        let clean_but_moved = self.panels.seam.initialized
            && !self.panels.seam.user_edited
            && self.panels.seam.opened_pin != self.controller.session.history_pin();
        if uninitialized || clean_but_moved {
            self.panels.seam = self.build_seam_draft_from_current();
        }
    }

    pub(crate) fn reload_seam_form(&mut self) {
        self.panels.seam = self.build_seam_draft_from_current();
    }

    pub(crate) fn seam_form_reset_to_target(&mut self) -> bool {
        self.ensure_seam_form();
        let draft = self.panels.seam.clone();
        let spec = resolve_seam_spec_in(
            &self.controller.track_graphs,
            &draft.track_id,
            draft.target_graph,
        )
        .cloned();
        let Some(spec) = spec else {
            self.flash("目标图未声明 seam · 未重置接线草稿", StatusKind::Warn);
            return false;
        };
        let snap = self.controller.session.snapshot();
        let Some(track) = snap.track(&draft.track_id) else {
            return false;
        };
        self.panels.seam.seam = default_track_seam_for_spec(track, &spec);
        self.panels.seam.user_edited = true;
        true
    }

    pub(crate) fn cycle_seam_form_target_graph(&mut self) {
        self.ensure_seam_form();
        let track_id = self.panels.seam.track_id.clone();
        let mut candidates: Vec<Option<GenerationGraphRef>> = vec![None];
        if let Some(archive) = self.controller.track_graphs.get(&track_id) {
            candidates.extend(archive.revision_refs().into_iter().map(Some));
        }
        let pos = candidates
            .iter()
            .position(|c| c == &self.panels.seam.target_graph)
            .unwrap_or(0);
        let next = (pos + 1) % candidates.len();
        self.panels.seam.target_graph = candidates[next];
        self.panels.seam.user_edited = true;
    }

    pub(crate) fn cycle_seam_form_route(&mut self, channel: &str) {
        self.ensure_seam_form();
        let draft = self.panels.seam.clone();
        let slot_inputs = resolve_seam_spec_in(
            &self.controller.track_graphs,
            &draft.track_id,
            draft.target_graph,
        )
        .map(|spec| spec.inputs.clone())
        .unwrap_or_default();

        let current_target = draft
            .seam
            .routes
            .iter()
            .find(|(ch, _)| ch == channel)
            .map(|(_, target)| target.as_str());
        let current_index = current_target
            .and_then(|target| slot_inputs.iter().position(|slot| slot.name == target))
            .map(|idx| idx + 1)
            .unwrap_or(0);
        let next_index = (current_index + 1) % (slot_inputs.len() + 1);

        let seam = &mut self.panels.seam.seam;
        if next_index == 0 {
            seam.routes.retain(|(ch, _)| ch != channel);
        } else {
            let slot = &slot_inputs[next_index - 1];
            if !seam.channels.iter().any(|c| c.id == channel) {
                seam.channels.push(ChannelDecl {
                    id: channel.to_owned(),
                    value_schema: slot.value_schema.clone(),
                });
            }
            if let Some(route) = seam.routes.iter_mut().find(|(ch, _)| ch == channel) {
                route.1 = slot.name.clone();
            } else {
                seam.routes.push((channel.to_owned(), slot.name.clone()));
            }
        }
        self.panels.seam.user_edited = true;
    }

    fn seam_form_readonly_rejection(&self) -> Option<AppError> {
        if self.preview_node.is_some() {
            Some(AppError::Rejected("历史预览中只读".to_owned()))
        } else {
            None
        }
    }

    /// 正式声库入口：只切换当前轨道的模板与接缝，不新增演示轨、音符或手调。
    pub(crate) fn use_chimera_seam_template(&mut self) -> Result<EditOutcome, AppError> {
        if let Some(err) = self.seam_form_readonly_rejection() {
            return Err(err);
        }
        let track_id = self.editing.track.clone();
        let expected = self.controller.session.history_pin();
        let snapshot = self.controller.session.snapshot();
        let track = snapshot
            .track(&track_id)
            .ok_or_else(|| AppError::TrackNotFound {
                track_id: track_id.clone(),
            })?
            .clone();
        let template = ChimeraAdapter::new().seam_dag_spec();
        let boundary = template.seam.as_ref().ok_or_else(|| {
            AppError::InvariantViolation("Chimera 手调接口模板缺少接缝声明".into())
        })?;
        let seam = default_track_seam_for_spec(&track, boundary);
        let result = self
            .controller
            .bind_track_seam_template(expected, &track_id, &template, seam);
        let copy = result.clone();
        self.report_edit(
            result,
            "已为当前轨道启用 Chimera 手调接口 · 未新增轨道或音符",
        );
        if let Ok(outcome) = &copy {
            self.reload_seam_form();
            self.panels.seam.opened_pin = outcome.history_pin;
        }
        copy
    }

    pub(crate) fn submit_seam_form_bind(&mut self) -> Result<EditOutcome, AppError> {
        if let Some(err) = self.seam_form_readonly_rejection() {
            return Err(err);
        }
        let draft = self.panels.seam.clone();
        let track_id = if draft.track_id.is_empty() {
            self.editing.track.clone()
        } else {
            draft.track_id
        };
        let seam: TrackSeam = draft.seam;
        let result = self.controller.bind_track_seam(
            draft.opened_pin,
            &track_id,
            Some(seam),
            draft.target_graph,
        );
        let copy = result.clone();
        self.report_edit(result, "接缝已原子绑定 · 兼容检查与图接口一致");
        if let Ok(outcome) = &copy {
            self.reload_seam_form();
            self.panels.seam.opened_pin = outcome.history_pin;
        }
        copy
    }

    pub(crate) fn submit_seam_form_explore_switch(&mut self) -> Result<EditOutcome, AppError> {
        if let Some(err) = self.seam_form_readonly_rejection() {
            return Err(err);
        }
        let draft = self.panels.seam.clone();
        let track_id = if draft.track_id.is_empty() {
            self.editing.track.clone()
        } else {
            draft.track_id
        };
        let result = self.controller.session.set_generation_graph(
            draft.opened_pin,
            &track_id,
            draft.target_graph,
        );
        let copy = result.clone();
        self.report_edit(result, "已仅切换生成图 · 已提交接缝与 routes 保留");
        if let Ok(outcome) = &copy {
            self.panels.seam.opened_pin = outcome.history_pin;
            if !draft.user_edited {
                self.reload_seam_form();
                self.panels.seam.opened_pin = outcome.history_pin;
            }
        }
        copy
    }

    pub(crate) fn submit_seam_form_unbind(&mut self) -> Result<EditOutcome, AppError> {
        if let Some(err) = self.seam_form_readonly_rejection() {
            return Err(err);
        }
        let draft = self.panels.seam.clone();
        let track_id = if draft.track_id.is_empty() {
            self.editing.track.clone()
        } else {
            draft.track_id
        };
        let result = self
            .controller
            .session
            .set_track_seam(draft.opened_pin, &track_id, None);
        let copy = result.clone();
        self.report_edit(result, "已解绑轨道接缝 · 生成图引用不变");
        if let Ok(outcome) = &copy {
            self.reload_seam_form();
            self.panels.seam.opened_pin = outcome.history_pin;
        }
        copy
    }
}
