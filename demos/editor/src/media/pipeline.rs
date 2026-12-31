use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use chimera::control::score::{ControlKey, Gesture};
use chimera::math::{js_max, js_round};
use chimera::phonetics::Syllable;
use chimera::phonetics::planner::{expand, held_vowel, offglide, onglide};
use chimera::phonetics::sing::{SongOptions, SungNote, midi_to_hz, plan_song};
use chimera::voice::human_voice::{HumanVoice, SourcePatch};
use parhelion_app::{CurvePoint, NoteView};
use serde::{Deserialize, Serialize};

use crate::curve::{PitchIntervention, build_offset_tracks, build_score_tracks};
mod phrase;
mod voice;
use crate::phonetics::{SegmentRole, syllable_for_note, tokens_for_syllable};
use crate::synth::{SAMPLE_RATE, VoiceBody};
use phrase::plan_articulation_parts;
mod graph;
pub use graph::{PipelineCache, run_pipeline};

const FS: f64 = SAMPLE_RATE as f64;
pub const LEAD_IN_SEC: f64 = 0.15;
const CURVE_HOP_SEC: f64 = 0.004;

/// 引擎无关的音符时间轴输入（相对本次试听的播放起点）。
#[derive(Clone, Debug)]
pub struct TimelineNote {
    pub start_sec: f64,
    pub end_sec: f64,
    pub midi: f64,
}

#[derive(Clone)]
pub struct ArticPlan {
    pub gestures: Vec<Gesture>,
    pub end_sec: f64,
    pub first_midi: f64,
    /// 每个音符按其音素 token 顺序（`[onset..., nucleus, coda...]`，melisma 仅韵母）的实测规划时长（秒）。
    pub note_token_durations: Vec<(String, Vec<f64>)>,
    pub note_token_timings: Vec<(String, Vec<TokenTiming>)>,
}

/// 音素时长泳道与拖拽共用的真实声学时间投影（乐谱 tick，可含小数与前发声负偏移）。
/// 与合成器消费的 `gestures` 经过完全相同的时间扭曲函数 `warp`，不再把段塞进 `[start, end]`。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TokenTiming {
    pub index: u64,
    pub t0_tick: f64,
    pub t1_tick: f64,
    pub min_dur_tick: i64,
    pub max_dur_tick: i64,
}

/// 时长上下限只保证正数下限与下界不超上界（内核约束 `duration_tick > 0`），范围由模型可动边界决定。
pub fn token_duration_limits_ticks(min_dur_tick: i64, max_dur_tick: i64) -> (i64, i64) {
    let lo = min_dur_tick.max(1);
    (lo, max_dur_tick.max(lo))
}

/// 从真实声学 tick 区间读取当前 token 时长（不把秒数当 tick），并钳在模型可动范围内。
pub fn planned_duration_ticks(timing: &TokenTiming) -> i64 {
    let (lo, hi) = token_duration_limits_ticks(timing.min_dur_tick, timing.max_dur_tick);
    ((timing.t1_tick - timing.t0_tick).round() as i64).clamp(lo, hi)
}

/// 分段音高曲线：`segments` 每个元素对应一个音符，只在该音符 `[start_sec, end_sec]` 内有效，
/// 休止符与末音之后返回 `None`（断线，不跨休止插值）。`segments == None` 表示引擎原生手势 F0。
#[derive(Clone, Debug)]
pub struct PitchCurve {
    pub segments: Option<Vec<Vec<(f64, f64)>>>,
    pub hop: f64,
}

fn sample_seg(seg: &[(f64, f64)], t: f64) -> Option<f64> {
    if seg.len() < 2 || t < seg[0].0 || t > seg[seg.len() - 1].0 {
        return None;
    }
    if t == seg[0].0 {
        return Some(seg[0].1);
    }
    let idx = seg
        .partition_point(|(pt, _)| *pt <= t)
        .max(1)
        .min(seg.len() - 1);
    let (t0, f0) = seg[idx - 1];
    let (t1, f1) = seg[idx];
    if (t1 - t0).abs() < 1e-12 {
        return Some(f1);
    }
    let frac = ((t - t0) / (t1 - t0)).clamp(0.0, 1.0);
    Some(f0 + (f1 - f0) * frac)
}

impl PitchCurve {
    pub fn sample_at(&self, t: f64) -> Option<f64> {
        let segs = self.segments.as_ref()?;
        for seg in segs {
            if let Some(v) = sample_seg(seg, t) {
                return Some(v);
            }
        }
        None
    }
}

/// 可在运行时动态替换的基底 Pitch Stage 契约。
pub trait PitchStage: Send + Sync {
    fn strip_vibrato(&self) -> bool {
        false
    }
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
        Self::Portamento,
        Self::ChimeraDefault,
        Self::SteppedAutoTune,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Portamento => "滑音 · 柔颤音",
            Self::ChimeraDefault => "引擎原生",
            Self::SteppedAutoTune => "平直 · 阶梯",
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
        "引擎原生"
    }

    fn run(&self, _notes: &[TimelineNote], _end_sec: f64) -> Result<PitchCurve, String> {
        Ok(PitchCurve {
            segments: None,
            hop: CURVE_HOP_SEC,
        })
    }
}

fn sample_portamento_midi(notes: &[TimelineNote], note_idx: usize, t: f64) -> (f64, f64) {
    let cur = &notes[note_idx];
    let age = (t - cur.start_sec).max(0.0);
    let glide = 0.09;
    if note_idx >= 1 && age < glide {
        let prev = &notes[note_idx - 1];
        // 紧邻音符做 90ms 滑音；隔着换气休止时直接从本音高起唱。
        if cur.start_sec - prev.end_sec < 0.25 {
            let x = age / glide;
            let smooth = x * x * (3.0 - 2.0 * x);
            return (prev.midi + (cur.midi - prev.midi) * smooth, age);
        }
    }
    (cur.midi, age)
}

struct PortamentoPitch;

impl PitchStage for PortamentoPitch {
    fn label(&self) -> &'static str {
        "滑音 · 柔颤音"
    }

    fn run(&self, notes: &[TimelineNote], _end_sec: f64) -> Result<PitchCurve, String> {
        if notes.is_empty() {
            return Ok(PitchCurve {
                segments: Some(Vec::new()),
                hop: CURVE_HOP_SEC,
            });
        }
        let hop = CURVE_HOP_SEC;
        let mut segments = Vec::with_capacity(notes.len());
        for (i, note) in notes.iter().enumerate() {
            let len = (note.end_sec - note.start_sec).max(hop);
            let steps = (len / hop).ceil() as usize;
            let mut pts = Vec::with_capacity(steps + 1);
            for step in 0..=steps {
                let t =
                    (note.start_sec + (step as f64 / steps.max(1) as f64) * len).min(note.end_sec);
                // 屏幕曲线画平滑基音轨迹（不含高频颤音抖动）；自然颤音由 score 的 VIBRATO 手势在声道内叠加。
                let (midi, _age) = sample_portamento_midi(notes, i, t);
                pts.push((t, midi_to_hz(midi)));
            }
            if let Some(last) = pts.last_mut() {
                last.0 = note.end_sec;
            }
            segments.push(pts);
        }
        Ok(PitchCurve {
            segments: Some(segments),
            hop,
        })
    }
}

struct SteppedAutoTunePitch;

impl PitchStage for SteppedAutoTunePitch {
    fn strip_vibrato(&self) -> bool {
        true
    }
    fn label(&self) -> &'static str {
        "平直 · 阶梯"
    }

    fn run(&self, notes: &[TimelineNote], _end_sec: f64) -> Result<PitchCurve, String> {
        if notes.is_empty() {
            return Ok(PitchCurve {
                segments: Some(Vec::new()),
                hop: CURVE_HOP_SEC,
            });
        }
        let hop = CURVE_HOP_SEC;
        let mut segments = Vec::with_capacity(notes.len());
        for (i, note) in notes.iter().enumerate() {
            let len = (note.end_sec - note.start_sec).max(hop);
            let steps = (len / hop).ceil() as usize;
            let mut pts = Vec::with_capacity(steps + 1);
            for step in 0..=steps {
                let t =
                    (note.start_sec + (step as f64 / steps.max(1) as f64) * len).min(note.end_sec);
                let age = t - note.start_sec;
                let midi = if i >= 1 && age < 0.015 && note.start_sec - notes[i - 1].end_sec < 0.2 {
                    let prev = notes[i - 1].midi;
                    let x = age / 0.015;
                    prev + (note.midi - prev) * (x * x * (3.0 - 2.0 * x))
                } else {
                    note.midi
                };
                pts.push((t, midi_to_hz(midi)));
            }
            if let Some(last) = pts.last_mut() {
                last.0 = note.end_sec;
            }
            segments.push(pts);
        }
        Ok(PitchCurve {
            segments: Some(segments),
            hop,
        })
    }
}

/// 一次完整试听/离线渲染的全部纯输入。只接受已经通过严格检查的 lowering 手调。
#[derive(Clone, Debug)]
pub struct RenderJob {
    pub graph: Option<crate::adapter::graph::GraphInstance>,
    pub notes: Vec<NoteView>,
    pub tpqn: u64,
    /// 本次试听的实际 BPM（工程速度 × 试听倍率）。
    pub bpm: f64,
    pub body: VoiceBody,
    pub pitch_engine: PitchEngineKind,
    pub pitch_offsets: Vec<(String, Vec<CurvePoint>)>,
    pub score_pitches: Vec<(String, Vec<CurvePoint>)>,
    /// `(note_id, phoneme_index, duration_tick)`，已通过严格检查的时长覆盖。
    pub duration_overrides: Vec<(String, u64, i64)>,
    /// 乐谱 tick 起点；试听只唱该位置之后的内容，内部时间相对该起点归零。
    pub start_tick: u64,
}

impl RenderJob {
    pub fn effective_human_count(&self) -> usize {
        self.pitch_offsets.len() + self.score_pitches.len() + self.duration_overrides.len()
    }

    pub fn with_track_notes(
        &self,
        notes: Vec<NoteView>,
        check: &parhelion_app::PinCheckReport,
    ) -> Self {
        // `check.lowered_*` 只包含逐笔通过严格检查后准入生效的手调，未通过项不在其中。
        let durations = check
            .lowered_durations
            .iter()
            .flat_map(|(note_id, values)| {
                values
                    .iter()
                    .map(|(index, duration)| (note_id.clone(), *index, *duration))
            })
            .collect();
        let (offsets, scores) = (
            check.lowered_pitch_offsets.clone(),
            check.lowered_score_pitch.clone(),
        );
        Self {
            notes,
            pitch_offsets: offsets,
            score_pitches: scores,
            duration_overrides: durations,
            ..self.clone()
        }
    }
}

pub struct PipelineOutput {
    #[cfg(test)]
    pub invoked: Vec<String>,
    pub samples: Vec<f32>,
    pub summary: String,
    pub cache: PipelineCache,
    pub duration_sec: f64,
}

/// 单调分段线性时间映射（用于把时长覆盖精确作用到规划手势与音素时间轴上，同时锁住音符拍点）。
#[derive(Clone, Debug)]
struct LinearWarp {
    knots: Vec<(f64, f64)>,
}

impl LinearWarp {
    fn identity(horizon: f64, anchors: &[f64]) -> Self {
        let mut xs: Vec<f64> = anchors
            .iter()
            .copied()
            .filter(|x| *x > 0.0 && *x < horizon)
            .collect();
        xs.push(0.0);
        xs.push(horizon);
        xs.sort_by(|a, b| a.total_cmp(b));
        xs.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
        Self {
            knots: xs.iter().map(|&x| (x, x)).collect(),
        }
    }

    fn eval(&self, t: f64) -> f64 {
        if self.knots.is_empty() {
            return t;
        }
        if t <= self.knots[0].0 {
            return self.knots[0].1 + (t - self.knots[0].0);
        }
        if t >= self.knots[self.knots.len() - 1].0 {
            let last = self.knots[self.knots.len() - 1];
            return last.1 + (t - last.0);
        }
        let idx = self
            .knots
            .partition_point(|(x, _)| *x <= t)
            .max(1)
            .min(self.knots.len() - 1);
        let (x0, y0) = self.knots[idx - 1];
        let (x1, y1) = self.knots[idx];
        if (x1 - x0).abs() < 1e-12 {
            return y1;
        }
        let f = ((t - x0) / (x1 - x0)).clamp(0.0, 1.0);
        y0 + (y1 - y0) * f
    }

    fn inverse_eval(&self, y: f64) -> f64 {
        if self.knots.is_empty() {
            return y;
        }
        if y <= self.knots[0].1 {
            return self.knots[0].0 + (y - self.knots[0].1);
        }
        if y >= self.knots[self.knots.len() - 1].1 {
            let last = self.knots[self.knots.len() - 1];
            return last.0 + (y - last.1);
        }
        let idx = self
            .knots
            .partition_point(|(_, v)| *v < y)
            .max(1)
            .min(self.knots.len() - 1);
        let (x0, y0) = self.knots[idx - 1];
        let (x1, y1) = self.knots[idx];
        if (y1 - y0).abs() < 1e-12 {
            return x0;
        }
        let f = ((y - y0) / (y1 - y0)).clamp(0.0, 1.0);
        x0 + (x1 - x0) * f
    }

    /// 先执行 `self`，再执行 `outer`（`outer ∘ self`），返回精确分段线性组合。
    fn compose(&self, outer: &LinearWarp) -> Self {
        let mut xs: Vec<f64> = self.knots.iter().map(|(x, _)| *x).collect();
        for (x_outer, _) in &outer.knots {
            xs.push(self.inverse_eval(*x_outer));
        }
        xs.sort_by(|a, b| a.total_cmp(b));
        xs.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
        let knots = xs
            .into_iter()
            .map(|x| (x, outer.eval(self.eval(x))))
            .collect();
        Self { knots }
    }

    /// 在当前时间坐标系里只移动一个端点 `moving_x -> y_clamped`，保持不动点 `partner`
    /// 与所有 `fixed_anchors`（乐谱拍点）严格不动；插入点按 `x` 有序且 `y` 严格递增，绝不折叠时间。
    fn with_moved_endpoint(
        moving_x: f64,
        target_y: f64,
        partner: (f64, f64),
        fixed_anchors: &[f64],
        horizon: f64,
    ) -> Self {
        let is_fixed = |x: f64| {
            x.abs() < 1e-6
                || (x - horizon).abs() < 1e-6
                || fixed_anchors.iter().any(|bt| (*bt - x).abs() < 1e-6)
        };
        if is_fixed(moving_x) {
            return Self::identity(horizon, fixed_anchors);
        }
        let mut knots: Vec<(f64, f64)> = vec![(0.0, 0.0), (horizon, horizon), partner];
        for &bt in fixed_anchors {
            if bt > 0.0 && bt < horizon {
                knots.push((bt, bt));
            }
        }
        knots.retain(|(x, _)| (x - moving_x).abs() >= 1e-6);
        knots.sort_by(|a, b| a.0.total_cmp(&b.0));
        knots.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-7);
        let pos = knots
            .partition_point(|(x, _)| *x < moving_x)
            .max(1)
            .min(knots.len() - 1);
        let (_, lo_y) = knots[pos - 1];
        let (_, hi_y) = knots[pos];
        const MIN_SEG_SEC: f64 = 0.012;
        let lo_lim = lo_y + MIN_SEG_SEC;
        let hi_lim = hi_y - MIN_SEG_SEC;
        let y_clamped = if lo_lim <= hi_lim {
            target_y.clamp(lo_lim, hi_lim)
        } else {
            0.5 * (lo_y + hi_y)
        };
        knots.insert(pos, (moving_x, y_clamped));
        Self { knots }
    }

    /// 在 `with_moved_endpoint` 同一约束下求可动边界对应的目标时长范围（秒，未加 clamp 松弛）。
    fn movable_duration_limits_sec(
        is_onset: bool,
        a: f64,
        b: f64,
        fixed_anchors: &[f64],
        horizon: f64,
    ) -> (f64, f64) {
        const MIN_SEG_SEC: f64 = 0.012;
        let mut xs: Vec<f64> = fixed_anchors
            .iter()
            .copied()
            .filter(|x| *x >= 0.0 && *x <= horizon)
            .collect();
        xs.push(0.0);
        xs.push(horizon);
        xs.sort_by(|p, q| p.total_cmp(q));
        xs.dedup_by(|p, q| (*p - *q).abs() < 1e-7);
        if is_onset {
            // 拖动左端 a（右端 b 不动，时长 = b - y_new）
            let lo = xs
                .iter()
                .copied()
                .filter(|x| *x < a - 1e-6)
                .fold(0.0f64, f64::max);
            let hi_fixed = xs
                .iter()
                .copied()
                .find(|x| *x > a + 1e-6)
                .unwrap_or(horizon);
            let hi = hi_fixed.min(b);
            let min_d = b - (hi - MIN_SEG_SEC);
            let max_d = b - (lo + MIN_SEG_SEC);
            (min_d.max(MIN_SEG_SEC), max_d.max(min_d.max(MIN_SEG_SEC)))
        } else {
            // 拖动右端 b（左端 a 不动，时长 = y_new - a）
            let mut lo = a;
            for &x in &xs {
                if x < b - 1e-6 && x > lo {
                    lo = x;
                }
            }
            let hi = xs
                .iter()
                .copied()
                .find(|x| *x > b + 1e-6)
                .unwrap_or(horizon);
            let min_d = (lo + MIN_SEG_SEC) - a;
            let max_d = (hi - MIN_SEG_SEC) - a;
            (min_d.max(MIN_SEG_SEC), max_d.max(min_d.max(MIN_SEG_SEC)))
        }
    }
}

#[derive(Default)]
pub struct PlannedTokens {
    /// 实测规划 token 时长（秒），供 fallback 权重使用。
    pub durations_sec: Vec<(String, Vec<f64>)>,
    /// 与渲染图同一扭曲下的真实声学 tick 区间与可动上下限（tick）。
    pub timings: Vec<(String, Vec<TokenTiming>)>,
}

/// 一次 `plan_articulation_parts` 同时产出秒数时长与 tick 区间，供泳道、检查器与投影缓存共用。
pub fn planned_tokens(
    notes: &[NoteView],
    tpqn: u64,
    bpm: f64,
    body: VoiceBody,
    duration_overrides: &[(String, u64, i64)],
) -> Result<PlannedTokens, String> {
    let mut sorted: Vec<&NoteView> = notes.iter().filter(|n| n.end_tick > n.start_tick).collect();
    sorted.sort_by_key(|n| (n.start_tick, n.id.clone()));
    if sorted.is_empty() {
        return Ok(PlannedTokens::default());
    }
    let art = plan_articulation_parts(tpqn, bpm, body, 0, duration_overrides, &sorted)?;
    Ok(PlannedTokens {
        durations_sec: art.note_token_durations,
        timings: art.note_token_timings,
    })
}

#[derive(PartialEq, Eq)]
struct Clock {
    tpqn: u64,
    bpm_bits: u64,
    start_tick: u64,
}

impl Clock {
    fn bpm(&self) -> f64 {
        f64::from_bits(self.bpm_bits)
    }
}

struct PreparedScore {
    clock: Clock,
    clipped: Vec<NoteView>,
    timeline_notes: Vec<TimelineNote>,
}

fn prepare_score(job: &RenderJob) -> Result<PreparedScore, String> {
    if job.notes.is_empty() {
        return Err("没有可渲染的音符".into());
    }
    if job.tpqn == 0 || !job.bpm.is_finite() || job.bpm <= 0.0 {
        return Err("无效的 TPQN 或试听速度".into());
    }

    let mut clipped: Vec<NoteView> = job
        .notes
        .iter()
        .filter(|n| n.end_tick > job.start_tick && n.end_tick > n.start_tick)
        .map(|n| {
            let mut note = n.clone();
            note.start_tick = note.start_tick.max(job.start_tick);
            note
        })
        .collect();
    clipped.sort_by_key(|n| (n.start_tick, n.end_tick));
    if clipped.is_empty() {
        return Err("播放起点之后没有音符".into());
    }
    let sorted: Vec<&NoteView> = clipped.iter().collect();

    let beat_sec = 60.0 / job.bpm;
    let timeline_notes: Vec<TimelineNote> = sorted
        .iter()
        .map(|n| TimelineNote {
            start_sec: LEAD_IN_SEC
                + ((n.start_tick - job.start_tick) as f64 / job.tpqn as f64) * beat_sec,
            end_sec: LEAD_IN_SEC
                + ((n.end_tick - job.start_tick) as f64 / job.tpqn as f64) * beat_sec,
            midi: crate::pitch_support::semitone_f64(&n.content.pitch),
        })
        .collect();
    Ok(PreparedScore {
        clock: Clock {
            tpqn: job.tpqn,
            bpm_bits: job.bpm.to_bits(),
            start_tick: job.start_tick,
        },
        clipped,
        timeline_notes,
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
                    pitch: (60 + (i as i64 % 5)).into(),
                    lyric: Some(lyric.into()),
                    explicit_phonemes: None,
                    melisma_flag: false,
                },
            })
            .collect()
    }

    fn base_job() -> RenderJob {
        RenderJob {
            graph: None,
            notes: sample_notes(),
            tpqn: 480,
            bpm: 120.0,
            body: VoiceBody::Female,
            pitch_engine: PitchEngineKind::Portamento,
            pitch_offsets: Vec::new(),
            score_pitches: Vec::new(),
            duration_overrides: Vec::new(),
            start_tick: 0,
        }
    }

    #[test]
    fn graph_replacement_changes_pcm_without_changing_job_controls() {
        use crate::adapter::{AcousticAdapter, chimera::ChimeraAdapter, graph::Edit};
        let cancel = AtomicBool::new(false);
        let mut job = base_job();
        job.notes.truncate(2);
        let first = run_pipeline(&job, PipelineCache::default(), &cancel).unwrap();
        assert_eq!(first.invoked.len(), 8);
        let mut graph = ChimeraAdapter::new().dag_spec().instantiate().unwrap();
        let mut predictor = graph
            .spec()
            .stages
            .iter()
            .find(|node| node.id == "pitch_stage")
            .unwrap()
            .clone();
        predictor.kind = "chimera.stepped".into();
        graph
            .commit(vec![Edit::Replace(predictor)])
            .unwrap()
            .unwrap();
        job.graph = Some(graph);
        let modified = run_pipeline(&job, first.cache, &cancel).unwrap();
        assert_eq!(
            modified.invoked,
            ["pitch_stage", "pitch_pins", "vocal_tract_render"]
        );
        assert_ne!(modified.samples, first.samples);
        assert!(run_pipeline(&job, modified.cache.clone(), &AtomicBool::new(true)).is_err());
        let warm = run_pipeline(&job, modified.cache, &cancel).unwrap();
        assert!(warm.invoked.is_empty());
        assert_eq!(warm.samples, modified.samples);
        job.duration_overrides
            .push((job.notes[0].id.clone(), 0, 110));
        let timed = run_pipeline(&job, warm.cache, &cancel).unwrap();
        assert_eq!(timed.invoked[0], "duration_pins");
        assert!(!timed.invoked.iter().any(|id| id == "duration_predict"));
        assert_ne!(timed.samples, modified.samples);
    }

    #[test]
    fn switching_pitch_stage_reuses_artic_cache_and_changes_audio() {
        let notes = sample_notes();
        assert_eq!(
            syllable_for_note(&notes[0].content)
                .onset
                .first()
                .map(|s| s.ipa.as_str()),
            Some("f")
        );

        let cancel = AtomicBool::new(false);
        let first = run_pipeline(&base_job(), PipelineCache::default(), &cancel)
            .expect("first render succeeds");
        assert!(!first.summary.contains("缓存命中"));
        assert!(first.samples.iter().all(|s| s.is_finite()));

        let mut second_job = base_job();
        second_job.pitch_engine = PitchEngineKind::SteppedAutoTune;
        let second =
            run_pipeline(&second_job, first.cache, &cancel).expect("second render succeeds");
        assert!(second.summary.contains("缓存命中"));
        assert!(second.samples.iter().all(|s| s.is_finite()));
        assert_ne!(first.samples, second.samples);
    }

    #[test]
    fn melisma_and_duration_overrides_invalidate_artic_cache_and_change_audio() {
        let cancel = AtomicBool::new(false);
        let mut job = base_job();
        let base = run_pipeline(&job, PipelineCache::default(), &cancel).unwrap();

        job.notes[1].content.melisma_flag = true;
        let melisma = run_pipeline(&job, base.cache, &cancel).unwrap();
        assert!(!melisma.summary.contains("缓存命中"));
        assert_ne!(base.samples, melisma.samples);

        job.notes[1].content.melisma_flag = false;
        job.duration_overrides = vec![(job.notes[0].id.clone(), 0, 110)];
        let dur = run_pipeline(&job, melisma.cache, &cancel).unwrap();
        assert!(!dur.summary.contains("缓存命中"));
        assert_ne!(melisma.samples, dur.samples);
    }

    #[test]
    fn pitch_offset_pin_changes_audio_only_when_supplied() {
        let cancel = AtomicBool::new(false);
        let mut plain = base_job();
        let a = run_pipeline(&plain, PipelineCache::default(), &cancel).unwrap();
        plain.pitch_offsets = vec![(
            "n3".to_owned(),
            vec![
                CurvePoint {
                    tick: 1480,
                    value: crate::pitch_support::offset_value_milli(-1200),
                },
                CurvePoint {
                    tick: 1620,
                    value: crate::pitch_support::offset_value_milli(1500),
                },
            ],
        )];
        let b = run_pipeline(&plain, a.cache, &cancel).unwrap();
        assert!(b.summary.contains("缓存命中"));
        assert_ne!(a.samples, b.samples);
    }

    fn studio_notes() -> Vec<NoteView> {
        let spec = [
            ("n_feng", "风", 0, 480, 62, false),
            ("n_chui", "吹", 480, 960, 64, false),
            ("n_guo", "过", 960, 1200, 66, false),
            ("n_chuang", "窗", 1200, 1680, 69, false),
            ("n_bian", "边", 1920, 2400, 67, false),
            ("n_de", "的", 2400, 2880, 64, false),
            ("n_yun", "云", 2880, 3840, 62, false),
        ];
        spec.into_iter()
            .map(|(id, lyric, s, e, pitch, mel)| NoteView {
                id: id.to_owned(),
                start_tick: s,
                end_tick: e,
                content: NoteContent {
                    pitch: pitch.into(),
                    lyric: Some(lyric.to_owned()),
                    explicit_phonemes: None,
                    melisma_flag: mel,
                },
            })
            .collect()
    }

    fn median_f0_around(samples: &[f32], center_sec: f64, win_sec: f64) -> f64 {
        use chimera::analysis::pitch::{YinOpts, yin_pitch};
        let win = ((win_sec * FS) as usize).max(2048);
        let half = win / 2;
        let c = (center_sec * FS) as usize;
        let mut vals = Vec::new();
        let step = (FS * 0.01) as usize;
        let start = c.saturating_sub(win / 4);
        let end = (c + win / 4).min(samples.len().saturating_sub(win));
        let mut s0 = start;
        while s0 <= end && s0 + win <= samples.len() {
            let frame: Vec<f64> = samples[s0..s0 + win]
                .iter()
                .map(|v| f64::from(*v))
                .collect();
            let rms = (frame.iter().map(|x| x * x).sum::<f64>() / win as f64).sqrt();
            if rms > 0.003 {
                let p = yin_pitch(
                    &frame,
                    FS,
                    YinOpts {
                        min_f0: Some(90.0),
                        max_f0: Some(900.0),
                        threshold: Some(0.18),
                    },
                );
                if p.f0 > 0.0 && p.f0.is_finite() {
                    vals.push(p.f0);
                }
            }
            s0 += step;
        }
        let _ = half;
        if vals.is_empty() {
            return 0.0;
        }
        vals.sort_by(|a, b| a.total_cmp(b));
        vals[vals.len() / 2]
    }

    #[test]
    fn pitch_pin_is_actually_sung_and_matches_curve() {
        use crate::curve::{OffsetTrackSec, offset_value_at};
        let cancel = AtomicBool::new(false);
        let notes = studio_notes();
        let mut plain = RenderJob {
            graph: None,
            notes: notes.clone(),
            tpqn: 480,
            bpm: 112.0,
            body: VoiceBody::Female,
            pitch_engine: PitchEngineKind::Portamento,
            pitch_offsets: Vec::new(),
            score_pitches: Vec::new(),
            duration_overrides: Vec::new(),
            start_tick: 0,
        };
        let base_out = run_pipeline(&plain, PipelineCache::default(), &cancel).unwrap();

        plain.pitch_offsets = vec![(
            "n_yun".to_owned(),
            vec![
                CurvePoint {
                    tick: 2880 + 48,
                    value: crate::pitch_support::offset_value_milli(-250),
                },
                CurvePoint {
                    tick: 2880 + 240,
                    value: crate::pitch_support::offset_value_milli(150),
                },
                CurvePoint {
                    tick: 2880 + 560,
                    value: crate::pitch_support::offset_value_milli(450),
                },
                CurvePoint {
                    tick: 2880 + 840,
                    value: crate::pitch_support::offset_value_milli(1050),
                },
            ],
        )];
        let pin_out = run_pipeline(&plain, base_out.cache.clone(), &cancel).unwrap();

        let beat_sec = 60.0 / 112.0;
        let sec_at = |tick: f64| LEAD_IN_SEC + tick / 480.0 * beat_sec;
        let track = OffsetTrackSec {
            start_sec: sec_at(2880.0),
            end_sec: sec_at(3840.0),
            points: vec![
                (sec_at(2880.0 + 48.0), -0.25),
                (sec_at(2880.0 + 240.0), 0.15),
                (sec_at(2880.0 + 560.0), 0.45),
                (sec_at(2880.0 + 840.0), 1.05),
            ],
        };
        // 逐窗对比「实际发声 F0 比值」与「屏幕金线偏移曲线的窗口均值」：真正的所见即所听。
        let mut errs_cents = Vec::new();
        for tick in (2960..=3720).step_by(40) {
            let center = sec_at(tick as f64);
            let fb = median_f0_around(&base_out.samples, center, 0.08);
            let fp = median_f0_around(&pin_out.samples, center, 0.08);
            assert!(fb > 200.0 && fp > 200.0);
            let measured_cents = 1200.0 * (fp / fb).log2();
            let mut sum = 0.0;
            let n = 200;
            for k in 0..n {
                let t = center - 0.03 + 0.06 * (k as f64 / (n - 1) as f64);
                sum += f64::from(offset_value_at(&track, t));
            }
            let target_cents = sum / n as f64 * 100.0;
            errs_cents.push((target_cents - measured_cents).abs());
        }
        errs_cents.sort_by(|a, b| a.total_cmp(b));
        let mean_err = errs_cents.iter().sum::<f64>() / errs_cents.len() as f64;
        let p90_err = errs_cents[errs_cents.len() * 9 / 10];
        eprintln!(
            "sung vs drawn curve cents error: mean={mean_err:.2}, p90={p90_err:.2}, max={:.2}",
            errs_cents[errs_cents.len() - 1]
        );
        assert!(mean_err < 15.0, "mean error {mean_err:.2} cents too large");
        assert!(p90_err < 25.0, "p90 error {p90_err:.2} cents too large");

        // 尾音 +1.05 半音设计点实测必须显著抬高（不再是 61.96 接近零偏移）。
        let f_base = median_f0_around(&base_out.samples, sec_at(3720.0), 0.05);
        let f_pin = median_f0_around(&pin_out.samples, sec_at(3720.0), 0.05);
        let tail_shift_st = 12.0 * (f_pin / f_base).log2();
        eprintln!("YUN tail narrow-window shift = {tail_shift_st:.3} st");
        assert!(
            tail_shift_st > 0.85,
            "tail bend too weak: {tail_shift_st:.3} st"
        );
    }

    #[test]
    fn duration_overrides_change_realized_durations_for_onset_nucleus_and_melisma() {
        let mut notes = studio_notes();
        let beat_sec = 60.0 / 112.0;
        // 1) 声母 ch（index 0）
        let durs = planned_tokens(
            &notes,
            480,
            112.0,
            VoiceBody::Female,
            &[("n_chuang".to_owned(), 0, 96)],
        )
        .unwrap()
        .durations_sec;
        let chuang = durs.iter().find(|(id, _)| id == "n_chuang").unwrap();
        let tokens = crate::phonetics::note_tokens(&notes[3]);
        assert_eq!(
            chuang.1.len(),
            tokens.len(),
            "tokens={:?}",
            tokens.iter().map(|t| &t.code).collect::<Vec<_>>()
        );
        let want_sec = 96.0 / 480.0 * beat_sec;
        eprintln!("chuang durations={:?}, ch target={want_sec:.4}", chuang.1);
        assert!(
            (chuang.1[0] - want_sec).abs() < 0.003,
            "onset dur mismatch: {} vs {}",
            chuang.1[0],
            want_sec
        );

        // 2) 韵母 nucleus（index == onset.len()）与 melisma 韵母（index 0）
        let onset_len = syllable_for_note(&notes[3].content).onset.len();
        let durs_nuc = planned_tokens(
            &notes,
            480,
            112.0,
            VoiceBody::Female,
            &[("n_chuang".to_owned(), onset_len as u64, 200)],
        )
        .unwrap()
        .durations_sec;
        let chuang_nuc = &durs_nuc.iter().find(|(id, _)| id == "n_chuang").unwrap().1;
        let want_nuc = 200.0 / 480.0 * beat_sec;
        eprintln!("chuang nucleus durations={chuang_nuc:?}, target={want_nuc:.4}");
        assert!(
            (chuang_nuc[onset_len] - want_nuc).abs() < 0.004,
            "nucleus dur mismatch: {} vs {}",
            chuang_nuc[onset_len],
            want_nuc
        );

        notes[4].content.melisma_flag = true; // 「边」改为连音延续
        let durs_mel = planned_tokens(
            &notes,
            480,
            112.0,
            VoiceBody::Female,
            &[("n_bian".to_owned(), 0, 120)],
        )
        .unwrap()
        .durations_sec;
        let bian = &durs_mel.iter().find(|(id, _)| id == "n_bian").unwrap().1;
        let want_mel = 120.0 / 480.0 * beat_sec;
        eprintln!("melisma durations={bian:?}, target={want_mel:.4}");
        assert_eq!(bian.len(), 1);
        assert!(
            (bian[0] - want_mel).abs() < 0.003,
            "melisma dur mismatch: {} vs {}",
            bian[0],
            want_mel
        );

        // 音频 PCM 也必须随之改变。
        let cancel = AtomicBool::new(false);
        let mut job = RenderJob {
            graph: None,
            notes: notes.clone(),
            tpqn: 480,
            bpm: 112.0,
            body: VoiceBody::Female,
            pitch_engine: PitchEngineKind::Portamento,
            pitch_offsets: Vec::new(),
            score_pitches: Vec::new(),
            duration_overrides: vec![],
            start_tick: 0,
        };
        let a = run_pipeline(&job, PipelineCache::default(), &cancel).unwrap();
        job.duration_overrides = vec![("n_bian".to_owned(), 0, 120)];
        let b = run_pipeline(&job, a.cache.clone(), &cancel).unwrap();
        assert_ne!(a.samples, b.samples);
    }

    #[test]
    fn preutterance_segments_lead_beat_and_vowel_lands_on_beat() {
        chimera::init();
        let mk_syl = |lyric: &str, pitch: i64| {
            let mut c = crate::phonetics::syllable_for_note(&crate::NoteContent {
                lyric: Some(lyric.to_owned()),
                pitch: pitch.into(),
                explicit_phonemes: None,
                melisma_flag: false,
            });
            c.phrase_end = false;
            c
        };
        let notes_s = vec![
            SungNote {
                midi: 64.0,
                beats: 1.0,
                syl: mk_syl("吹", 64),
            },
            SungNote {
                midi: 69.0,
                beats: 1.0,
                syl: mk_syl("窗", 69),
            },
            SungNote {
                midi: 67.0,
                beats: 1.0,
                syl: mk_syl("边", 67),
            },
        ];
        let bpm = 112.0;
        let beat_sec = 60.0 / bpm;
        let t0 = LEAD_IN_SEC + beat_sec;
        let chuang_beat = t0 + beat_sec;
        let plan = plan_song(
            &notes_s,
            &SongOptions {
                body: "female".into(),
                bpm,
                t0,
                vibrato: 26.0,
            },
        );
        // 窗 token 槽位：slot 0 = tʂ (声母)，其后 slot 含 u̠ 滑音与 ɑ 主韵母
        let chuang_segs: Vec<_> = plan
            .segments
            .iter()
            .filter(|s| s.t0 >= t0 + 0.1 && s.t1 <= chuang_beat + 0.001)
            .collect();
        assert!(
            chuang_segs.len() >= 3,
            "expected chuang segments, got {}",
            chuang_segs.len()
        );
        let ch_seg = chuang_segs
            .iter()
            .find(|s| s.kind == "affricate" || s.kind == "stop" || s.kind == "fricative")
            .expect("chuang onset consonant");
        assert!(
            ch_seg.t0 < chuang_beat - 0.05,
            "consonant must start well before beat: t0={} beat={}",
            ch_seg.t0,
            chuang_beat
        );
        assert!(
            ch_seg.t1 <= chuang_beat + 1e-6,
            "consonant ends at/before vowel start, never after beat: t1={}",
            ch_seg.t1
        );
        // 主韵母 ɑ 必须精确落在拍点上（误差 < 0.5ms）
        let main_vowel = plan
            .segments
            .iter()
            .find(|s| s.ipa == "ɑ" && (s.t0 - chuang_beat).abs() < 0.01)
            .expect("main vowel on beat");
        assert!(
            (main_vowel.t0 - chuang_beat).abs() < 0.0005,
            "main vowel must land on beat: {} vs {}",
            main_vowel.t0,
            chuang_beat
        );

        // planned_tokens 的 timings 与音符拍点关系：声母 token 0 的区间在字首拍点之前。
        let notes = studio_notes();
        let tmap: std::collections::HashMap<_, _> =
            planned_tokens(&notes, 480, 112.0, VoiceBody::Female, &[])
                .unwrap()
                .timings
                .into_iter()
                .collect();
        let chuang_n = notes.iter().find(|n| n.id == "n_chuang").unwrap();
        let ch_t = &tmap["n_chuang"];
        assert!(
            ch_t[0].t0_tick < chuang_n.start_tick as f64 - 20.0,
            "onset token must extend left of note start (preutterance): {:?} start={}",
            ch_t[0],
            chuang_n.start_tick
        );
        assert!(ch_t[0].t1_tick <= chuang_n.start_tick as f64 + 2.0);

        // 改声母时长（前发声）：段宽精确等于目标 tick，且右边界 b 不动、字首拍点不动、后续拍点不动。
        let before = &tmap["n_chuang"];
        let ov = vec![("n_chuang".to_owned(), 0u64, 150i64)];
        let after_map: std::collections::HashMap<_, _> =
            planned_tokens(&notes, 480, 112.0, VoiceBody::Female, &ov)
                .unwrap()
                .timings
                .into_iter()
                .collect();
        let after = &after_map["n_chuang"];
        let got_w = after[0].t1_tick - after[0].t0_tick;
        assert!(
            (got_w - 150.0).abs() < 0.5,
            "preutterance width must equal target ticks: {got_w} vs 150"
        );
        assert!(
            (after[0].t1_tick - before[0].t1_tick).abs() < 1e-5,
            "vowel-side boundary b moved: {} -> {}",
            before[0].t1_tick,
            after[0].t1_tick
        );
        assert!(
            (after[1].t0_tick - before[1].t0_tick).abs() < 1e-5,
            "next token start moved unexpectedly"
        );
        // 其他音符的声母左端/拍点不动性由 with_moved_endpoint 固定锚点保证，直接测 LinearWarp：
        let anchors = vec![1.0, 2.0, 3.0, 4.0];
        let g = LinearWarp::with_moved_endpoint(1.2, 1.3, (1.5, 1.5), &anchors, 20.0);
        for bt in [0.0, 1.0, 2.0, 3.0, 4.0, 20.0] {
            assert!(
                (g.eval(bt) - bt).abs() < 1e-9,
                "anchor {bt} moved by g: {}",
                g.eval(bt)
            );
        }
        assert!((g.eval(1.5) - 1.5).abs() < 1e-9, "partner must stay fixed");
        assert!(
            (g.eval(1.2) - 1.3).abs() < 1e-9,
            "moving endpoint hits target"
        );
        let g_clamp = LinearWarp::with_moved_endpoint(1.2, 1.7, (1.5, 1.5), &anchors, 20.0);
        assert!(
            g_clamp.eval(1.2) < 1.5,
            "clamped endpoint never crosses stationary partner b"
        );
        for pair in g_clamp.knots.windows(2) {
            assert!(
                pair[0].0 < pair[1].0 && pair[0].1 < pair[1].1,
                "knots strictly increasing"
            );
        }
    }

    #[test]
    fn token_limits_keep_model_bounds_without_fixed_720_or_7680_cap() {
        assert_eq!(super::token_duration_limits_ticks(0, 500), (1, 500));
        assert_eq!(super::token_duration_limits_ticks(2, 20000), (2, 20000));
        assert_eq!(super::token_duration_limits_ticks(100, 40), (100, 100));
    }

    #[test]
    fn planned_tokens_runs_once_and_reads_duration_in_ticks_not_seconds() {
        assert_eq!(
            super::planned_duration_ticks(&super::TokenTiming {
                index: 0,
                t0_tick: 100.0,
                t1_tick: 580.0,
                min_dur_tick: 1,
                max_dur_tick: 20000,
            }),
            480
        );
        let notes = studio_notes();
        let planned =
            super::planned_tokens(&notes, 480, 112.0, super::VoiceBody::Female, &[]).unwrap();
        assert!(!planned.timings.is_empty());
        assert_eq!(planned.durations_sec.len(), planned.timings.len());
        for ((id_d, secs), (id_t, ticks)) in
            planned.durations_sec.iter().zip(planned.timings.iter())
        {
            assert_eq!(id_d, id_t);
            assert_eq!(secs.len(), ticks.len());
        }
        assert!(
            super::planned_tokens(&[], 480, 112.0, super::VoiceBody::Female, &[])
                .unwrap()
                .timings
                .is_empty()
        );
    }
}
