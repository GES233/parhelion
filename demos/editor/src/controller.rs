#![allow(dead_code)]

//! UI-agnostic 编辑器控制器层。
//!
//! 这一层完全不依赖 `egui`/`eframe`，负责：
//! 1. 持有工程级 [`SvsSession`]、[`WorkspaceScopedMinter`] 与可插拔的 [`AdapterRegistry`]；
//! 2. 管理与界面无关的编辑器状态（当前轨、选中音符、工具模式、历史只读预览态、当前引擎与额外参数）；
//! 3. 将 UI 意图统一翻译为带 `HistoryPin` 校验的 `SvsSession` 操作，并在历史预览态下阻断写入；
//! 4. 将当前轨的音符与已准入手调组装为引擎无关的 [`RenderRequest`]，驱动任意 [`AcousticAdapter`] 产出 PCM 波形。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use parhelion_app::{
    AppError, EditOutcome, HistoryPin, NewNote, NoteAddress, NoteContent, NoteRetime,
    PinCheckReport, PinDraft, PinHost, RepatchOutcome, RepatchPreview, SessionSnapshot, SvsSession,
};
use parhelion_host::WorkspaceScopedMinter;

use crate::adapter::chimera::ChimeraAdapter;
use crate::adapter::{AcousticAdapter, AdapterRegistry, ExtraValue, RenderRequest, WaveformOutput};
use crate::phonetics::kernel_phonemes;
mod graphs;

/// 与具体渲染框架无关的编辑工具模式。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ControllerTool {
    Select,
    Brush,
    Split,
}

/// UI-agnostic 编辑器会话状态。
#[derive(Clone, Debug)]
pub struct ControllerState {
    pub active_track_id: String,
    pub selected_note_ids: BTreeSet<String>,
    pub tool: ControllerTool,
    /// 非 `None` 表示处于历史时光机只读预览态；任何写入操作都将被拒绝。
    pub preview_node: Option<HistoryPin>,
    pub active_adapter_id: String,
    pub extra_inputs: BTreeMap<String, ExtraValue>,
    pub playback_rate: f64,
}

impl ControllerState {
    pub fn new(active_track_id: impl Into<String>, active_adapter_id: impl Into<String>) -> Self {
        Self {
            active_track_id: active_track_id.into(),
            selected_note_ids: BTreeSet::new(),
            tool: ControllerTool::Select,
            preview_node: None,
            active_adapter_id: active_adapter_id.into(),
            extra_inputs: BTreeMap::new(),
            playback_rate: 1.0,
        }
    }
}

pub(super) struct SessionController {
    pub(super) track_graphs: crate::project::TrackGraphs,
    pub(super) session: SvsSession,
    pub(super) registry: AdapterRegistry,
    default_adapter_id: &'static str,
}

impl SessionController {
    pub(super) fn new(session: SvsSession) -> Result<Self, AppError> {
        let mut registry = AdapterRegistry::new();
        let chimera = Arc::new(ChimeraAdapter::new());
        let default_adapter_id = chimera.id();
        registry
            .register(chimera)
            .map_err(|err| AppError::InvariantViolation(format!("默认引擎注册失败: {err}")))?;

        Ok(Self {
            track_graphs: Default::default(),
            session,
            registry,
            default_adapter_id,
        })
    }
}

/// 编排 `SvsSession`、宿主端口与可插拔声学 DAG Adapter 的无头控制器。
pub struct EditorController {
    core: SessionController,
    minter: WorkspaceScopedMinter,
    pub state: ControllerState,
}

impl EditorController {
    /// 创建一个带有默认 `ChimeraAdapter` 的编辑器控制器。
    pub fn new(
        workspace_id: impl Into<String>,
        initial_track_id: impl Into<String>,
        tpqn: u64,
    ) -> Result<Self, AppError> {
        let workspace_id = workspace_id.into();
        let initial_track_id = initial_track_id.into();
        let session = SvsSession::new(&workspace_id, &initial_track_id, tpqn)?;
        let minter = WorkspaceScopedMinter::new(&workspace_id)
            .map_err(|err| AppError::Rejected(format!("无效的 workspace id: {err:?}")))?;

        let core = SessionController::new(session)?;
        let default_adapter_id = core.default_adapter_id;
        Ok(Self {
            core,
            minter,
            state: ControllerState::new(initial_track_id, default_adapter_id),
        })
    }

    pub fn session(&self) -> &SvsSession {
        &self.core.session
    }

    pub fn registry(&self) -> &AdapterRegistry {
        &self.core.registry
    }

    pub fn register_adapter(&mut self, adapter: Arc<dyn AcousticAdapter>) -> Result<(), AppError> {
        self.core
            .registry
            .register(adapter)
            .map_err(AppError::Rejected)
    }

    pub fn set_active_adapter(&mut self, adapter_id: &str) -> Result<(), AppError> {
        if self.core.registry.get(adapter_id).is_none() {
            return Err(AppError::Rejected(format!(
                "未注册的声学引擎: {adapter_id}"
            )));
        }
        self.state.active_adapter_id = adapter_id.to_owned();
        Ok(())
    }

    pub fn active_adapter(&self) -> Result<Arc<dyn AcousticAdapter>, AppError> {
        self.core
            .registry
            .get(&self.state.active_adapter_id)
            .ok_or_else(|| {
                AppError::Rejected(format!(
                    "当前选中的声学引擎不可用: {}",
                    self.state.active_adapter_id
                ))
            })
    }

    /// 返回当前工程最新快照。
    pub fn snapshot(&self) -> SessionSnapshot {
        self.core.session.snapshot()
    }

    /// 返回界面应展示的快照：若处于历史只读预览态则物化 `preview_node`，否则返回当前快照。
    pub fn effective_snapshot(&self) -> Result<SessionSnapshot, AppError> {
        match self.state.preview_node {
            Some(pin) => self.core.session.snapshot_at(pin),
            None => Ok(self.core.session.snapshot()),
        }
    }

    /// 进入历史只读预览态，不移动实际历史游标。
    pub fn enter_history_preview(&mut self, pin: HistoryPin) -> Result<SessionSnapshot, AppError> {
        let snap = self.core.session.snapshot_at(pin)?;
        self.state.preview_node = Some(pin);
        Ok(snap)
    }

    /// 退出历史只读预览态。
    pub fn exit_history_preview(&mut self) {
        self.state.preview_node = None;
    }

    /// 写入守卫：处于历史只读预览态时拒绝任何修改，返回当前可写游标。
    pub fn ensure_writable(&self) -> Result<HistoryPin, AppError> {
        if self.state.preview_node.is_some() {
            return Err(AppError::Rejected(
                "当前处于历史只读预览态，请先退出预览再进行编辑".into(),
            ));
        }
        Ok(self.core.session.history_pin())
    }

    pub fn select_notes<I>(&mut self, ids: I)
    where
        I: IntoIterator<Item = String>,
    {
        self.state.selected_note_ids = ids.into_iter().collect();
    }

    pub fn clear_selection(&mut self) {
        self.state.selected_note_ids.clear();
    }

    pub fn insert_note(&mut self, note: NewNote) -> Result<EditOutcome, AppError> {
        let expected = self.ensure_writable()?;
        let track_id = self.state.active_track_id.clone();
        self.core.session.insert_note(expected, &track_id, note)
    }

    pub fn update_note(
        &mut self,
        note_id: &str,
        content: NoteContent,
    ) -> Result<EditOutcome, AppError> {
        let expected = self.ensure_writable()?;
        let track_id = self.state.active_track_id.clone();
        self.core
            .session
            .update_note(expected, &track_id, note_id, content)
    }

    pub fn retime_notes(&mut self, edits: Vec<NoteRetime>) -> Result<EditOutcome, AppError> {
        let expected = self.ensure_writable()?;
        self.core.session.retime_notes(expected, edits)
    }

    pub fn delete_selected_notes(&mut self) -> Result<EditOutcome, AppError> {
        let expected = self.ensure_writable()?;
        let addresses: Vec<NoteAddress> = self
            .state
            .selected_note_ids
            .iter()
            .map(|id| NoteAddress::new(&self.state.active_track_id, id))
            .collect();
        let outcome = self.core.session.delete_notes(expected, addresses)?;
        if outcome.changed {
            self.state.selected_note_ids.clear();
        }
        Ok(outcome)
    }

    pub fn split_note(
        &mut self,
        note_id: &str,
        right_id: &str,
        split_tick: u64,
    ) -> Result<EditOutcome, AppError> {
        let expected = self.ensure_writable()?;
        let track_id = self.state.active_track_id.clone();
        self.core
            .session
            .split_note(expected, &track_id, note_id, right_id, split_tick)
    }

    pub fn merge_notes(&mut self, note_ids: Vec<String>) -> Result<EditOutcome, AppError> {
        let expected = self.ensure_writable()?;
        let track_id = self.state.active_track_id.clone();
        self.core.session.merge_notes(expected, &track_id, note_ids)
    }

    pub fn set_tempo_milli_bpm(&mut self, milli_bpm: u64) -> Result<EditOutcome, AppError> {
        let expected = self.ensure_writable()?;
        self.core.session.set_tempo_milli_bpm(expected, milli_bpm)
    }

    pub fn undo(&mut self) -> Result<EditOutcome, AppError> {
        let expected = self.ensure_writable()?;
        let outcome = self.core.session.undo(expected)?;
        self.prune_selection();
        Ok(outcome)
    }

    pub fn redo(&mut self) -> Result<EditOutcome, AppError> {
        let expected = self.ensure_writable()?;
        let outcome = self.core.session.redo(expected)?;
        self.prune_selection();
        Ok(outcome)
    }

    pub fn jump_to(&mut self, target: HistoryPin) -> Result<EditOutcome, AppError> {
        let expected = self.ensure_writable()?;
        let outcome = self.core.session.jump_to(expected, target)?;
        self.prune_selection();
        Ok(outcome)
    }

    /// 清理已不存在于当前轨的选中音符 ID。
    fn prune_selection(&mut self) {
        let snap = self.core.session.snapshot();
        if let Some(track) = snap
            .tracks
            .iter()
            .find(|t| t.id == self.state.active_track_id)
        {
            let alive: BTreeSet<&str> = track.notes.iter().map(|n| n.id.as_str()).collect();
            self.state
                .selected_note_ids
                .retain(|id| alive.contains(id.as_str()));
        } else {
            self.state.selected_note_ids.clear();
        }
    }

    fn with_pin_host<R>(&self, f: impl FnOnce(&PinHost<'_>) -> R) -> Result<R, AppError> {
        let adapter = self.active_adapter()?;
        let vb_digest = adapter.voicebank_digest();
        let ph_digest = adapter.phonology_digest();
        let minter = &self.minter;
        let phonemes = |content: &NoteContent| kernel_phonemes(content);
        let mint_id = |seq: u64, idx: u64| minter.mint(seq, idx);
        let host = PinHost {
            digest: &parhelion_host::pin_base_digest,
            voicebank_digest: vb_digest.as_deref(),
            phonology_digest: ph_digest.as_deref(),
            phonemes: &phonemes,
            mint_id: &mint_id,
        };
        Ok(f(&host))
    }

    pub fn inspect_active_track_pins(&self) -> Result<PinCheckReport, AppError> {
        let track_id = self.state.active_track_id.clone();
        self.with_pin_host(|host| self.core.session.inspect_pins(&track_id, host))?
    }

    pub fn upsert_pin(&mut self, note_id: &str, draft: PinDraft) -> Result<EditOutcome, AppError> {
        let expected = self.ensure_writable()?;
        let track_id = self.state.active_track_id.clone();
        let adapter = self.active_adapter()?;
        let vb_digest = adapter.voicebank_digest();
        let ph_digest = adapter.phonology_digest();
        let phonemes = |content: &NoteContent| kernel_phonemes(content);
        let mint_id = |seq: u64, idx: u64| self.minter.mint(seq, idx);
        let host = PinHost {
            digest: &parhelion_host::pin_base_digest,
            voicebank_digest: vb_digest.as_deref(),
            phonology_digest: ph_digest.as_deref(),
            phonemes: &phonemes,
            mint_id: &mint_id,
        };
        self.core
            .session
            .upsert_pin(expected, &track_id, note_id, draft, &host)
    }

    pub fn preview_repatch(&self, selected_old_ids: &[String]) -> Result<RepatchPreview, AppError> {
        let expected = self.core.session.history_pin();
        let track_id = self.state.active_track_id.clone();
        self.with_pin_host(|host| {
            self.core
                .session
                .preview_repatch(expected, &track_id, selected_old_ids, host)
        })?
    }

    pub fn apply_repatch(
        &mut self,
        selected_old_ids: &[String],
    ) -> Result<RepatchOutcome, AppError> {
        let expected = self.ensure_writable()?;
        let track_id = self.state.active_track_id.clone();
        let adapter = self.active_adapter()?;
        let vb_digest = adapter.voicebank_digest();
        let ph_digest = adapter.phonology_digest();
        let phonemes = |content: &NoteContent| kernel_phonemes(content);
        let mint_id = |seq: u64, idx: u64| self.minter.mint(seq, idx);
        let host = PinHost {
            digest: &parhelion_host::pin_base_digest,
            voicebank_digest: vb_digest.as_deref(),
            phonology_digest: ph_digest.as_deref(),
            phonemes: &phonemes,
            mint_id: &mint_id,
        };
        self.core
            .session
            .apply_repatch(expected, &track_id, selected_old_ids, &host)
    }

    /// 将当前轨的音符、已准入手调、工程速度与引擎额外参数组装为引擎无关的 [`RenderRequest`]。
    pub fn build_render_request(&self, start_tick: u64) -> Result<RenderRequest, AppError> {
        let snap = self.effective_snapshot()?;
        let track = snap
            .tracks
            .iter()
            .find(|t| t.id == self.state.active_track_id)
            .ok_or_else(|| AppError::TrackNotFound {
                track_id: self.state.active_track_id.clone(),
            })?;
        let check = self.inspect_active_track_pins()?;
        let base_bpm = snap
            .timeline
            .tempo_events
            .first()
            .map(|e| e.milli_bpm as f64 / 1000.0)
            .unwrap_or(120.0);
        let bpm = (base_bpm * self.state.playback_rate).max(1.0);
        let duration_overrides = check
            .lowered_durations
            .iter()
            .flat_map(|(note_id, values)| {
                values
                    .iter()
                    .map(|(index, duration)| (note_id.clone(), *index, *duration))
            })
            .collect();
        Ok(RenderRequest {
            graph: self.core.graph_for(track).map_err(AppError::Rejected)?,
            notes: track.notes.clone(),
            tpqn: snap.timeline.tpqn,
            bpm,
            start_tick,
            pitch_offsets: check.lowered_pitch_offsets,
            score_pitches: check.lowered_score_pitch,
            duration_overrides,
            extra_inputs: self.state.extra_inputs.clone(),
        })
    }

    /// 通过当前选中的 [`AcousticAdapter`] 渲染当前轨的 PCM 波形。
    pub fn render_active_track_waveform(
        &self,
        start_tick: u64,
        cancel: &AtomicBool,
    ) -> Result<WaveformOutput, AppError> {
        let adapter = self.active_adapter()?;
        let request = self.build_render_request(start_tick)?;
        adapter
            .render_waveform(&request, cancel)
            .map_err(AppError::Rejected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapter::{DagSpec, ExtraInputSpec, PortSpec, PortType, StageNodeSpec};

    struct SilentMockAdapter;

    impl AcousticAdapter for SilentMockAdapter {
        fn id(&self) -> &'static str {
            "mock.silent"
        }

        fn display_name(&self) -> &'static str {
            "Silent Mock"
        }

        fn dag_spec(&self) -> DagSpec {
            DagSpec {
                stages: vec![StageNodeSpec {
                    dependency: None,
                    id: "render".into(),
                    kind: "render".into(),
                    params: Default::default(),
                    label: "Render".into(),
                    inputs: vec![PortSpec::score_input()],
                    outputs: vec![PortSpec::required("pcm", PortType::Waveform)],
                    supported_pins: vec![],
                }],
                edges: vec![],
                terminal_stage: "render".into(),
                terminal_port: "pcm".into(),
            }
        }

        fn extra_inputs(&self) -> Vec<ExtraInputSpec> {
            vec![]
        }

        fn voicebank_digest(&self) -> Option<String> {
            Some("mock.vb.v1".into())
        }

        fn phonology_digest(&self) -> Option<String> {
            Some("mock.ph.v1".into())
        }

        fn render_waveform(
            &self,
            request: &RenderRequest,
            _cancel: &AtomicBool,
        ) -> Result<WaveformOutput, String> {
            Ok(WaveformOutput {
                samples: vec![0.0; request.notes.len() * 100],
                sample_rate: 48_000,
                channels: 1,
                duration_sec: 0.1,
                summary: "mock".into(),
            })
        }
    }

    #[test]
    fn preview_mode_blocks_writes_until_exited() {
        let mut ctrl = EditorController::new("ctrl-test", "lead", 480).expect("init");
        let root = ctrl.snapshot().history_pin;
        ctrl.insert_note(NewNote::new("n1", 0, 480, 60))
            .expect("insert");

        let preview = ctrl.enter_history_preview(root).expect("enter preview");
        assert!(preview.tracks[0].notes.is_empty());
        assert!(ctrl.insert_note(NewNote::new("n2", 480, 960, 62)).is_err());

        ctrl.exit_history_preview();
        assert_eq!(
            ctrl.effective_snapshot().expect("snap").tracks[0]
                .notes
                .len(),
            1
        );
        ctrl.insert_note(NewNote::new("n2", 480, 960, 62))
            .expect("writable after exit");
    }

    #[test]
    fn controller_manages_selection_delete_undo_and_pluggable_adapter_render() {
        let mut ctrl = EditorController::new("ctrl-render", "lead", 480).expect("init");
        ctrl.insert_note(NewNote::new("n1", 0, 480, 64))
            .expect("insert n1");
        ctrl.insert_note(NewNote::new("n2", 480, 960, 67))
            .expect("insert n2");
        ctrl.set_tempo_milli_bpm(112_000).expect("set tempo");

        ctrl.select_notes(["n2".to_owned()]);
        ctrl.delete_selected_notes().expect("delete n2");
        assert_eq!(ctrl.snapshot().tracks[0].notes.len(), 1);
        assert!(ctrl.state.selected_note_ids.is_empty());

        ctrl.undo().expect("undo delete");
        assert_eq!(ctrl.snapshot().tracks[0].notes.len(), 2);

        // 切换到任意其他 AcousticAdapter，无需改动控制器代码。
        ctrl.register_adapter(Arc::new(SilentMockAdapter))
            .expect("register mock");
        ctrl.set_active_adapter("mock.silent")
            .expect("switch adapter");
        let cancel = AtomicBool::new(false);
        let out = ctrl
            .render_active_track_waveform(0, &cancel)
            .expect("render via mock adapter");
        assert_eq!(out.samples.len(), 200);
        assert_eq!(out.sample_rate, 48_000);
    }
}
