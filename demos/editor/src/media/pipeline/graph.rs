use super::*;
use crate::adapter::execution::{
    Artifact, Failure, Identity, Registry, Stage, Target, runtime::Cache,
};
use crate::adapter::{AcousticAdapter, DagSpec, PortType, StageNodeSpec, chimera::ChimeraAdapter};
use std::collections::BTreeMap;

#[derive(Clone, Default)]
pub struct PipelineCache {
    entries: Cache<Value>,
    /// Only addresses visited by the last successful execution may be archived.
    completed: Vec<String>,
    completed_source: Option<crate::project::generated::Source>,
}

impl PipelineCache {
    pub fn generated(
        &self,
        source: &crate::project::generated::Source,
    ) -> Result<Vec<crate::project::generated::Candidate>, String> {
        use crate::project::generated::{Candidate, Fact};
        if !self
            .completed_source
            .as_ref()
            .is_some_and(|actual| actual.graph == source.graph && actual.input == source.input)
        {
            return Err("缓存产物与归档来源输入不一致".into());
        }
        let mut facts = Vec::new();
        for stage in &self.completed {
            let entry = self
                .entries
                .get(stage)
                .ok_or_else(|| format!("已执行阶段 {stage} 缺少归档结果"))?;
            for (port, output) in &entry.outputs {
                let fact = match &*output.0 {
                    Data::Phones(phrases) => {
                        let Some(Data::Score(score)) = entry.inputs.get("score").map(|v| &*v.0)
                        else {
                            return Err("音素归档缺少乐谱来源".into());
                        };
                        Fact::Phones {
                            note_ids: score.clipped.iter().map(|n| n.id.clone()).collect(),
                            phrases: phrases
                                .iter()
                                .map(|phrase| {
                                    phrase
                                        .iter()
                                        .map(|syllable| {
                                            tokens_for_syllable(
                                                syllable,
                                                syllable.melisma == Some(true),
                                            )
                                            .into_iter()
                                            .map(|t| t.code)
                                            .collect()
                                        })
                                        .collect()
                                })
                                .collect(),
                        }
                    }
                    Data::Base(curve, _) => Fact::BasePitch {
                        segments: curve.segments.clone(),
                        hop: curve.hop,
                    },
                    Data::Artic(artic) => Fact::Timing {
                        notes: artic.note_token_timings.clone(),
                    },
                    Data::Pcm(samples) => Fact::Audio {
                        sample_rate: SAMPLE_RATE,
                        samples: samples.iter().map(|s| s.to_bits()).collect(),
                    },
                    _ => continue,
                };
                facts.push(Candidate {
                    source: source.clone(),
                    stage: stage.clone(),
                    port: port.clone(),
                    implementation_version: entry.identity.version.clone(),
                    resources: entry.identity.resources.clone(),
                    fact,
                });
            }
        }
        Ok(facts)
    }
}

#[derive(PartialEq, Eq, Clone)]
enum Controls {
    Body(VoiceBody),
    Engine(PitchEngineKind),
    Duration(Vec<(String, u64, i64)>),
    Pitch(
        Vec<(String, Vec<CurvePoint>)>,
        Vec<(String, Vec<CurvePoint>)>,
    ),
}

struct Timing {
    native: Arc<Vec<phrase::RawPhrase>>,
    phrases: Vec<phrase::PhraseTimeline>,
}

struct Timeline {
    score: Arc<PreparedScore>,
    timing: Arc<Timing>,
    end: f64,
}

enum Data {
    Score(Arc<PreparedScore>),
    Controls(Controls),
    Phones(Vec<Vec<Syllable>>),
    Raw(Arc<Vec<phrase::RawPhrase>>),
    Native(Arc<Vec<phrase::RawPhrase>>),
    Timing(Arc<Timing>),
    Timeline(Timeline),
    Artic(ArticPlan),
    Base(PitchCurve, bool),
    Pitch(voice::PitchControl),
    Pcm(Vec<f32>),
}

#[derive(Clone)]
struct Value(Arc<Data>);

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
            || match (&*self.0, &*other.0) {
                (Data::Score(left), Data::Score(right)) => {
                    left.clipped == right.clipped && left.clock == right.clock
                }
                (Data::Controls(left), Data::Controls(right)) => left == right,
                _ => false,
            }
    }
}
impl Eq for Value {}

impl PreparedScore {
    fn notes(&self) -> Vec<&NoteView> {
        self.clipped.iter().collect()
    }
}

pub fn run_pipeline(
    job: &RenderJob,
    mut cache: PipelineCache,
    cancel: &AtomicBool,
) -> Result<PipelineOutput, String> {
    let started = Instant::now();
    let template = ChimeraAdapter::new().dag_spec();
    let graph = job
        .graph
        .as_ref()
        .map_or(&template, |instance| instance.spec());
    let registry = operators(job, &template);
    let score = Value(Arc::new(Data::Score(Arc::new(prepare_score(job)?))));
    let plan = graph.compile(Target::Terminal, &registry)?;
    let completed = plan.stages().map(str::to_owned).collect();
    let execution = plan.cached(&score, cancel, &mut cache.entries);
    let output = execution.output.map_err(|error| match error {
        Failure::Cancelled => "渲染已取消".to_owned(),
        Failure::Invalid(reason) => reason,
    })?;
    let Data::Pcm(samples) = &*output.0 else {
        return Err("终端未返回音频".into());
    };
    cache.completed = completed;
    cache.completed_source = Some(crate::project::generated::Source::capture("", job));
    let duration_sec = samples.len() as f64 / FS;
    let artic_status =
        if graph.stages.iter().any(|stage| {
            stage.kind == "chimera.artic_plan" && execution.invoked.contains(&stage.id)
        }) {
            "发音规划"
        } else {
            "发音缓存命中"
        };
    let summary = format!(
        "试听 {duration_sec:.1}s · {artic_status} · DAG 执行 {} 阶段 {:.0}ms · 生效手调 {} 项",
        execution.invoked.len(),
        started.elapsed().as_secs_f64() * 1000.0,
        job.effective_human_count()
    );
    Ok(PipelineOutput {
        #[cfg(test)]
        invoked: execution.invoked,
        samples: samples.clone(),
        summary,
        cache,
        duration_sec,
    })
}

impl Artifact for Value {
    fn port_type(&self) -> PortType {
        match &*self.0 {
            Data::Score(_) => PortType::Score,
            Data::Controls(_) => PortType::ExtraControl("chimera.request".into()),
            Data::Phones(_) => PortType::Phonemes,
            Data::Raw(_) | Data::Timing(_) => PortType::DurationPlan,
            Data::Native(_) | Data::Artic(_) => PortType::AcousticFeatures,
            Data::Timeline(_) => PortType::Timeline,
            Data::Base(..) | Data::Pitch(_) => PortType::PitchCurve,
            Data::Pcm(_) => PortType::Waveform,
        }
    }
}

struct Operator {
    schema: StageNodeSpec,
    controls: Option<Controls>,
}

fn operators(job: &RenderJob, template: &DagSpec) -> Registry<Value> {
    let mut registry = Registry::new();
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
                ("chimera.stepped", PitchEngineKind::SteppedAutoTune),
                ("chimera.default", PitchEngineKind::ChimeraDefault),
                ("chimera.portamento", PitchEngineKind::Portamento),
            ] {
                registry.insert(
                    kind.into(),
                    Box::new(Operator {
                        schema: schema.clone(),
                        controls: Some(Controls::Engine(engine)),
                    }),
                );
            }
        }
        registry.insert(
            schema.kind.clone(),
            Box::new(Operator {
                schema: schema.clone(),
                controls,
            }),
        );
    }
    registry
}

impl Stage<Value> for Operator {
    fn context(&self) -> Option<Value> {
        self.controls
            .clone()
            .map(|controls| Value(Arc::new(Data::Controls(controls))))
    }

    fn identity(&self) -> Identity {
        self.verified_identity()
            .expect("identity verified before execution")
    }

    fn verified_identity(&self) -> Result<Identity, String> {
        crate::adapter::dependencies::installed(&self.schema.kind)
    }

    fn validate(&self, node: &StageNodeSpec) -> Result<(), String> {
        if node.inputs != self.schema.inputs
            || node.outputs != self.schema.outputs
            || !node.params.is_empty()
        {
            return Err(format!("端口或参数不符合 {}", node.kind));
        }
        Ok(())
    }

    fn run(
        &self,
        node: &StageNodeSpec,
        inputs: &BTreeMap<&str, &Value>,
        cancel: &AtomicBool,
    ) -> Result<BTreeMap<String, Value>, String> {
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
            ("chimera.duration_predict", Some(Controls::Body(body))) => {
                let (Some(Data::Score(score)), Some(Data::Phones(phones))) =
                    (get("score"), get("phones"))
                else {
                    return Err(mismatch());
                };
                let raw = Arc::new(phrase::predict(
                    &score.notes(),
                    phones,
                    score.clock.tpqn,
                    score.clock.bpm(),
                    *body,
                    score.clock.start_tick,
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
                    Data::Timing(Arc::new(Timing {
                        native: raw.clone(),
                        phrases: phrase::intervene(raw, pins),
                    })),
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
                    Data::Timeline(Timeline {
                        score: score.clone(),
                        timing: timing.clone(),
                        end,
                    }),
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
                        time.score.clock.start_tick,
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
                let clock = &time.score.clock;
                let pins = PitchIntervention::new(
                    build_offset_tracks(
                        &time.score.clipped,
                        offsets,
                        clock.tpqn,
                        clock.bpm(),
                        clock.start_tick,
                    ),
                    build_score_tracks(
                        &time.score.clipped,
                        scores,
                        clock.tpqn,
                        clock.bpm(),
                        clock.start_tick,
                    ),
                );
                single(
                    "f0_curve",
                    Data::Pitch(voice::PitchControl::new(base, pins, *strip)),
                )
            }
            ("chimera.vocal_tract_render", Some(Controls::Body(body))) => {
                let (Some(Data::Artic(artic)), Some(Data::Pitch(pitch))) =
                    (get("gestures"), get("f0_curve"))
                else {
                    return Err(mismatch());
                };
                single(
                    "pcm",
                    Data::Pcm(voice::synthesize(*body, artic, pitch, cancel)?),
                )
            }
            _ => Err(mismatch()),
        }
    }
}
