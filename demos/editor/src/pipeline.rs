use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use chimera::control::score::Gesture;
use chimera::math::{js_max, js_round};
use chimera::phonetics::Syllable;
use chimera::phonetics::english::EnglishG2P;
use chimera::phonetics::mandarin::MandarinLexicon;
use chimera::phonetics::sing::{SongOptions, SungNote, midi_to_hz, plan_song};
use chimera::phonetics::syllables::{Lang, lyrics_in};
use chimera::voice::human_voice::{HumanVoice, SourcePatch};
use parhelion_app::NoteView;
use serde::{Deserialize, Serialize};

use crate::synth::{SAMPLE_RATE, VoiceBody, load_mandarin_lexicon};

const FS: f64 = SAMPLE_RATE as f64;
pub const LEAD_IN_SEC: f64 = 0.15;

/// 引擎无关的音符时间轴输入（Stage 0 Artifact）。
#[derive(Clone, Debug)]
pub struct TimelineNote {
    pub start_sec: f64,
    pub midi: f64,
}

/// Stage 1 + 2A 的缓存产物：发音器官与门控手势。
#[derive(Clone)]
pub struct ArticPlan {
    pub gestures: Vec<Gesture>,
    pub end_sec: f64,
    pub first_midi: f64,
}

/// Stage 2B 的引擎无关产物：统一 F0 曲线。
/// `None` 表示沿用声道引擎自身的默认基频规划；`Some(points)` 为 `(time_sec, f0_hz)` 采样点。
#[derive(Clone, Debug)]
pub struct PitchCurve {
    pub points: Option<Vec<(f64, f64)>>,
}

impl PitchCurve {
    pub fn sample_at(&self, t: f64) -> Option<f64> {
        let pts = self.points.as_ref()?;
        if pts.is_empty() {
            return None;
        }
        if t <= pts[0].0 {
            return Some(pts[0].1);
        }
        let last = pts[pts.len() - 1];
        if t >= last.0 {
            return Some(last.1);
        }
        let idx = pts.partition_point(|&(pt, _)| pt < t);
        let (t0, f0) = pts[idx - 1];
        let (t1, f1) = pts[idx];
        let frac = ((t - t0) / (t1 - t0).max(1e-9)).clamp(0.0, 1.0);
        Some(f0 + (f1 - f0) * frac)
    }
}

/// 可在运行时动态替换的 Pitch Stage 契约。
pub trait PitchStage: Send + Sync {
    fn label(&self) -> &'static str;
    fn run(&self, notes: &[TimelineNote], end_sec: f64) -> Result<PitchCurve, String>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum PitchEngineKind {
    ChimeraDefault,
    Portamento,
    SteppedAutoTune,
}

impl PitchEngineKind {
    pub const ALL: [Self; 3] = [
        Self::ChimeraDefault,
        Self::Portamento,
        Self::SteppedAutoTune,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::ChimeraDefault => "Chimera 原生 Pitch",
            Self::Portamento => "滑音 + 颤音 Pitch",
            Self::SteppedAutoTune => "阶梯电音 Pitch",
        }
    }

    pub fn build(self) -> Arc<dyn PitchStage> {
        match self {
            Self::ChimeraDefault => Arc::new(ChimeraDefaultPitch),
            Self::Portamento => Arc::new(PortamentoPitch),
            Self::SteppedAutoTune => Arc::new(SteppedAutoTunePitch),
        }
    }
}

struct ChimeraDefaultPitch;

impl PitchStage for ChimeraDefaultPitch {
    fn label(&self) -> &'static str {
        "Chimera 原生"
    }

    fn run(&self, _notes: &[TimelineNote], _end_sec: f64) -> Result<PitchCurve, String> {
        Ok(PitchCurve { points: None })
    }
}

struct PortamentoPitch;

impl PitchStage for PortamentoPitch {
    fn label(&self) -> &'static str {
        "滑音+颤音"
    }

    fn run(&self, notes: &[TimelineNote], end_sec: f64) -> Result<PitchCurve, String> {
        if notes.is_empty() {
            return Ok(PitchCurve { points: None });
        }
        let hop = 0.005; // 200 Hz F0 曲线
        let total_steps = ((end_sec + 0.4) / hop).ceil() as usize;
        let mut points = Vec::with_capacity(total_steps + 1);
        for step in 0..=total_steps {
            let t = step as f64 * hop;
            let (midi, age) = sample_portamento_midi(notes, t);
            // 音符持续 0.15s 后渐入 5.5Hz 柔和颤音（±28 cents）
            let vib_depth = ((age - 0.15) / 0.25).clamp(0.0, 1.0) * 0.28;
            let vib = vib_depth * (2.0 * std::f64::consts::PI * 5.5 * t).sin();
            points.push((t, midi_to_hz(midi + vib)));
        }
        Ok(PitchCurve {
            points: Some(points),
        })
    }
}

struct SteppedAutoTunePitch;

impl PitchStage for SteppedAutoTunePitch {
    fn label(&self) -> &'static str {
        "阶梯电音"
    }

    fn run(&self, notes: &[TimelineNote], end_sec: f64) -> Result<PitchCurve, String> {
        if notes.is_empty() {
            return Ok(PitchCurve { points: None });
        }
        let hop = 0.005;
        let total_steps = ((end_sec + 0.4) / hop).ceil() as usize;
        let mut points = Vec::with_capacity(total_steps + 1);
        for step in 0..=total_steps {
            let t = step as f64 * hop;
            let midi = notes
                .iter()
                .rev()
                .find(|n| t >= n.start_sec)
                .map_or(notes[0].midi, |n| n.midi);
            points.push((t, midi_to_hz(midi)));
        }
        Ok(PitchCurve {
            points: Some(points),
        })
    }
}

fn sample_portamento_midi(notes: &[TimelineNote], t: f64) -> (f64, f64) {
    let idx = notes.partition_point(|n| n.start_sec <= t);
    if idx == 0 {
        return (notes[0].midi, 0.0);
    }
    let cur = &notes[idx - 1];
    let age = (t - cur.start_sec).max(0.0);
    let glide = 0.09; // 90ms 滑音过渡
    if idx >= 2 && age < glide {
        let prev = &notes[idx - 2];
        let x = age / glide;
        let smooth = x * x * (3.0 - 2.0 * x);
        return (prev.midi + (cur.midi - prev.midi) * smooth, age);
    }
    (cur.midi, age)
}

/// 跨次渲染保留的上游 Stage 缓存。
#[derive(Default)]
pub struct PipelineCache {
    artic_key: Option<u64>,
    artic_plan: Option<ArticPlan>,
}

pub struct PipelineOutput {
    pub samples: Vec<f32>,
    pub summary: String,
    pub cache: PipelineCache,
}

fn compute_artic_key(notes: &[NoteView], tpqn: u64, bpm: f64, body: VoiceBody) -> u64 {
    let mut hasher = DefaultHasher::new();
    tpqn.hash(&mut hasher);
    bpm.to_bits().hash(&mut hasher);
    (body as u8).hash(&mut hasher);
    for note in notes {
        note.start_tick.hash(&mut hasher);
        note.end_tick.hash(&mut hasher);
        note.content.pitch.hash(&mut hasher);
        note.content.lyric.hash(&mut hasher);
    }
    hasher.finish()
}

fn note_syllable(lyric: Option<&str>, g2p: &EnglishG2P, zh: &MandarinLexicon) -> Syllable {
    let raw = lyric.map(str::trim).filter(|s| !s.is_empty());
    let Some(text) = raw else {
        return lyrics_in("a", g2p, zh, Lang::En)
            .into_iter()
            .next()
            .expect("built-in vowel syllable");
    };
    let syllables = lyrics_in(text, g2p, zh, Lang::En);
    if let Some(first) = syllables.into_iter().next() {
        return first;
    }
    lyrics_in("a", g2p, zh, Lang::En)
        .into_iter()
        .next()
        .expect("built-in vowel syllable")
}

fn plan_articulation(
    sorted: &[&NoteView],
    tpqn: u64,
    bpm: f64,
    body: VoiceBody,
) -> Result<ArticPlan, String> {
    chimera::init();
    let g2p = EnglishG2P::new();
    let zh = load_mandarin_lexicon();
    let beat_sec = 60.0 / bpm;

    let mut gestures = Vec::new();
    let mut phrase: Vec<SungNote> = Vec::new();
    let mut phrase_start_tick: u64 = 0;
    let mut prev_end_tick: Option<u64> = None;
    let mut end_sec = 0.0f64;

    let flush = |phrase: &mut Vec<SungNote>,
                 start_tick: u64,
                 gestures: &mut Vec<Gesture>,
                 end_sec: &mut f64| {
        if phrase.is_empty() {
            return;
        }
        let t0 = LEAD_IN_SEC + (start_tick as f64 / tpqn as f64) * beat_sec;
        let plan = plan_song(
            phrase,
            &SongOptions {
                body: body.chimera_name().into(),
                bpm,
                t0,
                vibrato: 35.0,
            },
        );
        gestures.extend(plan.gestures);
        *end_sec = js_max(*end_sec, plan.end);
        phrase.clear();
    };

    for note in sorted {
        if note.end_tick <= note.start_tick {
            continue;
        }
        if let Some(prev_end) = prev_end_tick
            && note.start_tick > prev_end
        {
            flush(&mut phrase, phrase_start_tick, &mut gestures, &mut end_sec);
        }
        if phrase.is_empty() {
            phrase_start_tick = note.start_tick;
        }
        let beats = (note.end_tick - note.start_tick) as f64 / tpqn as f64;
        let syl = note_syllable(note.content.lyric.as_deref(), &g2p, &zh);
        phrase.push(SungNote {
            midi: note.content.pitch as f64,
            beats,
            syl,
        });
        prev_end_tick = Some(note.end_tick);
    }
    flush(&mut phrase, phrase_start_tick, &mut gestures, &mut end_sec);

    if end_sec <= 0.0 {
        return Err("没有有效时长的音符".into());
    }

    Ok(ArticPlan {
        gestures,
        end_sec,
        first_midi: sorted[0].content.pitch as f64,
    })
}

/// 执行动态管线：`[ArticStage (带缓存)] + [可替换 PitchStage] -> [Chimera VoiceStage]`。
pub fn run_pipeline(
    notes: &[NoteView],
    tpqn: u64,
    bpm: f64,
    body: VoiceBody,
    pitch_stage: &dyn PitchStage,
    mut cache: PipelineCache,
    cancel: &AtomicBool,
) -> Result<PipelineOutput, String> {
    if notes.is_empty() {
        return Err("没有可渲染的音符".into());
    }
    if tpqn == 0 || !bpm.is_finite() || bpm <= 0.0 {
        return Err("无效的 TPQN 或试听 BPM".into());
    }

    let mut sorted: Vec<&NoteView> = notes.iter().collect();
    sorted.sort_by_key(|n| (n.start_tick, n.end_tick));

    let beat_sec = 60.0 / bpm;
    let timeline_notes: Vec<TimelineNote> = sorted
        .iter()
        .filter(|n| n.end_tick > n.start_tick)
        .map(|n| TimelineNote {
            start_sec: LEAD_IN_SEC + (n.start_tick as f64 / tpqn as f64) * beat_sec,
            midi: n.content.pitch as f64,
        })
        .collect();

    // Stage 1 + 2A：发音规划（带局部缓存）
    let artic_key = compute_artic_key(notes, tpqn, bpm, body);
    let (artic, artic_status) = if cache.artic_key == Some(artic_key)
        && let Some(cached) = cache.artic_plan.clone()
    {
        (cached, "Artic 缓存命中".to_string())
    } else {
        let t_artic = Instant::now();
        let plan = plan_articulation(&sorted, tpqn, bpm, body)?;
        let ms = t_artic.elapsed().as_secs_f64() * 1000.0;
        cache.artic_key = Some(artic_key);
        cache.artic_plan = Some(plan.clone());
        (plan, format!("Artic {ms:.0}ms"))
    };

    if cancel.load(Ordering::Relaxed) {
        return Err("渲染已取消".into());
    }

    // Stage 2B：可动态替换的 Pitch Stage
    let t_pitch = Instant::now();
    let pitch_curve = pitch_stage.run(&timeline_notes, artic.end_sec)?;
    let pitch_ms = t_pitch.elapsed().as_secs_f64() * 1000.0;

    if cancel.load(Ordering::Relaxed) {
        return Err("渲染已取消".into());
    }

    // Stage 3：Chimera 物理声道合成
    let t_voice = Instant::now();
    let mut voice = HumanVoice::new(FS, body.human_body(), 2);
    voice.set_source(&SourcePatch {
        f0: Some(midi_to_hz(artic.first_midi)),
        voiced: Some(true),
        pressure: Some(9.0),
        tension: Some(0.55),
        ..Default::default()
    });
    voice.schedule(&artic.gestures);

    let total_samples = js_round(FS * (artic.end_sec + 0.4)) as usize;
    let mut out = vec![0.0f32; total_samples];
    for block in out.chunks_mut(128) {
        if cancel.load(Ordering::Relaxed) {
            return Err("渲染已取消".into());
        }
        if let Some(f0) = pitch_curve.sample_at(voice.clock) {
            voice.set_source(&SourcePatch::f0(f0));
        }
        voice.render(block);
    }
    let voice_ms = t_voice.elapsed().as_secs_f64() * 1000.0;
    let duration = out.len() as f64 / FS;

    let summary = format!(
        "播放中 {duration:.1}s · {artic_status} · Pitch[{}] {pitch_ms:.1}ms · Voice {voice_ms:.0}ms",
        pitch_stage.label(),
    );

    Ok(PipelineOutput {
        samples: out,
        summary,
        cache,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use parhelion_app::NoteContent;

    fn sample_notes() -> Vec<NoteView> {
        ["风", "吹", "过", "窗", "边", "的", "云"]
            .into_iter()
            .enumerate()
            .map(|(i, lyric)| NoteView {
                id: format!("n{i}"),
                start_tick: i as u64 * 480,
                end_tick: (i as u64 + 1) * 480,
                content: NoteContent {
                    pitch: 60 + (i as i64 % 5),
                    lyric: Some(lyric.into()),
                    explicit_phonemes: None,
                    melisma_flag: false,
                },
            })
            .collect()
    }

    #[test]
    fn switching_pitch_stage_reuses_artic_cache_and_changes_audio() {
        let zh = load_mandarin_lexicon();
        assert!(zh.is_loaded(), "built-in mandarin lexicon must load");
        let feng = note_syllable(Some("风"), &EnglishG2P::new(), &zh);
        assert_eq!(feng.onset.first().map(|s| s.ipa.as_str()), Some("f"));

        let notes = sample_notes();
        let cancel = AtomicBool::new(false);

        let default_stage = PitchEngineKind::ChimeraDefault.build();
        let first = run_pipeline(
            &notes,
            480,
            120.0,
            VoiceBody::Female,
            default_stage.as_ref(),
            PipelineCache::default(),
            &cancel,
        )
        .expect("first render succeeds");
        assert!(!first.summary.contains("缓存命中"));
        assert!(first.samples.iter().all(|s| s.is_finite()));

        // 只切换 Pitch Stage，上游 Artic 应命中缓存
        let stepped_stage = PitchEngineKind::SteppedAutoTune.build();
        let second = run_pipeline(
            &notes,
            480,
            120.0,
            VoiceBody::Female,
            stepped_stage.as_ref(),
            first.cache,
            &cancel,
        )
        .expect("second render succeeds");
        assert!(second.summary.contains("Artic 缓存命中"));
        assert!(second.samples.iter().all(|s| s.is_finite()));
        assert_ne!(first.samples, second.samples);
    }
}
