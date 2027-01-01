//! UI-agnostic 会话控制器层。
//!
//! 这一层完全不依赖 `egui`/`eframe`，负责：
//! 1. 持有工程级 [`SvsSession`] 与轨道生成图档案（`track_graphs`）；
//! 2. 校验并注册默认声学引擎（Chimera）；
//! 3. 提供轨道生成图的解析、替换模板与按 `HistoryPin` 编辑（见 `graphs` 子模块）。

use std::sync::Arc;

use parhelion_app::{AppError, SvsSession};

use crate::adapter::AdapterRegistry;
use crate::adapter::chimera::ChimeraAdapter;
pub(crate) mod graphs;

pub(crate) use graphs::resolve_seam_schema_in;
pub(crate) use graphs::{source_phonology_in, source_probe_in};

pub(crate) struct SessionController {
    pub(crate) track_graphs: crate::project::TrackGraphs,
    pub(crate) adapters: AdapterRegistry,
    pub(crate) session: SvsSession,
}

impl SessionController {
    pub(crate) fn new(session: SvsSession) -> Result<Self, AppError> {
        let mut registry = AdapterRegistry::new();
        registry
            .register(Arc::new(ChimeraAdapter::new()))
            .map_err(|err| AppError::InvariantViolation(format!("默认引擎注册失败: {err}")))?;
        Self::with_adapters(session, registry)
    }

    pub(crate) fn with_adapters(
        session: SvsSession,
        adapters: AdapterRegistry,
    ) -> Result<Self, AppError> {
        if adapters.default_adapter().is_none() {
            return Err(AppError::InvariantViolation(
                "AdapterRegistry 至少需要注册一个声学引擎".into(),
            ));
        }
        Ok(Self {
            track_graphs: Default::default(),
            adapters,
            session,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapter::{
        AcousticAdapter, DagSpec, ExtraInputSpec, PortSpec, PortType, RenderRequest, StageNodeSpec,
        WaveformOutput,
    };
    use parhelion_app::{NewNote, NoteAddress, PinHost};
    use parhelion_host::WorkspaceScopedMinter;
    use std::sync::atomic::AtomicBool;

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
                seam: None,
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
    fn snapshot_at_previews_history_without_moving_cursor() {
        let session = SvsSession::new("ctrl-test", "lead", 480).expect("init session");
        let mut ctrl = SessionController::new(session).expect("init");
        let root = ctrl.session.history_pin();
        ctrl.session
            .insert_note(
                ctrl.session.history_pin(),
                "lead",
                NewNote::new("n1", 0, 480, 60),
            )
            .expect("insert n1");
        let after_insert = ctrl.session.history_pin();

        let preview = ctrl.session.snapshot_at(root).expect("snapshot at root");
        assert!(preview.tracks[0].notes.is_empty());
        assert_eq!(ctrl.session.history_pin(), after_insert);
        assert_eq!(ctrl.session.snapshot().tracks[0].notes.len(), 1);

        ctrl.session
            .insert_note(after_insert, "lead", NewNote::new("n2", 480, 960, 62))
            .expect("write at unchanged cursor");
        assert_eq!(ctrl.session.snapshot().tracks[0].notes.len(), 2);
    }

    #[test]
    fn session_edit_undo_and_pluggable_adapter_render() {
        let session = SvsSession::new("ctrl-render", "lead", 480).expect("init session");
        let mut ctrl = SessionController::new(session).expect("init");
        ctrl.session
            .insert_note(
                ctrl.session.history_pin(),
                "lead",
                NewNote::new("n1", 0, 480, 64),
            )
            .expect("insert n1");
        ctrl.session
            .insert_note(
                ctrl.session.history_pin(),
                "lead",
                NewNote::new("n2", 480, 960, 67),
            )
            .expect("insert n2");
        ctrl.session
            .set_tempo_milli_bpm(ctrl.session.history_pin(), 112_000)
            .expect("set tempo");

        ctrl.session
            .delete_notes(
                ctrl.session.history_pin(),
                vec![NoteAddress::new("lead", "n2")],
            )
            .expect("delete n2");
        assert_eq!(ctrl.session.snapshot().tracks[0].notes.len(), 1);

        ctrl.session
            .undo(ctrl.session.history_pin())
            .expect("undo delete");
        let snap = ctrl.session.snapshot();
        assert_eq!(snap.tracks[0].notes.len(), 2);

        let mut registry = AdapterRegistry::new();
        registry
            .register(Arc::new(SilentMockAdapter))
            .expect("register mock");
        let adapter = registry.get("mock.silent").expect("mock adapter");
        let vb_digest = adapter.voicebank_digest();
        let ph_digest = adapter.phonology_digest();
        let minter = WorkspaceScopedMinter::new("ctrl-render").expect("minter");
        let mint = |seq: u64, idx: u64| minter.mint(seq, idx);
        let host = PinHost {
            digest: &parhelion_host::pin_base_digest,
            voicebank_digest: vb_digest.as_deref(),
            phonology_digest: ph_digest.as_deref(),
            phonemes: crate::phonetics::probe_from_per_note(&crate::phonetics::kernel_phonemes),
            seam_schema_for: None,
            source_phonology: None,
            source_phonemes: None,
            mint_id: &mint,
        };
        let track = snap.track("lead").expect("lead track");
        let check = ctrl
            .session
            .inspect_pins("lead", &host)
            .expect("inspect pins");
        let base_bpm = snap
            .timeline
            .tempo_events
            .first()
            .map(|e| e.milli_bpm as f64 / 1000.0)
            .unwrap_or(120.0);
        let request = RenderRequest {
            graph: ctrl
                .graph_for(track)
                .map_err(AppError::Rejected)
                .expect("graph"),
            notes: track.notes.clone(),
            tpqn: snap.timeline.tpqn,
            bpm: base_bpm,
            tempo_events: vec![],
            start_tick: 0,
            pitch_offsets: check.lowered_pitch_offsets,
            score_pitches: check.lowered_score_pitch,
            duration_overrides: check
                .lowered_durations
                .iter()
                .flat_map(|(note_id, values)| {
                    values
                        .iter()
                        .map(|(index, duration)| (note_id.clone(), *index, *duration))
                })
                .collect(),
            extra_inputs: Default::default(),
        };
        let cancel = AtomicBool::new(false);
        let out = adapter
            .render_waveform(&request, &cancel)
            .expect("render via mock adapter");
        assert_eq!(out.samples.len(), 200);
        assert_eq!(out.sample_rate, 48_000);
    }
}
