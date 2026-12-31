//! Chimera 引擎的 DAG 节点算子实现（含 G2P Step 节点 `chimera.phonemize`）与参数 schema 校验。

use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;

use super::execution::{Identity, Registry, Stage};
use super::{DagSpec, ExtraValue, StageNodeSpec};
use crate::curve::{PitchIntervention, build_offset_tracks, build_score_tracks};
use crate::pipeline::{Controls, Data, Timeline, Timing, Value, phrase, voice};
use crate::synth::VoiceBody;

#[derive(Clone)]
pub(crate) struct Operator {
    kind: String,
    schema: super::StageNodeSpec,
    controls: Option<Controls>,
}

pub(crate) fn build_registry(
    job: &crate::pipeline::RenderJob,
    template: &DagSpec,
    registry: &mut Registry<Value>,
) {
    for schema in &template.stages {
        let controls = match schema.kind.as_str() {
            "chimera.duration_predict" | "chimera.vocal_tract_render" => {
                Some(Controls::Body(job.body))
            }
            "chimera.pitch_stage" => Some(Controls::Engine(job.pitch_engine)),
            "chimera.duration_pins" => Some(Controls::Duration(job.duration_overrides.clone())),
            "chimera.pitch_pins" => Some(Controls::Pitch(
                job.pitch_offsets.clone(),
                job.score_pitches.clone(),
            )),
            _ => None,
        };
        if schema.kind == "chimera.pitch_stage" {
            for (kind, engine) in [
                (
                    "chimera.stepped",
                    crate::pipeline::PitchEngineKind::SteppedAutoTune,
                ),
                (
                    "chimera.default",
                    crate::pipeline::PitchEngineKind::ChimeraDefault,
                ),
                (
                    "chimera.portamento",
                    crate::pipeline::PitchEngineKind::Portamento,
                ),
            ] {
                registry.insert(
                    kind.into(),
                    Box::new(Operator {
                        kind: kind.into(),
                        schema: schema.clone(),
                        controls: Some(Controls::Engine(engine)),
                    }),
                );
            }
        }
        registry.insert(
            schema.kind.clone(),
            Box::new(Operator {
                kind: schema.kind.clone(),
                schema: schema.clone(),
                controls,
            }),
        );
    }
}

fn parse_voice_body(value: &ExtraValue) -> Option<VoiceBody> {
    let ExtraValue::Enum(name) = value else {
        return None;
    };
    VoiceBody::ALL
        .into_iter()
        .find(|body| body.chimera_name() == name.as_str())
}

fn voice_body_param(node: &StageNodeSpec, fallback: VoiceBody) -> Result<VoiceBody, String> {
    match node.params.get("voice_body") {
        None => Ok(fallback),
        Some(value) => parse_voice_body(value).ok_or_else(|| {
            format!(
                "节点 {} 的 voice_body 参数必须是 female / male / child",
                node.id
            )
        }),
    }
}

pub(crate) fn validate_stage_spec(
    schema: &StageNodeSpec,
    node: &StageNodeSpec,
) -> Result<(), String> {
    if node.inputs != schema.inputs || node.outputs != schema.outputs {
        return Err(format!("端口或参数不符合 {}", node.kind));
    }
    for (key, value) in &node.params {
        let valid = match (schema.kind.as_str(), key.as_str()) {
            ("chimera.duration_predict" | "chimera.vocal_tract_render", "voice_body") => {
                parse_voice_body(value).is_some()
            }
            _ => false,
        };
        if !valid {
            return Err(format!("节点 {} 不支持参数 {} 或参数值非法", node.id, key));
        }
    }
    Ok(())
}

impl Stage<Value> for Operator {
    fn context(&self) -> Option<Value> {
        self.controls
            .clone()
            .map(|controls| Value(std::sync::Arc::new(Data::Controls(controls))))
    }

    fn identity(&self) -> Identity {
        self.verified_identity()
            .expect("identity verified before execution")
    }

    fn verified_identity(&self) -> Result<Identity, String> {
        super::dependencies::installed(&self.kind)
    }

    fn validate(&self, node: &StageNodeSpec) -> Result<(), String> {
        validate_stage_spec(&self.schema, node)
    }

    fn run(
        &self,
        node: &StageNodeSpec,
        inputs: &BTreeMap<&str, &Value>,
        cancel: &AtomicBool,
    ) -> Result<BTreeMap<String, Value>, String> {
        use std::sync::Arc;

        let get = |name: &str| inputs.get(name).map(|value| &*value.0);
        let single =
            |name: &str, data| Ok(BTreeMap::from([(name.to_owned(), Value(Arc::new(data)))]));
        let mismatch = || format!("{} 输入不符合阶段契约", node.id);
        match (self.schema.kind.as_str(), &self.controls) {
            ("chimera.phonemize", _) => {
                let Some(Data::Score(score)) = get("score") else {
                    return Err(mismatch());
                };
                single("phones", Data::Phones(phrase::phonemize(&score.notes())))
            }
            ("chimera.duration_predict", Some(Controls::Body(default_body))) => {
                let (Some(Data::Score(score)), Some(Data::Phones(phones))) =
                    (get("score"), get("phones"))
                else {
                    return Err(mismatch());
                };
                let body = voice_body_param(node, *default_body)?;
                let raw = Arc::new(phrase::predict(
                    &score.notes(),
                    phones,
                    &score.clock.tempo,
                    body,
                )?);
                Ok(BTreeMap::from([
                    ("raw".into(), Value(Arc::new(Data::Raw(raw.clone())))),
                    ("native".into(), Value(Arc::new(Data::Native(raw)))),
                ]))
            }
            ("chimera.duration_pins", Some(Controls::Duration(pins))) => {
                let Some(Data::Raw(raw)) = get("raw") else {
                    return Err(mismatch());
                };
                single(
                    "timing",
                    Data::Timing(Arc::new(Timing::new(
                        raw.clone(),
                        phrase::intervene(raw, pins),
                    ))),
                )
            }
            ("chimera.timeline", _) => {
                let (Some(Data::Score(score)), Some(Data::Timing(timing))) =
                    (get("score"), get("timing"))
                else {
                    return Err(mismatch());
                };
                let end = phrase::end_time(&timing.native, &timing.phrases);
                single(
                    "timeline",
                    Data::Timeline(Timeline::new(score.clone(), timing.clone(), end)),
                )
            }
            ("chimera.artic_plan", _) => {
                let (Some(Data::Native(native)), Some(Data::Timeline(time))) =
                    (get("native"), get("timeline"))
                else {
                    return Err(mismatch());
                };
                if !Arc::ptr_eq(native, &time.timing.native) {
                    return Err("原生手势与时长规划来源不一致".into());
                }
                single(
                    "gestures",
                    Data::Artic(phrase::project(
                        native,
                        &time.timing.phrases,
                        time.score.timeline_notes[0].midi,
                    )?),
                )
            }
            ("chimera.pitch_stage", Some(Controls::Engine(engine))) => {
                let Some(Data::Timeline(time)) = get("timeline") else {
                    return Err(mismatch());
                };
                let predictor = engine.build();
                single(
                    "base",
                    Data::Base(
                        predictor.run(&time.score.timeline_notes, time.end)?,
                        predictor.strip_vibrato(),
                    ),
                )
            }
            ("chimera.pitch_pins", Some(Controls::Pitch(offsets, scores))) => {
                let (Some(Data::Base(base, strip)), Some(Data::Timeline(time))) =
                    (get("base"), get("timeline"))
                else {
                    return Err(mismatch());
                };
                let tempo = &time.score.clock.tempo;
                let pins = PitchIntervention::new(
                    build_offset_tracks(&time.score.clipped, offsets, tempo),
                    build_score_tracks(&time.score.clipped, scores, tempo),
                );
                single(
                    "f0_curve",
                    Data::Pitch(voice::PitchControl::new(base, pins, *strip)),
                )
            }
            ("chimera.vocal_tract_render", Some(Controls::Body(default_body))) => {
                let (Some(Data::Artic(artic)), Some(Data::Pitch(pitch))) =
                    (get("gestures"), get("f0_curve"))
                else {
                    return Err(mismatch());
                };
                let body = voice_body_param(node, *default_body)?;
                single(
                    "pcm",
                    Data::Pcm(voice::synthesize(body, artic, pitch, cancel)?),
                )
            }
            _ => Err(mismatch()),
        }
    }
}
