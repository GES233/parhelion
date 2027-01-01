//! Chimera 引擎的 DAG 节点算子实现（含 G2P Step 节点 `chimera.phonemize`）与参数 schema 校验。

use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;

use super::execution::{Identity, Registry, Stage};
use super::{DagSpec, ExtraValue, StageNodeSpec};
use crate::curve::{PitchIntervention, build_offset_tracks, build_score_tracks};
use crate::pipeline::{Controls, Data, Timeline, Timing, Value, phrase, voice};
use crate::synth::VoiceBody;

#[derive(Clone)]
pub struct Operator {
    kind: String,
    schema: super::StageNodeSpec,
    controls: Option<Controls>,
}

pub fn build_registry(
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

pub fn validate_stage_spec(schema: &StageNodeSpec, node: &StageNodeSpec) -> Result<(), String> {
    if node.inputs != schema.inputs || node.outputs != schema.outputs {
        return Err(format!("端口或参数不符合 {}", node.kind));
    }
    for (key, value) in &node.params {
        let valid = match (schema.kind.as_str(), key.as_str()) {
            ("chimera.duration_predict" | "chimera.vocal_tract_render", "voice_body") => {
                parse_voice_body(value).is_some()
            }
            ("chimera.phonemize", "mandarin_overlay") => matches!(value, ExtraValue::Text(_)),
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

    fn verified_identity_for(&self, node: &StageNodeSpec) -> Result<Identity, String> {
        if self.kind == "chimera.phonemize" {
            super::dependencies::expected_phonemize_identity(node)
        } else {
            self.verified_identity()
        }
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
                let lexicon = crate::synth::mandarin_lexicon_for_node(node)?;
                let g2p = crate::phonetics::g2p_track_with_lexicon(&score.all_notes, &lexicon);
                if !g2p.model_errors.is_empty() {
                    return Err(g2p.model_errors.join("；"));
                }
                let by_id: BTreeMap<String, chimera::phonetics::Syllable> = score
                    .all_notes
                    .iter()
                    .zip(g2p.syllables.iter())
                    .filter_map(|(note, syl)| syl.clone().map(|s| (note.id.clone(), s)))
                    .collect();
                let clipped_refs: Vec<_> = score.clipped.iter().collect();
                let mut syls = Vec::with_capacity(clipped_refs.len());
                for note in &clipped_refs {
                    let Some(s) = by_id.get(&note.id) else {
                        return Err(format!("G2P 缺少音符 {} 的音节结果", note.id));
                    };
                    syls.push(s.clone());
                }
                single(
                    "phones",
                    Data::Phones(phrase::group_resolved_phrases(&clipped_refs, &syls)),
                )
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapter::AcousticAdapter;
    use crate::adapter::chimera::ChimeraAdapter;
    use crate::pipeline::PitchEngineKind;
    use crate::pipeline::prepare_score;
    use crate::tempo::RenderTempoMap;
    use chimera::phonetics::Syllable;
    use parhelion_app::{NoteContent, NoteView};
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    fn lyric_note(id: &str, start: u64, ch: char) -> NoteView {
        let mut content = NoteContent::new(62);
        content.lyric = Some(ch.to_string());
        NoteView {
            id: id.into(),
            start_tick: start,
            end_tick: start + 480,
            content,
        }
    }

    fn job_with(notes: Vec<NoteView>, start_tick: u64) -> crate::pipeline::RenderJob {
        crate::pipeline::RenderJob {
            graph: None,
            notes,
            tpqn: 480,
            bpm: 120.0,
            tempo: RenderTempoMap::constant(480, 120.0, start_tick),
            body: VoiceBody::Female,
            pitch_engine: PitchEngineKind::Portamento,
            pitch_offsets: Vec::new(),
            score_pitches: Vec::new(),
            duration_overrides: Vec::new(),
            start_tick,
        }
    }

    fn run_g2p_stage(job: &crate::pipeline::RenderJob) -> Result<Vec<Vec<Syllable>>, String> {
        let template = ChimeraAdapter::new().dag_spec();
        let node = template
            .stages
            .iter()
            .find(|s| s.kind == "chimera.phonemize")
            .unwrap()
            .clone();
        let op = Operator {
            kind: "chimera.phonemize".into(),
            schema: node.clone(),
            controls: None,
        };
        let score = Arc::new(prepare_score(job)?);
        let mut inputs = BTreeMap::new();
        let value = Value(Arc::new(Data::Score(score)));
        inputs.insert("score", &value);
        let out = op.run(&node, &inputs, &AtomicBool::new(false))?;
        match &*out.get("phones").unwrap().0 {
            Data::Phones(phrases) => Ok(phrases.clone()),
            _ => Err("expected phones".into()),
        }
    }

    fn codes(syl: &Syllable, melisma: bool) -> Vec<String> {
        crate::phonetics::tokens_for_syllable(syl, melisma)
            .into_iter()
            .map(|t| t.code)
            .collect()
    }

    #[test]
    fn g2p_stage_uses_full_context_even_when_playback_starts_mid_word() {
        chimera::init();
        let notes = vec![
            lyric_note("n_yin", 0, '银'),
            lyric_note("n_hang", 480, '行'),
        ];
        let full_phones = run_g2p_stage(&job_with(notes.clone(), 0)).unwrap();
        let late_phones = run_g2p_stage(&job_with(notes, 480)).unwrap();
        assert_eq!(full_phones.iter().map(Vec::len).sum::<usize>(), 2);
        assert_eq!(late_phones.iter().map(Vec::len).sum::<usize>(), 1);

        let full_hang = codes(&full_phones[0][1], false);
        let late_hang = codes(&late_phones[0][0], false);
        assert_eq!(
            full_hang, late_hang,
            "clipping playback start must not change pronunciation of 行 in 银行"
        );
        let expected_hang = codes(&pinyin_syllable_test("hang2"), false);
        assert_eq!(late_hang, expected_hang);
    }

    fn pinyin_syllable_test(py: &str) -> Syllable {
        chimera::phonetics::mandarin::pinyin_syllable(py, py).unwrap()
    }

    #[test]
    fn unknown_han_char_fails_loudly_and_probe_matches_dag_stage_codes() {
        chimera::init();
        let bad_notes = vec![lyric_note("bad_ext", 0, '\u{3402}')];
        let err = run_g2p_stage(&job_with(bad_notes, 0)).unwrap_err();
        assert!(err.contains("G2P"), "unexpected error: {err}");

        let hang_notes = vec![lyric_note("yin", 0, '银'), lyric_note("hang", 480, '行')];
        let dag_phones = run_g2p_stage(&job_with(hang_notes.clone(), 0)).unwrap();
        let flat: Vec<Syllable> = dag_phones.into_iter().flatten().collect();
        let adapter = ChimeraAdapter::new();
        let graph = adapter.dag_spec().instantiate().unwrap();
        let probe = adapter.probe_track_phonemes("lead", &hang_notes, &graph);
        assert!(probe.model_errors.is_empty(), "{:?}", probe.model_errors);
        for (note, syl) in hang_notes.iter().zip(flat.iter()) {
            assert_eq!(probe.by_note.get(&note.id), Some(&codes(syl, false)));
        }
    }
}
