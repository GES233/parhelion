use super::*;
use crate::adapter::execution::{Artifact, Failure, Target, runtime::Cache};
use crate::adapter::{AcousticAdapter, AdapterRegistry, PortType, chimera::ChimeraAdapter};
use std::sync::OnceLock;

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
            for (port, output) in &entry.inner_outputs {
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
pub enum Controls {
    Body(VoiceBody),
    Engine(PitchEngineKind),
}

pub struct Timing {
    pub native: Arc<Vec<phrase::RawPhrase>>,
    pub phrases: Vec<phrase::PhraseTimeline>,
}

impl Timing {
    pub fn new(native: Arc<Vec<phrase::RawPhrase>>, phrases: Vec<phrase::PhraseTimeline>) -> Self {
        Self { native, phrases }
    }
}

pub struct Timeline {
    pub score: Arc<PreparedScore>,
    pub timing: Arc<Timing>,
    pub end: f64,
}

impl Timeline {
    pub fn new(score: Arc<PreparedScore>, timing: Arc<Timing>, end: f64) -> Self {
        Self { score, timing, end }
    }
}

pub enum Data {
    Score(Arc<PreparedScore>),
    Controls(Controls),
    Phones(Vec<Vec<Syllable>>),
    Native(Arc<Vec<phrase::RawPhrase>>),
    Timing(Arc<Timing>),
    Timeline(Timeline),
    Artic(ArticPlan),
    Base(PitchCurve, bool),
    Pitch(voice::PitchControl),
    Pcm(Vec<f32>),
}

#[derive(Clone)]
pub struct Value(pub Arc<Data>);

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
            || match (&*self.0, &*other.0) {
                (Data::Score(left), Data::Score(right)) => {
                    left.all_notes == right.all_notes
                        && left.clipped == right.clipped
                        && left.clock == right.clock
                }
                (Data::Controls(left), Data::Controls(right)) => left == right,
                _ => false,
            }
    }
}
impl Eq for Value {}

impl PreparedScore {
    pub fn notes(&self) -> Vec<&NoteView> {
        self.clipped.iter().collect()
    }
}

fn default_adapter_registry() -> &'static AdapterRegistry {
    static REGISTRY: OnceLock<AdapterRegistry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut registry = AdapterRegistry::new();
        registry
            .register(Arc::new(ChimeraAdapter::new()))
            .expect("default chimera dag is valid");
        registry
    })
}

pub fn run_pipeline(
    job: &RenderJob,
    cache: PipelineCache,
    cancel: &AtomicBool,
) -> Result<PipelineOutput, String> {
    run_pipeline_with_adapters(job, default_adapter_registry(), cache, cancel)
}

pub fn run_pipeline_with_adapters(
    job: &RenderJob,
    adapters: &AdapterRegistry,
    mut cache: PipelineCache,
    cancel: &AtomicBool,
) -> Result<PipelineOutput, String> {
    let started = Instant::now();
    let template = ChimeraAdapter::new().dag_spec();
    let graph = job
        .graph
        .as_ref()
        .map_or(&template, |instance| instance.spec());
    let registry = adapters.build_stage_registry(job)?;
    let prepared = Arc::new(prepare_score(job)?);
    let score = Value(Arc::new(Data::Score(prepared.clone())));
    let interventions =
        crate::adapter::chimera_stages::build_pin_port_interventions(job, &prepared, graph);
    let plan = graph.compile_intervened(Target::Terminal, &registry, interventions)?;
    let completed = plan.stages().map(str::to_owned).collect();
    let execution = plan.cached(&score, cancel, &mut cache.entries);
    let port_outputs = execution.port_outputs.clone();
    let inner_port_outputs = execution.inner_port_outputs.clone();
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
        port_outputs,
        inner_port_outputs,
    })
}

impl Artifact for Value {
    fn port_type(&self) -> PortType {
        match &*self.0 {
            Data::Score(_) => PortType::Score,
            Data::Controls(_) => PortType::ExtraControl("chimera.request".into()),
            Data::Phones(_) => PortType::Phonemes,
            Data::Timing(_) => PortType::DurationPlan,
            Data::Native(_) | Data::Artic(_) => PortType::AcousticFeatures,
            Data::Timeline(_) => PortType::Timeline,
            Data::Base(..) | Data::Pitch(_) => PortType::PitchCurve,
            Data::Pcm(_) => PortType::Waveform,
        }
    }
}
