//! Chimera 物理建模引擎的 [`AcousticAdapter`] 实现。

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

/// 共享的 `TrackG2p` → `TrackPhonemeProbe` 转换：健康音符取音素 code 序列，坏音符保留失败原因。
pub fn track_probe_from_g2p(
    notes: &[parhelion_app::NoteView],
    g2p: &crate::phonetics::TrackG2p,
) -> parhelion_app::TrackPhonemeProbe {
    let mut probe = parhelion_app::TrackPhonemeProbe {
        failed_notes: g2p.failed_notes.clone(),
        model_errors: g2p.model_errors.clone(),
        ..Default::default()
    };
    for (note, syl) in notes.iter().zip(g2p.syllables.iter()) {
        if let Some(syl) = syl {
            let codes: Vec<String> =
                crate::phonetics::tokens_for_syllable(syl, note.content.melisma_flag)
                    .into_iter()
                    .map(|t| t.code)
                    .collect();
            if codes.is_empty() {
                let reason = format!("音符 {} 的音素序列为空", note.id);
                probe.failed_notes.insert(note.id.clone(), reason.clone());
                probe.model_errors.push(reason);
            } else {
                probe.by_note.insert(note.id.clone(), codes);
            }
        }
    }
    probe
}

/// 按指定 `chimera.phonemize` 节点的词表参数对全量 `notes` 做来源 probe（部分成功不丢弃健康项）。
pub fn probe_notes_for_phonemize_node(
    node: &super::StageNodeSpec,
    notes: &[parhelion_app::NoteView],
) -> parhelion_app::TrackPhonemeProbe {
    use parhelion_app::TrackPhonemeProbe;
    if node.kind != "chimera.phonemize" {
        return TrackPhonemeProbe::unsupported(format!(
            "节点 {}（{}）不是 chimera.phonemize 来源节点",
            node.id, node.kind
        ));
    }
    let installed = match super::dependencies::expected_phonemize_identity(node) {
        Ok(identity) => identity,
        Err(error) => {
            return TrackPhonemeProbe::unsupported(format!("G2P 实现不可用：{error}"));
        }
    };
    if node.dependency.as_ref() != Some(&installed) {
        return TrackPhonemeProbe::unsupported(
            "来源 G2P 节点依赖与已安装实现不一致，请先在「执行依赖」确认更新",
        );
    }
    let lexicon = match crate::synth::mandarin_lexicon_for_node(node) {
        Ok(lexicon) => lexicon,
        Err(error) => return TrackPhonemeProbe::unsupported(error),
    };
    let g2p = crate::phonetics::g2p_track_with_lexicon(notes, &lexicon);
    track_probe_from_g2p(notes, &g2p)
}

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

    /// 显式声明接缝与内置手调交付槽的 Chimera 八节点图；`dag_spec()` 本身仍保持 `seam: None`。
    pub fn seam_dag_spec(&self) -> DagSpec {
        use crate::adapter::{
            GraphBoundarySpec, SeamDeliveryKind, SeamDeliverySpec, SeamInputSlotSpec,
        };
        let slot = |name: &str, kind: SeamDeliveryKind, stage: &str| SeamInputSlotSpec {
            name: name.into(),
            value_schema: kind.expected_value_schema(),
            required: false,
            source: None,
            delivery: Some(SeamDeliverySpec {
                kind,
                stage: stage.into(),
            }),
        };
        let mut spec = self.dag_spec();
        spec.seam = Some(GraphBoundarySpec {
            id: "chimera.main.seam".into(),
            version: 1,
            inputs: vec![
                slot(
                    "pitch_offset_in",
                    SeamDeliveryKind::PitchOffsets,
                    "pitch_pins",
                ),
                slot(
                    "score_pitch_in",
                    SeamDeliveryKind::ScorePitches,
                    "pitch_pins",
                ),
                slot(
                    "duration_in",
                    SeamDeliveryKind::DurationOverrides,
                    "duration_pins",
                ),
            ],
            sources: Vec::new(),
        });
        spec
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
        use PortType::*;
        let stage = |id: &str, label: &str, inputs, outputs, supported_pins| StageNodeSpec {
            dependency: crate::adapter::dependencies::installed(&format!("chimera.{id}")).ok(),
            id: id.into(),
            kind: format!("chimera.{id}"),
            params: Default::default(),
            label: label.into(),
            inputs,
            outputs,
            supported_pins,
        };
        let port = |name: &str, kind| PortSpec::required(name, kind);
        let control = |name: &str| PortSpec::optional(name, ExtraControl(name.into()));
        let link = |source: &str, name: &str, target: &str| DagEdge {
            from_stage: source.into(),
            from_port: name.into(),
            to_stage: target.into(),
            to_port: name.into(),
        };
        DagSpec {
            stages: vec![
                stage(
                    "phonemize",
                    "歌词 → 音素（G2P）",
                    vec![PortSpec::score_input()],
                    vec![port("phones", Phonemes)],
                    vec![],
                ),
                stage(
                    "duration_predict",
                    "原始时长与手势",
                    vec![
                        PortSpec::score_input(),
                        port("phones", Phonemes),
                        control(EXTRA_VOICE_BODY),
                    ],
                    vec![port("raw", DurationPlan), port("native", AcousticFeatures)],
                    vec![],
                ),
                stage(
                    "duration_pins",
                    "时长手调与时间扭曲",
                    vec![port("raw", DurationPlan)],
                    vec![port("timing", DurationPlan)],
                    vec![PinKind::Duration],
                ),
                stage(
                    "timeline",
                    "发声时间轴",
                    vec![PortSpec::score_input(), port("timing", DurationPlan)],
                    vec![port("timeline", Timeline)],
                    vec![],
                ),
                stage(
                    "artic_plan",
                    "声道手势投影",
                    vec![port("native", AcousticFeatures), port("timeline", Timeline)],
                    vec![port("gestures", AcousticFeatures)],
                    vec![],
                ),
                stage(
                    "pitch_stage",
                    "基底音高",
                    vec![port("timeline", Timeline), control(EXTRA_PITCH_ENGINE)],
                    vec![port("base", PitchCurve)],
                    vec![],
                ),
                stage(
                    "pitch_pins",
                    "音高手调",
                    vec![port("base", PitchCurve), port("timeline", Timeline)],
                    vec![port("f0_curve", PitchCurve)],
                    vec![PinKind::PitchOffset, PinKind::ScorePitch],
                ),
                stage(
                    "vocal_tract_render",
                    "Chimera 物理声道合成",
                    vec![
                        port("gestures", AcousticFeatures),
                        port("f0_curve", PitchCurve),
                        control(EXTRA_VOICE_BODY),
                    ],
                    vec![port("pcm", Waveform)],
                    vec![],
                ),
            ],
            edges: vec![
                link("phonemize", "phones", "duration_predict"),
                link("duration_predict", "raw", "duration_pins"),
                link("duration_predict", "native", "artic_plan"),
                link("duration_pins", "timing", "timeline"),
                link("timeline", "timeline", "artic_plan"),
                link("timeline", "timeline", "pitch_stage"),
                link("timeline", "timeline", "pitch_pins"),
                link("pitch_stage", "base", "pitch_pins"),
                link("artic_plan", "gestures", "vocal_tract_render"),
                link("pitch_pins", "f0_curve", "vocal_tract_render"),
            ],
            terminal_stage: "vocal_tract_render".into(),
            terminal_port: "pcm".into(),
            seam: None,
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

    fn register_stages(
        &self,
        job: &crate::pipeline::RenderJob,
        registry: &mut crate::adapter::execution::Registry<crate::pipeline::Value>,
    ) {
        super::chimera_stages::build_registry(job, &self.dag_spec(), registry);
    }

    fn installed_dependency(
        &self,
        kind: &str,
    ) -> Result<Option<crate::adapter::execution::Identity>, String> {
        let known = self.dag_spec().stages.iter().any(|s| s.kind == kind)
            || matches!(
                kind,
                "chimera.stepped" | "chimera.default" | "chimera.portamento"
            );
        if known {
            super::dependencies::installed(kind).map(Some)
        } else {
            Ok(None)
        }
    }

    fn validate_node_spec(&self, node: &super::StageNodeSpec) -> Result<bool, String> {
        let schema = self
            .dag_spec()
            .stages
            .into_iter()
            .find(|stage| stage.kind == node.kind);
        let Some(schema) = schema else {
            return Ok(false);
        };
        super::chimera_stages::validate_stage_spec(&schema, node)?;
        Ok(true)
    }

    fn probe_track_phonemes(
        &self,
        _track_id: &str,
        notes: &[parhelion_app::NoteView],
        graph: &crate::adapter::graph::GraphInstance,
    ) -> parhelion_app::TrackPhonemeProbe {
        let supported = graph.spec().stages.iter().any(|node| {
            node.kind == "chimera.phonemize"
                && node
                    .outputs
                    .iter()
                    .any(|p| p.name == "phones" && p.port_type == super::PortType::Phonemes)
        });
        if !supported {
            return parhelion_app::TrackPhonemeProbe::unsupported(
                "当前图缺少受支持的 G2P 节点（chimera.phonemize），无法做音素预检",
            );
        }
        let installed = match super::dependencies::installed("chimera.phonemize") {
            Ok(identity) => identity,
            Err(error) => {
                return parhelion_app::TrackPhonemeProbe::unsupported(format!(
                    "G2P 实现不可用：{error}"
                ));
            }
        };
        let dependency_ok = graph
            .spec()
            .stages
            .iter()
            .filter(|node| node.kind == "chimera.phonemize")
            .all(|node| node.dependency.as_ref() == Some(&installed));
        if !dependency_ok {
            return parhelion_app::TrackPhonemeProbe::unsupported(
                "G2P 节点执行依赖与当前已安装实现不一致，请先在顶部「执行依赖」确认更新",
            );
        }

        let g2p = crate::phonetics::g2p_track(notes);
        track_probe_from_g2p(notes, &g2p)
    }

    fn voicebank_digest(&self) -> Option<String> {
        super::dependencies::voicebank_digest().map(str::to_owned)
    }

    fn phonology_digest(&self) -> Option<String> {
        super::dependencies::phonology_digest().map(str::to_owned)
    }

    fn render_waveform(
        &self,
        request: &RenderRequest,
        cancel: &AtomicBool,
    ) -> Result<WaveformOutput, String> {
        let tempo = crate::RenderTempoMap::from_effective_steps(
            request.tpqn,
            &request.tempo_events,
            request.start_tick,
            request.bpm,
        )?;
        let job = RenderJob {
            graph: request.graph.clone(),
            notes: request.notes.clone(),
            tpqn: request.tpqn,
            bpm: request.bpm,
            tempo,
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
        let graph = adapter.dag_spec();
        graph.validate().expect("valid chimera dag");
        for (source, target) in [
            ("duration_pins", "timeline"),
            ("timeline", "pitch_stage"),
            ("pitch_stage", "pitch_pins"),
            ("pitch_pins", "vocal_tract_render"),
        ] {
            assert!(
                graph
                    .edges
                    .iter()
                    .any(|edge| edge.from_stage == source && edge.to_stage == target)
            );
        }
        assert_eq!(adapter.extra_inputs().len(), 2);

        let note = parhelion_app::NoteView {
            id: "n1".into(),
            start_tick: 0,
            end_tick: 480,
            content: NoteContent {
                pitch: 64.into(),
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
            graph: None,
            notes: vec![note],
            tpqn: 480,
            bpm: 120.0,
            tempo_events: vec![],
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
