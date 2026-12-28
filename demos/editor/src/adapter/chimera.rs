//! Chimera 物理建模引擎的 [`AcousticAdapter`] 实现。
//!
//! 将 Chimera 包装为可插拔的 3-Stage DAG：
//! - `artic_plan` (Score + DurationPin + voice_body -> AcousticFeatures)
//! - `pitch_stage` (Score + PitchPins + pitch_engine -> PitchCurve)
//! - `vocal_tract_render` (AcousticFeatures + PitchCurve + voice_body -> Waveform)

use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use parhelion_app::PinKind;

use crate::adapter::{
    AcousticAdapter, DagEdge, DagSpec, ExtraInputKind, ExtraInputSpec, ExtraValue, PortSpec,
    PortType, RenderRequest, StageNodeSpec, WaveformOutput,
};
use crate::pipeline::{PipelineCache, PitchEngineKind, RenderJob, run_pipeline};
use crate::synth::{SAMPLE_RATE, VoiceBody};

pub const EXTRA_VOICE_BODY: &str = "voice_body";
pub const EXTRA_PITCH_ENGINE: &str = "pitch_engine";

pub struct ChimeraAdapter {
    cache: Mutex<PipelineCache>,
}

impl Default for ChimeraAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl ChimeraAdapter {
    pub fn new() -> Self {
        Self {
            cache: Mutex::new(PipelineCache::default()),
        }
    }

    fn resolve_body(request: &RenderRequest) -> VoiceBody {
        match request.extra_inputs.get(EXTRA_VOICE_BODY) {
            Some(ExtraValue::Enum(s)) => match s.as_str() {
                "male" => VoiceBody::Male,
                "child" => VoiceBody::Child,
                _ => VoiceBody::Female,
            },
            _ => VoiceBody::Female,
        }
    }

    fn resolve_pitch_engine(request: &RenderRequest) -> PitchEngineKind {
        match request.extra_inputs.get(EXTRA_PITCH_ENGINE) {
            Some(ExtraValue::Enum(s)) => match s.as_str() {
                "chimera_default" => PitchEngineKind::ChimeraDefault,
                "stepped_autotune" => PitchEngineKind::SteppedAutoTune,
                _ => PitchEngineKind::Portamento,
            },
            _ => PitchEngineKind::Portamento,
        }
    }
}

impl AcousticAdapter for ChimeraAdapter {
    fn id(&self) -> &'static str {
        "chimera.physical"
    }

    fn display_name(&self) -> &'static str {
        "Chimera 物理建模声道"
    }

    fn dag_spec(&self) -> DagSpec {
        DagSpec {
            stages: vec![
                StageNodeSpec {
                    id: "artic_plan".into(),
                    kind: "artic_plan".into(),
                    params: Default::default(),
                    label: "音素与声道手势规划".into(),
                    inputs: vec![
                        PortSpec::score_input(),
                        PortSpec::optional("duration_plan", PortType::DurationPlan),
                        PortSpec::optional(
                            EXTRA_VOICE_BODY,
                            PortType::ExtraControl(EXTRA_VOICE_BODY.into()),
                        ),
                    ],
                    outputs: vec![PortSpec::required("gestures", PortType::AcousticFeatures)],
                    supported_pins: vec![PinKind::Duration],
                },
                StageNodeSpec {
                    id: "pitch_stage".into(),
                    kind: "pitch_stage".into(),
                    params: Default::default(),
                    label: "基底 + 手调音高曲线".into(),
                    inputs: vec![
                        PortSpec::score_input(),
                        PortSpec::optional(
                            EXTRA_PITCH_ENGINE,
                            PortType::ExtraControl(EXTRA_PITCH_ENGINE.into()),
                        ),
                    ],
                    outputs: vec![PortSpec::required("f0_curve", PortType::PitchCurve)],
                    supported_pins: vec![PinKind::PitchOffset, PinKind::ScorePitch],
                },
                StageNodeSpec {
                    id: "vocal_tract_render".into(),
                    kind: "vocal_tract_render".into(),
                    params: Default::default(),
                    label: "Chimera 物理声道合成".into(),
                    inputs: vec![
                        PortSpec::required("gestures", PortType::AcousticFeatures),
                        PortSpec::required("f0_curve", PortType::PitchCurve),
                        PortSpec::optional(
                            EXTRA_VOICE_BODY,
                            PortType::ExtraControl(EXTRA_VOICE_BODY.into()),
                        ),
                    ],
                    outputs: vec![PortSpec::required("pcm", PortType::Waveform)],
                    supported_pins: vec![],
                },
            ],
            edges: vec![
                DagEdge {
                    from_stage: "artic_plan".into(),
                    from_port: "gestures".into(),
                    to_stage: "vocal_tract_render".into(),
                    to_port: "gestures".into(),
                },
                DagEdge {
                    from_stage: "pitch_stage".into(),
                    from_port: "f0_curve".into(),
                    to_stage: "vocal_tract_render".into(),
                    to_port: "f0_curve".into(),
                },
            ],
            terminal_stage: "vocal_tract_render".into(),
            terminal_port: "pcm".into(),
        }
    }

    fn extra_inputs(&self) -> Vec<ExtraInputSpec> {
        vec![
            ExtraInputSpec {
                key: EXTRA_VOICE_BODY.into(),
                label: "声道体格".into(),
                kind: ExtraInputKind::Enum {
                    options: vec![
                        ("female".into(), "女声".into()),
                        ("male".into(), "男声".into()),
                        ("child".into(), "童声".into()),
                    ],
                    default: "female".into(),
                },
            },
            ExtraInputSpec {
                key: EXTRA_PITCH_ENGINE.into(),
                label: "基底唱法".into(),
                kind: ExtraInputKind::Enum {
                    options: vec![
                        ("portamento".into(), "滑音 · 柔颤音".into()),
                        ("chimera_default".into(), "引擎原生".into()),
                        ("stepped_autotune".into(), "平直 · 阶梯".into()),
                    ],
                    default: "portamento".into(),
                },
            },
        ]
    }

    fn voicebank_digest(&self) -> String {
        "chimera.physical-model.preview.v1".into()
    }

    fn phonology_digest(&self) -> String {
        "parhelion.mandarin.phonology.v1".into()
    }

    fn render_waveform(
        &self,
        request: &RenderRequest,
        cancel: &AtomicBool,
    ) -> Result<WaveformOutput, String> {
        let job = RenderJob {
            notes: request.notes.clone(),
            tpqn: request.tpqn,
            bpm: request.bpm,
            body: Self::resolve_body(request),
            pitch_engine: Self::resolve_pitch_engine(request),
            pitch_offsets: request.pitch_offsets.clone(),
            score_pitches: request.score_pitches.clone(),
            duration_overrides: request.duration_overrides.clone(),
            start_tick: request.start_tick,
        };
        let prev_cache = self
            .cache
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default();
        let out = run_pipeline(&job, prev_cache, cancel)?;
        if let Ok(mut guard) = self.cache.lock() {
            *guard = out.cache;
        }
        Ok(WaveformOutput {
            samples: out.samples,
            sample_rate: SAMPLE_RATE,
            channels: 1,
            duration_sec: out.duration_sec,
            summary: out.summary,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use parhelion_app::NoteContent;

    use super::*;

    #[test]
    fn chimera_adapter_dag_is_valid_and_renders_waveform() {
        let adapter = ChimeraAdapter::new();
        adapter.dag_spec().validate().expect("valid chimera dag");
        assert_eq!(adapter.extra_inputs().len(), 2);

        let note = parhelion_app::NoteView {
            id: "n1".into(),
            start_tick: 0,
            end_tick: 480,
            content: NoteContent {
                pitch: 64,
                lyric: Some("风".into()),
                explicit_phonemes: None,
                melisma_flag: false,
            },
        };
        let mut extra_inputs = BTreeMap::new();
        extra_inputs.insert(EXTRA_VOICE_BODY.into(), ExtraValue::Enum("female".into()));
        extra_inputs.insert(
            EXTRA_PITCH_ENGINE.into(),
            ExtraValue::Enum("portamento".into()),
        );
        let req = RenderRequest {
            notes: vec![note],
            tpqn: 480,
            bpm: 120.0,
            start_tick: 0,
            pitch_offsets: vec![],
            score_pitches: vec![],
            duration_overrides: vec![],
            extra_inputs,
        };
        let cancel = AtomicBool::new(false);
        let out = adapter
            .render_waveform(&req, &cancel)
            .expect("chimera adapter should render pcm");
        assert_eq!(out.sample_rate, SAMPLE_RATE);
        assert_eq!(out.channels, 1);
        assert!(!out.samples.is_empty());
        assert!(out.duration_sec > 0.3);
    }
}
