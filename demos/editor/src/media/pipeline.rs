use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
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

use crate::curve::{PinPitchStage, build_offset_tracks, build_score_tracks};
use crate::phonetics::{SegmentRole, syllable_for_note, tokens_for_syllable};
use crate::synth::{SAMPLE_RATE, VoiceBody};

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

#[derive(Clone, Default)]
pub struct PipelineCache {
    artic_key: Option<u64>,
    artic_plan: Option<ArticPlan>,
}

pub struct PipelineOutput {
    pub samples: Vec<f32>,
    pub summary: String,
    pub cache: PipelineCache,
    pub duration_sec: f64,
}

fn compute_artic_key(job: &RenderJob, sorted: &[&NoteView]) -> u64 {
    let mut hasher = DefaultHasher::new();
    job.tpqn.hash(&mut hasher);
    job.bpm.to_bits().hash(&mut hasher);
    (job.body as u8).hash(&mut hasher);
    job.start_tick.hash(&mut hasher);
    for note in sorted {
        note.id.hash(&mut hasher);
        note.start_tick.hash(&mut hasher);
        note.end_tick.hash(&mut hasher);
        note.content.pitch.hash(&mut hasher);
        note.content.lyric.hash(&mut hasher);
        note.content.explicit_phonemes.hash(&mut hasher);
        note.content.melisma_flag.hash(&mut hasher);
    }
    for (id, index, dur) in &job.duration_overrides {
        id.hash(&mut hasher);
        index.hash(&mut hasher);
        dur.hash(&mut hasher);
    }
    hasher.finish()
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

fn expanded_ipas(ipa: &str) -> Vec<String> {
    match expand(ipa) {
        Some(parts) => parts.iter().map(|p| (*p).to_owned()).collect(),
        None => vec![ipa.to_owned()],
    }
}

#[derive(Clone, Debug)]
struct TokenSlot {
    note_local: usize,
    token_index: usize,
    ipa: String,
}

fn chain_head_syllable(syls: &[Syllable], mut k: usize) -> (usize, &Syllable) {
    while k > 0 && syls[k].melisma == Some(true) {
        k -= 1;
    }
    (k, &syls[k])
}

/// 按 `sing.rs` 段拼装顺序列出 `plan.segments` 应有的 `(音符局部序号, token 下标, IPA)` 序列。
fn push_slot_for(slots: &mut Vec<TokenSlot>, owner: usize, tok: usize, ipa_src: &str) {
    for ipa in expanded_ipas(ipa_src) {
        slots.push(TokenSlot {
            note_local: owner,
            token_index: tok,
            ipa,
        });
    }
}

fn expected_token_slots(syls: &[Syllable]) -> Vec<TokenSlot> {
    let n = syls.len();
    let mut slots = Vec::new();
    for k in 0..n {
        let syl = &syls[k];
        let mel = syl.melisma == Some(true);
        let onset_len = syl.onset.len();
        let nuc_tok = if mel { 0 } else { onset_len };
        if !mel {
            for (ci, c) in syl.onset.iter().enumerate() {
                push_slot_for(&mut slots, k, ci, &c.ipa);
            }
        }
        if !mel && let Some(a) = onglide(&syl.nucleus.ipa) {
            push_slot_for(&mut slots, k, nuc_tok, a);
        }
        let next_melisma = k + 1 < n && syls[k + 1].melisma == Some(true);
        let nuc = syl.nucleus.ipa.as_str();
        match offglide(nuc).filter(|_| !next_melisma) {
            Some(b) => {
                push_slot_for(&mut slots, k, nuc_tok, held_vowel(nuc));
                push_slot_for(&mut slots, k, nuc_tok, b);
            }
            None => push_slot_for(&mut slots, k, nuc_tok, held_vowel(nuc)),
        }
        if !next_melisma {
            let (head_idx, head_syl) = chain_head_syllable(syls, k);
            let head_tokens = tokens_for_syllable(head_syl, head_syl.melisma == Some(true));
            for (ci, c) in head_syl.coda.iter().enumerate() {
                let tok_idx = head_syl.onset.len() + 1 + ci;
                // melisma 首音符自身 token 表只含韵母时，韵尾段不计入它的 token 时长表，但仍占时间轴位置。
                let owner_tok = if tok_idx < head_tokens.len() {
                    tok_idx
                } else {
                    usize::MAX
                };
                push_slot_for(&mut slots, head_idx, owner_tok, &c.ipa);
            }
        }
    }
    slots
}

fn apply_warp_to_gestures(gestures: &mut [Gesture], warp: &LinearWarp) {
    for g in gestures.iter_mut() {
        g.t0 = warp.eval(g.t0);
        g.t1 = warp.eval(g.t1).max(g.t0);
        let span = (g.t1 - g.t0).max(0.0);
        if g.ramp_in > span {
            g.ramp_in = span;
        }
        if g.ramp_out > span {
            g.ramp_out = span;
        }
    }
}

struct PhraseArtic {
    gestures: Vec<Gesture>,
    end_sec: f64,
    token_durations: Vec<Vec<f64>>,
    /// 每个 token 当前扭曲后的真实秒数区间 `(u, v)`（plan 时间坐标，可早于字首拍点）。
    token_spans_sec: Vec<Vec<(f64, f64)>>,
    /// 每个 token 拖动可动边界时避免时间折叠的 `(min_dur_sec, max_dur_sec)`。
    token_limits_sec: Vec<Vec<(f64, f64)>>,
}

fn plan_one_phrase(
    notes: &[&NoteView],
    syls: Vec<Syllable>,
    tpqn: u64,
    bpm: f64,
    body: VoiceBody,
    start_tick: u64,
    duration_overrides: &[(String, u64, i64)],
) -> Result<PhraseArtic, String> {
    if notes.is_empty() {
        return Ok(PhraseArtic {
            gestures: Vec::new(),
            end_sec: LEAD_IN_SEC,
            token_durations: Vec::new(),
            token_spans_sec: Vec::new(),
            token_limits_sec: Vec::new(),
        });
    }
    let beat_sec = 60.0 / bpm;
    let sung_notes: Vec<SungNote> = notes
        .iter()
        .zip(&syls)
        .map(|(n, s)| {
            let beats = (n.end_tick - n.start_tick) as f64 / tpqn as f64;
            SungNote {
                midi: n.content.pitch as f64,
                beats,
                syl: s.clone(),
            }
        })
        .collect();
    let phrase_start_tick = notes[0].start_tick;
    let t0 = LEAD_IN_SEC + ((phrase_start_tick - start_tick) as f64 / tpqn as f64) * beat_sec;
    let plan = plan_song(
        &sung_notes,
        &SongOptions {
            body: body.chimera_name().into(),
            bpm,
            t0,
            vibrato: 26.0,
        },
    );
    let token_counts: Vec<usize> = notes
        .iter()
        .zip(&syls)
        .map(|(n, s)| tokens_for_syllable(s, n.content.melisma_flag).len())
        .collect();
    let slots = expected_token_slots(&syls);

    // 逐 slot 匹配 plan.segments 的 IPA 序列，成功时得到每个 token 的真实规划起止秒。
    let mut matched = plan.segments.len() == slots.len();
    let mut slot_bounds: Vec<Option<(f64, f64)>> = vec![None; slots.len()];
    if matched {
        for (i, slot) in slots.iter().enumerate() {
            if plan.segments[i].ipa != slot.ipa {
                #[cfg(test)]
                eprintln!(
                    "SLOT MISMATCH at {}: expected '{}' got '{}' (slots={} segs={})",
                    i,
                    slot.ipa,
                    plan.segments[i].ipa,
                    slots.len(),
                    plan.segments.len()
                );
                matched = false;
                break;
            }
            slot_bounds[i] = Some((plan.segments[i].t0, plan.segments[i].t1));
        }
    }

    let mut cur_bounds: Vec<Vec<Option<(f64, f64)>>> =
        token_counts.iter().map(|&cnt| vec![None; cnt]).collect();
    if matched {
        for (slot, bound) in slots.iter().zip(slot_bounds.iter()) {
            if slot.token_index == usize::MAX
                || slot.token_index >= cur_bounds[slot.note_local].len()
            {
                continue;
            }
            let entry = &mut cur_bounds[slot.note_local][slot.token_index];
            *entry = Some(match (*entry, *bound) {
                (Some((a, b)), Some((c, d))) => (a.min(c), b.max(d)),
                (None, Some(b)) => b,
                (x, _) => x.unwrap_or((t0, t0)),
            });
        }
    }

    // 拍点锚点：所有音符的 score 拍点永不移动。
    let beat_origins: Vec<f64> = notes
        .iter()
        .map(|n| LEAD_IN_SEC + ((n.start_tick - start_tick) as f64 / tpqn as f64) * beat_sec)
        .collect();
    let mut horizon = plan.end.max(t0 + 1.0) + 20.0;
    for &b in &beat_origins {
        horizon = horizon.max(b + 20.0);
    }
    let mut warp = LinearWarp::identity(horizon, &beat_origins);
    #[cfg(test)]
    let initial_bounds = cur_bounds.clone();

    if !matched {
        // 兜底：按 token 默认权重均分字长，保证界面与时长仍有限合理。
        for i in 0..notes.len() {
            let n = notes[i];
            let s0 = beat_origins[i];
            let e0 = LEAD_IN_SEC + ((n.end_tick - start_tick) as f64 / tpqn as f64) * beat_sec;
            let span = (e0 - s0).max(0.05);
            let cnt = token_counts[i].max(1);
            for (t, cell) in cur_bounds[i].iter_mut().enumerate().take(token_counts[i]) {
                let a = s0 + span * (t as f64 / cnt as f64);
                let b = s0 + span * ((t + 1) as f64 / cnt as f64);
                *cell = Some((a, b));
            }
        }
    } else {
        // 按音符与 token 下标顺序依次应用时长覆盖：
        // - 声母（前发声）移动左端 `a`、右端 `b` 不动（改前发声长度而韵母/滑音落拍不动）；
        // - 韵母/韵尾移动右端 `b`、左端 `a` 不动；
        // - 所有 score 拍点 `beat_origins` 在每次局部扭曲中都是显式不动点。
        let roles: Vec<Vec<SegmentRole>> = syls
            .iter()
            .zip(notes.iter())
            .map(|(s, n)| {
                tokens_for_syllable(s, n.content.melisma_flag)
                    .into_iter()
                    .map(|t| t.role)
                    .collect()
            })
            .collect();
        let mut overrides: Vec<(usize, usize, i64)> = Vec::new();
        for (note_idx, n) in notes.iter().enumerate() {
            for (ov_id, index, dur_tick) in duration_overrides {
                if ov_id == &n.id && *dur_tick > 0 && (*index as usize) < token_counts[note_idx] {
                    overrides.push((note_idx, *index as usize, *dur_tick));
                }
            }
        }
        overrides.sort_by_key(|(ni, ti, _)| (*ni, *ti));
        for (note_idx, tok_idx, dur_tick) in overrides {
            let Some((a, b)) = cur_bounds[note_idx][tok_idx] else {
                continue;
            };
            if b <= a {
                continue;
            }
            let d_target = ((dur_tick as f64 / tpqn as f64) * beat_sec).clamp(0.012, 1.2);
            let is_onset = roles[note_idx]
                .get(tok_idx)
                .is_some_and(|r| *r == SegmentRole::Onset);
            let g = if is_onset {
                LinearWarp::with_moved_endpoint(a, b - d_target, (b, b), &beat_origins, horizon)
            } else {
                LinearWarp::with_moved_endpoint(b, a + d_target, (a, a), &beat_origins, horizon)
            };
            warp = warp.compose(&g);
            for row in &mut cur_bounds {
                for cell in row.iter_mut() {
                    if let Some((u, v)) = *cell {
                        *cell = Some((g.eval(u), g.eval(v)));
                    }
                }
            }
        }
        #[cfg(test)]
        for &bt in &beat_origins {
            debug_assert!(
                (warp.eval(bt) - bt).abs() < 1e-7,
                "beat anchor moved: {} -> {}",
                bt,
                warp.eval(bt)
            );
        }
    }

    #[cfg(test)]
    if matched {
        for (row0, row1) in initial_bounds.iter().zip(cur_bounds.iter()) {
            for (b0, b1) in row0.iter().zip(row1.iter()) {
                if let (Some((ou, ov)), Some((u, v))) = (b0, b1) {
                    assert!(
                        (warp.eval(*ou) - *u).abs() < 1e-5 && (warp.eval(*ov) - *v).abs() < 1e-5,
                        "cur_bounds diverged from cumulative warp on gestures: warp(ou)={} u={} warp(ov)={} v={}",
                        warp.eval(*ou),
                        u,
                        warp.eval(*ov),
                        v
                    );
                }
            }
        }
    }

    let mut token_spans_sec = Vec::with_capacity(token_counts.len());
    let mut token_limits_sec = Vec::with_capacity(token_counts.len());
    for i in 0..token_counts.len() {
        let roles_i: Vec<SegmentRole> =
            tokens_for_syllable(&syls[i], notes[i].content.melisma_flag)
                .into_iter()
                .map(|t| t.role)
                .collect();
        let mut spans = Vec::with_capacity(token_counts[i]);
        let mut lims = Vec::with_capacity(token_counts[i]);
        for (cell, role_opt) in cur_bounds[i]
            .iter()
            .zip(roles_i.iter())
            .take(token_counts[i])
        {
            let (u, v) = (*cell).unwrap_or((beat_origins[i], beat_origins[i] + 0.05));
            spans.push((u, v));
            lims.push(LinearWarp::movable_duration_limits_sec(
                *role_opt == SegmentRole::Onset,
                u,
                v,
                &beat_origins,
                horizon,
            ));
        }
        token_spans_sec.push(spans);
        token_limits_sec.push(lims);
    }

    let mut gestures = plan.gestures.clone();
    apply_warp_to_gestures(&mut gestures, &warp);
    let end_sec = warp.eval(plan.end);
    let mut token_durations = Vec::with_capacity(token_counts.len());
    for row in &cur_bounds {
        token_durations.push(
            row.iter()
                .map(|b| b.map_or(0.08, |(u, v)| (v - u).max(0.01)))
                .collect(),
        );
    }

    Ok(PhraseArtic {
        gestures,
        end_sec,
        token_durations,
        token_spans_sec,
        token_limits_sec,
    })
}

fn plan_articulation(job: &RenderJob, sorted: &[&NoteView]) -> Result<ArticPlan, String> {
    plan_articulation_parts(
        job.tpqn,
        job.bpm,
        job.body,
        job.start_tick,
        &job.duration_overrides,
        sorted,
    )
}

fn plan_articulation_parts(
    tpqn: u64,
    bpm: f64,
    body: VoiceBody,
    start_tick: u64,
    duration_overrides: &[(String, u64, i64)],
    sorted: &[&NoteView],
) -> Result<ArticPlan, String> {
    chimera::init();
    let mut gestures = Vec::new();
    let mut note_token_durations = Vec::new();
    let mut note_token_timings = Vec::new();
    let beat_sec_for_ticks = 60.0 / bpm;
    let mut phrase: Vec<&NoteView> = Vec::new();
    let mut phrase_syls: Vec<Syllable> = Vec::new();
    let mut end_sec = 0.0f64;

    let flush = |phrase: &mut Vec<&NoteView>,
                 phrase_syls: &mut Vec<Syllable>,
                 gestures: &mut Vec<Gesture>,
                 note_token_durations: &mut Vec<(String, Vec<f64>)>,
                 note_token_timings: &mut Vec<(String, Vec<TokenTiming>)>,
                 end_sec: &mut f64|
     -> Result<(), String> {
        if phrase.is_empty() {
            return Ok(());
        }
        let pa = plan_one_phrase(
            phrase,
            std::mem::take(phrase_syls),
            tpqn,
            bpm,
            body,
            start_tick,
            duration_overrides,
        )?;
        gestures.extend(pa.gestures);
        for (n, d) in phrase.iter().zip(pa.token_durations.into_iter()) {
            note_token_durations.push((n.id.clone(), d));
        }
        let to_tick = |sec: f64| -> f64 {
            start_tick as f64 + ((sec - LEAD_IN_SEC) / beat_sec_for_ticks) * tpqn as f64
        };
        for ((n, spans), lims) in phrase
            .iter()
            .zip(pa.token_spans_sec.into_iter())
            .zip(pa.token_limits_sec.into_iter())
        {
            let list = spans
                .into_iter()
                .zip(lims)
                .enumerate()
                .map(|(idx, ((u, v), (min_s, max_s)))| {
                    let t0 = to_tick(u);
                    let t1 = to_tick(v);
                    let beat_sec = beat_sec_for_ticks;
                    let min_tick = ((min_s / beat_sec) * tpqn as f64).ceil() as i64 + 1;
                    let max_tick = ((max_s / beat_sec) * tpqn as f64).floor() as i64 - 1;
                    TokenTiming {
                        index: idx as u64,
                        t0_tick: t0,
                        t1_tick: t1.max(t0 + 1.0),
                        min_dur_tick: min_tick.clamp(12, 7680),
                        max_dur_tick: max_tick.clamp(min_tick.max(12), 7680),
                    }
                })
                .collect();
            note_token_timings.push((n.id.clone(), list));
        }
        *end_sec = js_max(*end_sec, pa.end_sec);
        phrase.clear();
        Ok(())
    };

    let mut prev_end_tick: Option<u64> = None;
    for &note in sorted {
        if note.end_tick <= note.start_tick {
            continue;
        }
        let syl = syllable_for_note(&note.content);
        let need_break = prev_end_tick.is_some_and(|pe| note.start_tick > pe)
            || phrase_syls.last().is_some_and(|s| s.phrase_end);
        if need_break {
            flush(
                &mut phrase,
                &mut phrase_syls,
                &mut gestures,
                &mut note_token_durations,
                &mut note_token_timings,
                &mut end_sec,
            )?;
        }
        phrase.push(note);
        phrase_syls.push(syl);
        prev_end_tick = Some(note.end_tick);
    }
    flush(
        &mut phrase,
        &mut phrase_syls,
        &mut gestures,
        &mut note_token_durations,
        &mut note_token_timings,
        &mut end_sec,
    )?;

    if end_sec <= 0.0 {
        return Err("没有有效时长的音符".into());
    }
    Ok(ArticPlan {
        gestures,
        end_sec,
        first_midi: sorted[0].content.pitch as f64,
        note_token_durations,
        note_token_timings,
    })
}

/// 供音素时长泳道使用的实测规划 token 时长（秒），与 `plan_song` 同一规划器与时长覆盖。
pub fn planned_token_durations(
    notes: &[NoteView],
    tpqn: u64,
    bpm: f64,
    body: VoiceBody,
    duration_overrides: &[(String, u64, i64)],
) -> Result<Vec<(String, Vec<f64>)>, String> {
    let mut sorted: Vec<&NoteView> = notes.iter().filter(|n| n.end_tick > n.start_tick).collect();
    sorted.sort_by_key(|n| (n.start_tick, n.id.clone()));
    if sorted.is_empty() {
        return Ok(Vec::new());
    }
    let art = plan_articulation_parts(tpqn, bpm, body, 0, duration_overrides, &sorted)?;
    Ok(art.note_token_durations)
}

/// 供音素时长泳道与前发声绘制的真实 token 声学时间区间（乐谱 tick）与拖拽上下限。
/// 与 `run_pipeline` 使用的 `plan_articulation` 共用同一规划器、同一 `warp` 与同一 `lowered_durations`。
pub fn planned_token_timings(
    notes: &[NoteView],
    tpqn: u64,
    bpm: f64,
    body: VoiceBody,
    duration_overrides: &[(String, u64, i64)],
) -> Result<Vec<(String, Vec<TokenTiming>)>, String> {
    let mut sorted: Vec<&NoteView> = notes.iter().filter(|n| n.end_tick > n.start_tick).collect();
    sorted.sort_by_key(|n| (n.start_tick, n.id.clone()));
    if sorted.is_empty() {
        return Ok(Vec::new());
    }
    let art = plan_articulation_parts(tpqn, bpm, body, 0, duration_overrides, &sorted)?;
    Ok(art.note_token_timings)
}

fn strip_pitch_gestures(gestures: &[Gesture], strip_vibrato: bool) -> Vec<Gesture> {
    gestures
        .iter()
        .cloned()
        .filter_map(|mut g| {
            g.targets.remove(ControlKey::F0);
            if strip_vibrato {
                g.targets.remove(ControlKey::VIBRATO);
            }
            if g.targets.is_empty() { None } else { Some(g) }
        })
        .collect()
}

/// 执行动态管线：`[ArticStage (带缓存)] + [基底 + 已生效手调 PitchStage] -> [Chimera VoiceStage]`。
pub fn run_pipeline(
    job: &RenderJob,
    mut cache: PipelineCache,
    cancel: &AtomicBool,
) -> Result<PipelineOutput, String> {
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
            midi: n.content.pitch as f64,
        })
        .collect();

    let artic_key = compute_artic_key(job, &sorted);
    let (artic, artic_status) = if cache.artic_key == Some(artic_key)
        && let Some(cached) = cache.artic_plan.clone()
    {
        (cached, "发音缓存命中".to_string())
    } else {
        let t_artic = Instant::now();
        let plan = plan_articulation(job, &sorted)?;
        let ms = t_artic.elapsed().as_secs_f64() * 1000.0;
        cache.artic_key = Some(artic_key);
        cache.artic_plan = Some(plan.clone());
        (plan, format!("发音规划 {ms:.0}ms"))
    };

    if cancel.load(Ordering::Relaxed) {
        return Err("渲染已取消".into());
    }

    let t_pitch = Instant::now();
    let stage = PinPitchStage::new(
        job.pitch_engine.build(),
        build_offset_tracks(
            &clipped,
            &job.pitch_offsets,
            job.tpqn,
            job.bpm,
            job.start_tick,
        ),
        build_score_tracks(
            &clipped,
            &job.score_pitches,
            job.tpqn,
            job.bpm,
            job.start_tick,
        ),
    );
    let pitch_curve = stage.run(&timeline_notes, artic.end_sec)?;
    let pitch_ms = t_pitch.elapsed().as_secs_f64() * 1000.0;

    if cancel.load(Ordering::Relaxed) {
        return Err("渲染已取消".into());
    }

    let t_voice = Instant::now();
    let mut voice = HumanVoice::new(FS, job.body.human_body(), 2);
    let explicit_curve = pitch_curve.segments.is_some();
    let first_hz = pitch_curve
        .sample_at(LEAD_IN_SEC)
        .unwrap_or_else(|| midi_to_hz(artic.first_midi));
    if explicit_curve {
        // 基底与手调都在同一条显式曲线上：去掉 score 的 F0/颤音手势，直接驱动 source.f0。
        // 这样屏幕上的金线就是送入声道的目标 F0（只差 3ms 滑音平滑常数）。
        let strip_vib = job.pitch_engine == PitchEngineKind::SteppedAutoTune;
        let gestures = strip_pitch_gestures(&artic.gestures, strip_vib);
        voice.schedule(&gestures);
        voice.set_source(&SourcePatch {
            f0: Some(first_hz),
            glide: Some(0.003),
            vibrato_depth: Some(0.0),
            drift: Some(0.0),
            voiced: Some(true),
            pressure: Some(9.0),
            tension: Some(0.55),
            ..Default::default()
        });
    } else {
        voice.schedule(&artic.gestures);
        voice.set_source(&SourcePatch {
            f0: Some(first_hz),
            vibrato_depth: Some(0.0),
            voiced: Some(true),
            pressure: Some(9.0),
            tension: Some(0.55),
            ..Default::default()
        });
        voice.bend = 1.0;
        voice.bend_glide = Some(0.005);
    }

    let total_samples = js_round(FS * (artic.end_sec + 0.4)) as usize;
    let mut out = vec![0.0f32; total_samples];
    for block in out.chunks_mut(64) {
        if cancel.load(Ordering::Relaxed) {
            return Err("渲染已取消".into());
        }
        if explicit_curve {
            if let Some(f0) = pitch_curve.sample_at(voice.clock) {
                voice.set_source(&SourcePatch::f0(f0));
            }
        } else {
            voice.bend = stage.bend_ratio_at(voice.clock);
        }
        voice.render(block);
    }
    let voice_ms = t_voice.elapsed().as_secs_f64() * 1000.0;
    let duration = out.len() as f64 / FS;

    let summary = format!(
        "试听 {duration:.1}s · {artic_status} · 音高 {pitch_ms:.0}ms · 声道 {voice_ms:.0}ms · 生效手调 {} 项",
        job.effective_human_count(),
    );

    Ok(PipelineOutput {
        samples: out,
        summary,
        cache,
        duration_sec: duration,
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

    fn base_job() -> RenderJob {
        RenderJob {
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
                    value_milli: -1200,
                },
                CurvePoint {
                    tick: 1620,
                    value_milli: 1500,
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
                    pitch,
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
                    value_milli: -250,
                },
                CurvePoint {
                    tick: 2880 + 240,
                    value_milli: 150,
                },
                CurvePoint {
                    tick: 2880 + 560,
                    value_milli: 450,
                },
                CurvePoint {
                    tick: 2880 + 840,
                    value_milli: 1050,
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
        let durs = planned_token_durations(
            &notes,
            480,
            112.0,
            VoiceBody::Female,
            &[("n_chuang".to_owned(), 0, 96)],
        )
        .unwrap();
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
        let durs_nuc = planned_token_durations(
            &notes,
            480,
            112.0,
            VoiceBody::Female,
            &[("n_chuang".to_owned(), onset_len as u64, 200)],
        )
        .unwrap();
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
        let durs_mel = planned_token_durations(
            &notes,
            480,
            112.0,
            VoiceBody::Female,
            &[("n_bian".to_owned(), 0, 120)],
        )
        .unwrap();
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
                pitch,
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

        // planned_token_timings 与音符拍点关系：声母 token 0 的区间在字首拍点之前。
        let notes = studio_notes();
        let tmap: std::collections::HashMap<_, _> =
            planned_token_timings(&notes, 480, 112.0, VoiceBody::Female, &[])
                .unwrap()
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
            planned_token_timings(&notes, 480, 112.0, VoiceBody::Female, &ov)
                .unwrap()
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
}
