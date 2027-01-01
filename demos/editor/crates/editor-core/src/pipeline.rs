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

use crate::curve::PitchIntervention;
use crate::tempo::{RenderTempoMap, i64_tick};
pub mod phrase;
pub mod voice;
use crate::phonetics::{SegmentRole, syllable_for_note, tokens_for_syllable};
use crate::synth::{SAMPLE_RATE, VoiceBody};
use phrase::plan_articulation_parts;
pub mod graph;
pub use graph::{Controls, Data, Timeline, Timing, Value};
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
    /// 本次试听的基准有效 BPM（tick 0 工程速度 × 试听倍率）；分段换算以 `tempo` 为准。
    pub bpm: f64,
    /// 本次渲染的分段速度映射（含试听倍率与 `start_tick` 归零、前导 `LEAD_IN_SEC`）。
    pub tempo: RenderTempoMap,
    pub body: VoiceBody,
    pub pitch_engine: PitchEngineKind,
    pub pitch_offsets: Vec<(String, Vec<CurvePoint>)>,
    pub score_pitches: Vec<(String, Vec<CurvePoint>)>,
    /// `(note_id, phoneme_index, duration_tick)`，已通过严格检查的时长覆盖。
    pub duration_overrides: Vec<(String, u64, i64)>,
    /// 乐谱 tick 起点；试听只唱该位置之后的内容，内部时间相对该起点归零。
    pub start_tick: u64,
    /// 显式端口交付绑定（来自接缝 `delivery`）：`None` 表示按内置默认目标端口投递手调桶，
    /// `Some`（含空列表）表示严格按给定 `(目标输出端口 PortRef, 合并类别)` 投递。
    pub port_deliveries: Option<
        parhelion::editing::check_engine::Bindings<
            String,
            String,
            crate::adapter::SeamDeliveryKind,
        >,
    >,
}

impl RenderJob {
    pub fn with_tempo_map(mut self, tempo: RenderTempoMap) -> Self {
        self.tempo = tempo;
        self
    }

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
    /// 本次渲染参与计算的输出端口的生效产物（含已合并的端口干预），供探针直接读取。
    pub port_outputs: std::collections::BTreeMap<(String, String), Value>,
    /// 本次渲染参与计算的输出端口的干预前原始产物，供上游通道底料核对与双线 UI 探针读取。
    pub inner_port_outputs: std::collections::BTreeMap<(String, String), Value>,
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
    tempo: &RenderTempoMap,
    body: VoiceBody,
    duration_overrides: &[(String, u64, i64)],
) -> Result<PlannedTokens, String> {
    let mut sorted: Vec<&NoteView> = notes.iter().filter(|n| n.end_tick > n.start_tick).collect();
    sorted.sort_by_key(|n| (n.start_tick, n.id.clone()));
    if sorted.is_empty() {
        return Ok(PlannedTokens::default());
    }
    let art = plan_articulation_parts(tempo, body, duration_overrides, &sorted)?;
    Ok(PlannedTokens {
        durations_sec: art.note_token_durations,
        timings: art.note_token_timings,
    })
}

#[derive(PartialEq, Eq)]
pub struct Clock {
    pub tempo: RenderTempoMap,
}

pub struct PreparedScore {
    pub clock: Clock,
    pub all_notes: Vec<NoteView>,
    pub clipped: Vec<NoteView>,
    pub timeline_notes: Vec<TimelineNote>,
}

pub fn prepare_score(job: &RenderJob) -> Result<PreparedScore, String> {
    if job.notes.is_empty() {
        return Err("没有可渲染的音符".into());
    }
    if job.tpqn == 0 || job.tempo.tpqn() != job.tpqn {
        return Err("无效的 TPQN 或速度映射".into());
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

    let timeline_notes: Vec<TimelineNote> = sorted
        .iter()
        .map(|n| TimelineNote {
            start_sec: job.tempo.sec_at_tick(i64_tick(n.start_tick)),
            end_sec: job.tempo.sec_at_tick(i64_tick(n.end_tick)),
            midi: crate::pitch_support::semitone_f64(&n.content.pitch),
        })
        .collect();
    Ok(PreparedScore {
        clock: Clock {
            tempo: job.tempo.clone(),
        },
        all_notes: job.notes.clone(),
        clipped,
        timeline_notes,
    })
}

#[cfg(test)]
mod tests;
