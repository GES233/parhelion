//! Explicit, durable generated facts. Separate from execution caches and pin evidence.
use crate::{
    adapter::{AcousticAdapter, DagSpec, chimera::ChimeraAdapter},
    pipeline::{RenderJob, TokenTiming},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub history_pin: Option<u64>,
    pub track_id: String,
    pub graph_ref: Option<(u64, u64)>,
    pub graph: DagSpec,
    /// Exact request consumed by this execution, including admitted interventions.
    pub input: serde_json::Value,
}

impl Source {
    pub fn capture(track_id: &str, job: &RenderJob) -> Self {
        let notes = job.notes.iter().map(|note| serde_json::json!({
            "id": note.id, "start_tick": note.start_tick, "end_tick": note.end_tick,
            "pitch": crate::pitch_support::pitch_json(&note.content.pitch), "lyric": note.content.lyric,
            "explicit_phonemes": note.content.explicit_phonemes, "melisma_flag": note.content.melisma_flag,
        })).collect::<Vec<_>>();
        let curves = |values: &[(String, Vec<parhelion_app::CurvePoint>)]| {
            values
                .iter()
                .map(|(id, points)| {
                    (
                        id,
                        points
                            .iter()
                            .map(|p| (p.tick, crate::pitch_support::pitch_value_json(&p.value)))
                            .collect::<Vec<_>>(),
                    )
                })
                .map(|(id, points)| serde_json::json!([id, points]))
                .collect::<Vec<_>>()
        };
        Self {
            history_pin: None,
            track_id: track_id.into(),
            graph_ref: None,
            graph: job
                .graph
                .as_ref()
                .map_or_else(|| ChimeraAdapter::new().dag_spec(), |g| g.spec().clone()),
            input: serde_json::json!({
                "notes": notes, "tpqn": job.tpqn, "bpm_bits": job.bpm.to_bits(),
                "tempo_map": job.tempo.identity(),
                "body": job.body, "pitch_engine": job.pitch_engine,
                "pitch_offsets": curves(&job.pitch_offsets), "score_pitches": curves(&job.score_pitches),
                "duration_overrides": job.duration_overrides, "start_tick": job.start_tick,
            }),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum Fact {
    /// Phrase / syllable / token order, from the executed phonemizer output.
    Phones {
        note_ids: Vec<String>,
        phrases: Vec<Vec<Vec<String>>>,
    },
    /// None explicitly means native gesture F0; no sampled curve was produced.
    BasePitch {
        segments: Option<Vec<Vec<(f64, f64)>>>,
        hop: f64,
    },
    Timing {
        notes: Vec<(String, Vec<TokenTiming>)>,
    },
    /// Bit-preserving mono PCM; sample rate belongs to the artifact.
    Audio { sample_rate: u32, samples: Vec<u32> },
}

impl Fact {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Phones { .. } => "音素",
            Self::BasePitch { .. } => "基底音高",
            Self::Timing { .. } => "音素时间表",
            Self::Audio { .. } => "单轨音频",
        }
    }
    pub fn validate(&self) -> Result<(), String> {
        let valid = match self {
            Self::Phones { note_ids, phrases } => {
                note_ids.len() == phrases.iter().map(Vec::len).sum::<usize>()
            }
            Self::BasePitch { segments, hop } => {
                hop.is_finite()
                    && *hop > 0.0
                    && segments.as_ref().is_none_or(|segments| {
                        segments.iter().all(|points| {
                            points
                                .iter()
                                .all(|(t, hz)| t.is_finite() && hz.is_finite() && *hz > 0.0)
                                && points.windows(2).all(|p| p[0].0 <= p[1].0)
                        })
                    })
            }
            Self::Timing { notes } => notes.iter().all(|(_, ts)| {
                ts.iter().all(|t| {
                    t.t0_tick.is_finite() && t.t1_tick.is_finite() && t.t0_tick <= t.t1_tick
                })
            }),
            Self::Audio {
                sample_rate,
                samples,
            } => {
                *sample_rate == crate::synth::SAMPLE_RATE
                    && samples
                        .iter()
                        .all(|sample| f32::from_bits(*sample).is_finite())
            }
        };
        if valid {
            Ok(())
        } else {
            Err("归档产物包含无效数值或时间范围".into())
        }
    }
    pub fn stereo_samples(&self) -> Option<Vec<f32>> {
        match self {
            Self::Audio { samples, .. } => Some(
                samples
                    .iter()
                    .flat_map(|bits| [f32::from_bits(*bits); 2])
                    .collect(),
            ),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Candidate {
    pub source: Source,
    pub stage: String,
    pub port: String,
    pub implementation_version: String,
    pub resources: BTreeMap<String, String>,
    pub fact: Fact,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub source: Source,
    pub stage: String,
    pub port: String,
    pub implementation_version: String,
    pub resources: BTreeMap<String, String>,
    pub blob: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct GeneratedArchive {
    records: BTreeMap<String, Record>,
    blobs: BTreeMap<String, Fact>,
}

fn digest<T: Serialize>(domain: &str, value: &T) -> Result<String, String> {
    // Canonical object ordering and bit-preserving PCM, independent of map insertion order.
    let value = serde_json::to_value(value).map_err(|e| e.to_string())?;
    let bytes = serde_json::to_vec(&value).map_err(|e| e.to_string())?;
    Ok(parhelion_host::tagged_sha256(domain, &bytes))
}

impl GeneratedArchive {
    pub fn entries(&self) -> impl Iterator<Item = (&str, &Record, &Fact)> {
        self.records.iter().filter_map(|(id, record)| {
            self.blobs
                .get(&record.blob)
                .map(|fact| (id.as_str(), record, fact))
        })
    }
    pub fn retain(&mut self, selected: &[Candidate]) -> Result<bool, String> {
        let mut next = self.clone();
        for candidate in selected {
            candidate.fact.validate()?;
            let blob = digest("studio.generated.fact.v1", &candidate.fact)?;
            let record = Record {
                source: candidate.source.clone(),
                stage: candidate.stage.clone(),
                port: candidate.port.clone(),
                implementation_version: candidate.implementation_version.clone(),
                resources: candidate.resources.clone(),
                blob: blob.clone(),
            };
            let id = digest("studio.generated.record.v1", &record)?;
            next.blobs.insert(blob, candidate.fact.clone());
            next.records.insert(id, record);
        }
        next.validate()?;
        let changed = &next != self;
        *self = next;
        Ok(changed)
    }
    /// Only an explicit archive deletion collects unreferenced durable blobs.
    pub fn remove(&mut self, id: &str) -> bool {
        let removed = self.records.remove(id).is_some();
        self.blobs
            .retain(|hash, _| self.records.values().any(|r| &r.blob == hash));
        removed
    }
    pub fn validate(&self) -> Result<(), String> {
        for (hash, fact) in &self.blobs {
            fact.validate()?;
            if digest("studio.generated.fact.v1", fact)? != *hash {
                return Err("归档产物摘要不匹配".into());
            }
        }
        for (id, record) in &self.records {
            record.source.graph.validate()?;
            if record.source.track_id.is_empty()
                || record.implementation_version.is_empty()
                || !record.source.input.is_object()
                || !record.source.graph.stages.iter().any(|n| {
                    n.id == record.stage && n.outputs.iter().any(|p| p.name == record.port)
                })
            {
                return Err("归档来源或输出端口无效".into());
            }
            let fact = self.blobs.get(&record.blob).ok_or("归档缺少产物")?;
            let expected = match fact {
                Fact::Phones { .. } => crate::adapter::PortType::Phonemes,
                Fact::BasePitch { .. } => crate::adapter::PortType::PitchCurve,
                Fact::Timing { .. } => crate::adapter::PortType::AcousticFeatures,
                Fact::Audio { .. } => crate::adapter::PortType::Waveform,
            };
            if !record.source.graph.stages.iter().any(|n| {
                n.id == record.stage
                    && n.outputs
                        .iter()
                        .any(|p| p.name == record.port && p.port_type == expected)
            }) {
                return Err("归档产物类型与来源端口不一致".into());
            }
            if digest("studio.generated.record.v1", record)? != *id {
                return Err("归档来源摘要不匹配".into());
            }
        }
        if self
            .blobs
            .keys()
            .any(|hash| !self.records.values().any(|r| &r.blob == hash))
        {
            return Err("归档含无来源产物".into());
        }
        Ok(())
    }
}

pub fn test_candidate() -> Candidate {
    let graph = ChimeraAdapter::new().dag_spec();
    Candidate {
        source: Source {
            history_pin: Some(1),
            track_id: "lead".into(),
            graph_ref: Some((7, 0)),
            graph: graph.clone(),
            input: serde_json::json!({"notes": [], "start_tick": 0}),
        },
        stage: graph.terminal_stage.clone(),
        port: graph.terminal_port.clone(),
        implementation_version: "unavailable-provider.v1".into(),
        resources: BTreeMap::from([("voice".into(), "removed-voice-digest".into())]),
        fact: Fact::Audio {
            sample_rate: crate::synth::SAMPLE_RATE,
            samples: vec![0.0_f32.to_bits(), (-0.0_f32).to_bits(), 0.25_f32.to_bits()],
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selective_retention_deduplicates_content_but_preserves_branch_sources() {
        let first = test_candidate();
        let mut second = first.clone();
        second.source.history_pin = Some(2);
        second.source.graph_ref = Some((7, 1));
        second.source.input["start_tick"] = 480.into();
        let mut archive = GeneratedArchive::default();
        assert!(archive.retain(std::slice::from_ref(&first)).unwrap());
        assert!(!archive.retain(&[first]).unwrap());
        assert!(archive.retain(&[second]).unwrap());
        assert_eq!(archive.records.len(), 2);
        assert_eq!(archive.blobs.len(), 1);
        let text = serde_json::to_string(&archive).unwrap();
        let mut restored: GeneratedArchive = serde_json::from_str(&text).unwrap();
        restored.validate().unwrap();
        assert_eq!(restored, archive);
        let id = restored.records.keys().next().unwrap().clone();
        assert!(restored.remove(&id));
        assert_eq!(restored.blobs.len(), 1);
        let id = restored.records.keys().next().unwrap().clone();
        restored.remove(&id);
        assert!(restored.blobs.is_empty());
    }

    #[test]
    fn invalid_batch_and_damaged_archive_fail_without_partial_retention() {
        let good = test_candidate();
        let mut bad = good.clone();
        bad.fact = Fact::Audio {
            sample_rate: 48_000,
            samples: vec![f32::NAN.to_bits()],
        };
        let mut archive = GeneratedArchive::default();
        assert!(archive.retain(&[good.clone(), bad]).is_err());
        assert_eq!(archive, GeneratedArchive::default());
        archive.retain(&[good]).unwrap();
        let mut corrupt = archive.clone();
        corrupt.blobs.clear();
        assert!(corrupt.validate().is_err());
        let mut corrupt = archive.clone();
        corrupt
            .records
            .values_mut()
            .next()
            .unwrap()
            .source
            .history_pin = Some(99);
        assert!(corrupt.validate().is_err());
        let mut corrupt = archive.clone();
        let Fact::Audio { samples, .. } = corrupt.blobs.values_mut().next().unwrap() else {
            panic!()
        };
        samples[0] = 0.5_f32.to_bits();
        assert!(corrupt.validate().is_err());
        assert!(serde_json::from_str::<Fact>(r#"{"kind":"FutureFact"}"#).is_err());
    }

    #[test]
    fn project_archive_roundtrips_without_providers_or_cache() {
        use parhelion_app::{PinHost, SvsSession};
        let unavailable = PinHost {
            digest: &|_| panic!("archive must not probe"),
            voicebank_digest: None,
            phonology_digest: None,
            phonemes: std::sync::Arc::new(|_: &str, _: &[parhelion_app::NoteView]| {
                panic!("archive must not phonemize")
            }),
            seam_schema_for: None,
            source_phonology: None,
            source_phonemes: None,
            mint_id: &|_, _| panic!("archive must not mint"),
        };
        let mut archive = GeneratedArchive::default();
        archive.retain(&[test_candidate()]).unwrap();
        let session = SvsSession::new("offline", "lead", 480).unwrap();
        let text = crate::project::encode_project_with_generated(
            &session,
            &BTreeMap::new(),
            &archive,
            crate::synth::VoiceBody::Male,
            crate::pipeline::PitchEngineKind::Portamento,
            &unavailable,
        )
        .unwrap();
        let loaded = crate::project::decode_project(&text, &unavailable).unwrap();
        assert_eq!(loaded.session, session);
        assert_eq!(loaded.generated, archive);
        let mut player = crate::synth::AudioPlayer::offline_only();
        let (_, _, fact) = loaded.generated.entries().next().unwrap();
        player.play_archived(fact, 0).unwrap();
        assert!(player.has_rendered_audio());
        assert!(player.generated().is_empty());
        player.clear_project();
        assert!(!player.has_rendered_audio());
        assert_eq!(loaded.generated, archive);
        let mut v4: serde_json::Value = serde_json::from_str(&text).unwrap();
        v4["version"] = 4.into();
        v4.as_object_mut().unwrap().remove("generated");
        assert!(crate::project::decode_project(&v4.to_string(), &unavailable).is_err());
    }

    #[test]
    fn source_fingerprint_distinguishes_exact_pitches_and_curve_domains() {
        use num_bigint::BigInt;
        use parhelion::{pin_lifecycle::PitchValue, pitch::Pitch, temporal::coord::of_fraction};
        use parhelion_app::{CurvePoint, NoteContent};

        let mut job = RenderJob {
            graph: None,
            notes: vec![parhelion_app::NoteView {
                id: "n".into(),
                start_tick: 0,
                end_tick: 480,
                content: NoteContent {
                    pitch: Pitch::Midi(of_fraction(BigInt::from(121), BigInt::from(2)).unwrap()),
                    lyric: None,
                    explicit_phonemes: None,
                    melisma_flag: false,
                },
            }],
            tpqn: 480,
            bpm: 120.0,
            tempo: crate::RenderTempoMap::constant(480, 120.0, 0),
            body: crate::synth::VoiceBody::Male,
            pitch_engine: crate::pipeline::PitchEngineKind::Portamento,
            pitch_offsets: vec![(
                "n".into(),
                vec![CurvePoint {
                    tick: 10,
                    value: PitchValue::Offset(
                        of_fraction(BigInt::from(1), BigInt::from(3)).unwrap(),
                    ),
                }],
            )],
            score_pitches: vec![],
            duration_overrides: vec![],
            start_tick: 0,
            port_deliveries: None,
        };
        let fractional = Source::capture("lead", &job);
        job.notes[0].content.pitch = Pitch::from(61);
        let rounded = Source::capture("lead", &job);
        assert_ne!(
            fractional.input, rounded.input,
            "fractional MIDI pitch must not collide with its rounded integer key"
        );

        job.notes[0].content.pitch =
            Pitch::Ratio(of_fraction(BigInt::from(3), BigInt::from(2)).unwrap());
        assert_ne!(fractional.input, Source::capture("lead", &job).input);

        job.score_pitches = vec![(
            "n".into(),
            vec![CurvePoint {
                tick: 10,
                value: PitchValue::Absolute(Pitch::from(60)),
            }],
        )];
        let with_score = Source::capture("lead", &job);
        job.pitch_offsets[0].1[0].value =
            PitchValue::Offset(of_fraction(BigInt::from(2), BigInt::from(3)).unwrap());
        assert_ne!(
            with_score.input,
            Source::capture("lead", &job).input,
            "exact curve offsets and channel domains must stay distinct"
        );
    }
}
