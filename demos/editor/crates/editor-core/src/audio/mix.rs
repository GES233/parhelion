//! 纯 Rust 离线多轨混音、轻房间混响与演示音轨底床/音效合成。
//! 所有函数都是确定性的：无随机全局状态、无 IO（WAV 写出在调用方）。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use parhelion_app::NoteView;

use crate::pipeline::{PipelineCache, RenderJob, run_pipeline};
use crate::synth::SAMPLE_RATE;

const SR: f64 = SAMPLE_RATE as f64;

#[derive(Clone, Debug, Default)]
pub struct StereoPcm {
    pub left: Vec<f32>,
    pub right: Vec<f32>,
}

impl StereoPcm {
    pub fn len(&self) -> usize {
        self.left.len().min(self.right.len())
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn duration_sec(&self) -> f64 {
        self.len() as f64 / SR
    }

    pub fn to_interleaved(&self) -> Vec<f32> {
        let n = self.len();
        let mut out = Vec::with_capacity(n * 2);
        for i in 0..n {
            out.push(self.left[i]);
            out.push(self.right[i]);
        }
        out
    }

    #[cfg(test)]
    pub fn peak(&self) -> f32 {
        self.left
            .iter()
            .chain(self.right.iter())
            .fold(0.0f32, |a, b| a.max(b.abs()))
    }

    pub fn soft_limit(&mut self) {
        for s in self.left.iter_mut().chain(self.right.iter_mut()) {
            *s = soft_clip(*s);
        }
    }
}

#[inline]
fn soft_clip(x: f32) -> f32 {
    if x.abs() <= 0.85 {
        x
    } else {
        let sign = x.signum();
        sign * (0.85 + 0.14 * ((x.abs() - 0.85) / 0.14).tanh())
    }
}

/// 将各轨 `run_pipeline` 的 mono PCM 按角色混成一条带轻空间感的立体声总线（未做逐段归一）。
pub fn render_tracks_stereo(
    jobs: &[(String, RenderJob)],
    caches: &mut HashMap<String, PipelineCache>,
    cancel: &AtomicBool,
) -> Result<(StereoPcm, String), String> {
    if jobs.is_empty() {
        return Err("没有可渲染的声乐轨".into());
    }
    struct RenderedPart {
        track_id: String,
        samples: Vec<f32>,
        human_count: usize,
    }
    let mut parts = Vec::with_capacity(jobs.len());
    let mut summary_last = String::new();
    for (track_id, job) in jobs {
        if cancel.load(Ordering::Relaxed) {
            return Err("渲染已取消".into());
        }
        let cache = caches.remove(track_id).unwrap_or_default();
        let out = run_pipeline(job, cache, cancel)?;
        caches.insert(track_id.clone(), out.cache.clone());
        summary_last = out.summary.clone();
        parts.push(RenderedPart {
            track_id: track_id.clone(),
            samples: out.samples,
            human_count: job.effective_human_count(),
        });
    }

    let total_len = parts.iter().map(|p| p.samples.len()).max().unwrap_or(0);
    let mut left = vec![0.0f32; total_len];
    let mut right = vec![0.0f32; total_len];
    let has_lead = parts.iter().any(|p| p.track_id == "lead");
    for p in &parts {
        let is_lead = p.track_id == "lead"
            || (!has_lead && parts.first().map(|f| &f.track_id) == Some(&p.track_id));
        if is_lead {
            for (i, &s) in p.samples.iter().enumerate() {
                left[i] += s * 0.82;
                right[i] += s * 0.82;
            }
        } else {
            // 和声低 ~7 dB，略偏左并以 9ms 右耳延迟拉宽空间，同时保持单声道可折叠。
            let gain = 0.42;
            let delay = (0.009 * SR) as usize;
            let (gl, gr) = (gain * 1.06, gain * 0.92);
            for (i, &s) in p.samples.iter().enumerate() {
                left[i] += s * gl;
                let r_idx_src = i.saturating_sub(delay);
                if i >= delay {
                    right[r_idx_src] += s * gr;
                }
            }
        }
    }
    let mut out = StereoPcm { left, right };
    apply_room_reverb(&mut out, 0.14);
    out.soft_limit();
    let track_count = parts.len();
    let total_human: usize = parts.iter().map(|p| p.human_count).sum();
    let summary = format!(
        "Chimera 合成完成 · {track_count} 条声乐轨同时发声（含和声）· 生效手调 {total_human} 项 · {summary_last}"
    );
    Ok((out, summary))
}

struct Comb {
    buf: Vec<f32>,
    idx: usize,
    store: f32,
    feedback: f32,
    damp: f32,
}

impl Comb {
    fn new(len: usize, feedback: f32, damp: f32) -> Self {
        Self {
            buf: vec![0.0; len],
            idx: 0,
            store: 0.0,
            feedback,
            damp,
        }
    }

    #[inline]
    fn step(&mut self, x: f32) -> f32 {
        let out = self.buf[self.idx];
        self.store = out * (1.0 - self.damp) + self.store * self.damp;
        self.buf[self.idx] = x + self.store * self.feedback;
        self.idx += 1;
        if self.idx >= self.buf.len() {
            self.idx = 0;
        }
        out
    }
}

struct Allpass {
    buf: Vec<f32>,
    idx: usize,
    g: f32,
}

impl Allpass {
    fn new(len: usize, g: f32) -> Self {
        Self {
            buf: vec![0.0; len],
            idx: 0,
            g,
        }
    }

    #[inline]
    fn step(&mut self, x: f32) -> f32 {
        let b = self.buf[self.idx];
        let out = -x + b;
        self.buf[self.idx] = x + b * self.g;
        self.idx += 1;
        if self.idx >= self.buf.len() {
            self.idx = 0;
        }
        out
    }
}

/// 轻量 Schroeder 立体声房间混响（湿声很低，不改变辅音清晰度与基频测量）。
pub fn apply_room_reverb(pcm: &mut StereoPcm, wet: f32) {
    let n = pcm.len();
    let run = |input: &[f32], offset: usize| -> Vec<f32> {
        let comb_lens = [1429 + offset, 1783 + offset, 1979 + offset, 2111 + offset];
        let mut combs: Vec<Comb> = comb_lens
            .iter()
            .map(|&l| Comb::new(l, 0.80, 0.32))
            .collect();
        let mut ap1 = Allpass::new(347 + offset / 3, 0.5);
        let mut ap2 = Allpass::new(113 + offset / 5, 0.5);
        let mut out = Vec::with_capacity(input.len());
        for &x in input {
            let mut s = 0.0;
            for c in &mut combs {
                s += c.step(x * 0.25);
            }
            out.push(ap2.step(ap1.step(s)));
        }
        out
    };
    let wl = run(&pcm.left, 0);
    let wr = run(&pcm.right, 23);
    for i in 0..n {
        pcm.left[i] += wl[i] * wet;
        pcm.right[i] += wr[i] * wet;
    }
}

/// 温暖低音量的合成 pad 底床（用于非试听段落消除数字死寂，电平远低于歌声与旁白）。
#[cfg(feature = "demo-harness")]
pub fn synth_pad(freqs: &[f64], dur_sec: f64, amp: f32) -> StereoPcm {
    let n = (dur_sec * SR).round() as usize;
    let mut left = vec![0.0f32; n];
    let mut right = vec![0.0f32; n];
    let mut lp_l = 0.0f32;
    let mut lp_r = 0.0f32;
    let alpha = 1.0 - (-2.0 * std::f32::consts::PI * 900.0 / SR as f32).exp();
    let attack = (0.7 * SR) as usize;
    let release = (1.1 * SR) as usize;
    for i in 0..n {
        let t = i as f64 / SR;
        let env = if i < attack {
            0.5 - 0.5 * (std::f32::consts::PI * (i as f32 / attack.max(1) as f32)).cos()
        } else if i + release >= n {
            let r = (n - i) as f32 / release.max(1) as f32;
            0.5 - 0.5 * (std::f32::consts::PI * r).cos()
        } else {
            1.0
        };
        let env = env.clamp(0.0, 1.0);
        let mut sl = 0.0f64;
        let mut sr = 0.0f64;
        for (k, &f) in freqs.iter().enumerate() {
            let ph_off = k as f64 * 1.3;
            // 基波 + 轻微二次泛音，左右声道 0.22Hz 微失谐产生宽而稳的合唱感。
            let l = (2.0 * std::f64::consts::PI * f * t + ph_off).sin()
                + 0.22 * (2.0 * std::f64::consts::PI * (2.0 * f) * t + ph_off).sin();
            let r = (2.0 * std::f64::consts::PI * (f + 0.22) * t + ph_off + 0.5).sin()
                + 0.22 * (2.0 * std::f64::consts::PI * (2.0 * f + 0.44) * t + ph_off).sin();
            sl += l / freqs.len() as f64;
            sr += r / freqs.len() as f64;
        }
        lp_l += alpha * (sl as f32 - lp_l);
        lp_r += alpha * (sr as f32 - lp_r);
        left[i] = lp_l * env * amp;
        right[i] = lp_r * env * amp;
    }
    StereoPcm { left, right }
}

#[cfg(feature = "demo-harness")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UiSfxKind {
    Tick,
    Snap,
    Slice,
    Merge,
    Chime,
    Warn,
    Rewind,
    Whoosh,
}

#[cfg(feature = "demo-harness")]
struct Lcg(u64);

#[cfg(feature = "demo-harness")]
impl Lcg {
    fn next_unit(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (((self.0 >> 33) as u32) as f32 / u32::MAX as f32) * 2.0 - 1.0
    }
}

/// 克制的界面反馈音效（供分镜关键动作使用，时长 0.03s–0.55s）。
#[cfg(feature = "demo-harness")]
pub fn synth_ui_sfx(kind: UiSfxKind) -> Vec<f32> {
    let mut rng = Lcg(0x9E3779B97F4A7C15);
    match kind {
        UiSfxKind::Tick => {
            let n = (0.028 * SR) as usize;
            (0..n)
                .map(|i| {
                    let t = i as f64 / SR;
                    let env = (-t / 0.004).exp() as f32;
                    ((2.0 * std::f64::consts::PI * 1500.0 * t).sin() as f32) * env * 0.35
                })
                .collect()
        }
        UiSfxKind::Snap => {
            let n = (0.06 * SR) as usize;
            let mut phase = 0.0f64;
            (0..n)
                .map(|i| {
                    let f = 1150.0 - 650.0 * (i as f64 / n as f64);
                    phase += 2.0 * std::f64::consts::PI * f / SR;
                    let t = i as f64 / SR;
                    let env = (-t / 0.016).exp() as f32;
                    (phase.sin() as f32) * env * 0.4
                })
                .collect()
        }
        UiSfxKind::Slice => {
            let n = (0.11 * SR) as usize;
            let mut lp = 0.0f32;
            (0..n)
                .map(|i| {
                    let t = i as f64 / SR;
                    let nz = rng.next_unit();
                    lp += 0.35 * (nz - lp);
                    let burst = (nz * 0.6 + lp * 0.8) * (-t / 0.009).exp() as f32;
                    let ring = (2.0 * std::f64::consts::PI * 2350.0 * t).sin() as f32
                        * (-t / 0.03).exp() as f32
                        * 0.35;
                    (burst + ring) * 0.5
                })
                .collect()
        }
        UiSfxKind::Merge => {
            let n = (0.14 * SR) as usize;
            let mut phase = 0.0f64;
            (0..n)
                .map(|i| {
                    let x = i as f64 / n as f64;
                    let f = 520.0 + 320.0 * (1.0 - x) * (1.0 - x);
                    phase += 2.0 * std::f64::consts::PI * f / SR;
                    let env = ((x * std::f64::consts::PI).sin() * (-x * 2.2).exp()) as f32;
                    (phase.sin() as f32) * env * 0.35
                })
                .collect()
        }
        UiSfxKind::Chime => {
            // 两音上行暖铃（D5 → A5），带二次泛音，0.5s 自然衰减。
            let n = (0.52 * SR) as usize;
            (0..n)
                .map(|i| {
                    let t = i as f64 / SR;
                    let note = |t0: f64, f: f64| -> f32 {
                        if t < t0 {
                            0.0
                        } else {
                            let u = t - t0;
                            ((2.0 * std::f64::consts::PI * f * u).sin()
                                + 0.3 * (2.0 * std::f64::consts::PI * 2.0 * f * u).sin())
                                as f32
                                * (-u / 0.16).exp() as f32
                        }
                    };
                    (note(0.0, 587.33) * 0.8 + note(0.075, 880.0) * 0.9) * 0.32
                })
                .collect()
        }
        UiSfxKind::Warn => {
            let n = (0.28 * SR) as usize;
            (0..n)
                .map(|i| {
                    let t = i as f64 / SR;
                    let s1 = if t < 0.09 {
                        (2.0 * std::f64::consts::PI * 392.0 * t).sin() as f32
                            * (-t / 0.07).exp() as f32
                    } else {
                        0.0
                    };
                    let u2 = (t - 0.08).max(0.0);
                    let s2 = if t >= 0.08 {
                        (2.0 * std::f64::consts::PI * 329.63 * u2).sin() as f32
                            * (-u2 / 0.08).exp() as f32
                    } else {
                        0.0
                    };
                    (s1 + s2) * 0.32
                })
                .collect()
        }
        UiSfxKind::Rewind => {
            let n = (0.22 * SR) as usize;
            let mut lp = 0.0f32;
            (0..n)
                .map(|i| {
                    let x = i as f64 / n as f64;
                    let coeff = 0.08 + 0.35 * x as f32;
                    lp += coeff * (rng.next_unit() - lp);
                    let env = (1.0 - x as f32) * (x as f32 * std::f32::consts::PI).sin().max(0.0);
                    lp * env * 1.4
                })
                .collect()
        }
        UiSfxKind::Whoosh => {
            let n = (0.55 * SR) as usize;
            let mut lp = 0.0f32;
            (0..n)
                .map(|i| {
                    let x = i as f64 / n as f64;
                    let coeff = (0.06 + 0.18 * (x * std::f64::consts::PI).sin()) as f32;
                    lp += coeff * (rng.next_unit() - lp);
                    let env = ((x * std::f64::consts::PI).sin().powi(2)) as f32;
                    lp * env * 1.2
                })
                .collect()
        }
    }
}

/// 便利函数：为一组音符快照与各自检查报告构造 `RenderJob`。
pub fn job_for_track(
    notes: &[NoteView],
    check: &parhelion_app::PinCheckReport,
    tpqn: u64,
    bpm: f64,
    body: crate::synth::VoiceBody,
    engine: crate::pipeline::PitchEngineKind,
    start_tick: u64,
) -> RenderJob {
    let base = RenderJob {
        graph: None,
        notes: notes.to_vec(),
        tpqn,
        bpm,
        tempo: crate::RenderTempoMap::constant(tpqn, bpm, start_tick),
        body,
        pitch_engine: engine,
        pitch_offsets: Vec::new(),
        score_pitches: Vec::new(),
        duration_overrides: Vec::new(),
        start_tick,
        port_deliveries: None,
    };
    base.with_track_notes(notes.to_vec(), check)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::phonetics::note_tokens;
    use crate::pipeline::PitchEngineKind;
    use parhelion_app::NoteContent;

    fn mk_note(id: &str, lyric: &str, s: u64, e: u64, pitch: i64, mel: bool) -> NoteView {
        NoteView {
            id: id.to_owned(),
            start_tick: s,
            end_tick: e,
            content: NoteContent {
                pitch: pitch.into(),
                lyric: Some(lyric.to_owned()),
                explicit_phonemes: None,
                melisma_flag: mel,
            },
        }
    }

    fn goertzel_power(samples: &[f32], start: usize, len: usize, freq: f64) -> f64 {
        let end = (start + len).min(samples.len());
        let mut s1 = 0.0f64;
        let mut s2 = 0.0f64;
        let coeff = 2.0 * (2.0 * std::f64::consts::PI * freq / SR).cos();
        for sample in &samples[start..end] {
            let s0 = f64::from(*sample) + coeff * s1 - s2;
            s2 = s1;
            s1 = s0;
        }
        s1 * s1 + s2 * s2 - coeff * s1 * s2
    }

    #[test]
    fn harmony_and_slice_boundaries_are_real() {
        let lead = vec![
            mk_note("n_feng", "风", 0, 480, 62, false),
            mk_note("n_chui", "吹", 480, 960, 64, false),
            mk_note("n_guo", "过", 960, 1200, 66, false),
            mk_note("n_chuang", "窗", 1200, 1680, 69, false),
            mk_note("n_bian", "边", 1920, 2400, 67, false),
            mk_note("n_de", "的", 2400, 2880, 64, false),
            mk_note("n_yun", "云", 2880, 3840, 62, false),
        ];
        let harmony = vec![
            mk_note("h_pad1", "啊", 0, 1680, 57, false),
            mk_note("h_pad2", "啊", 1920, 3840, 50, false),
        ];
        let tpqn = 480u64;
        let bpm = 112.0f64;
        let beat_sec = 60.0 / bpm;
        let t_of = |tick: f64| crate::pipeline::LEAD_IN_SEC + tick / tpqn as f64 * beat_sec;

        let mk_jobs = |with_harmony: bool| -> Vec<(String, RenderJob)> {
            let mut lead_job = RenderJob {
                graph: None,
                notes: lead.clone(),
                tpqn,
                bpm,
                tempo: crate::RenderTempoMap::constant(tpqn, bpm, 0),
                body: crate::synth::VoiceBody::Female,
                pitch_engine: PitchEngineKind::Portamento,
                pitch_offsets: vec![(
                    "n_yun".to_owned(),
                    vec![
                        parhelion_app::CurvePoint {
                            tick: 2880 + 48,
                            value: crate::pitch_support::offset_value_milli(-250),
                        },
                        parhelion_app::CurvePoint {
                            tick: 2880 + 240,
                            value: crate::pitch_support::offset_value_milli(150),
                        },
                        parhelion_app::CurvePoint {
                            tick: 2880 + 560,
                            value: crate::pitch_support::offset_value_milli(450),
                        },
                        parhelion_app::CurvePoint {
                            tick: 2880 + 840,
                            value: crate::pitch_support::offset_value_milli(1050),
                        },
                    ],
                )],
                score_pitches: Vec::new(),
                duration_overrides: vec![("n_chuang".to_owned(), 0, 108)],
                start_tick: 0,
                port_deliveries: None,
            };
            let _ = &mut lead_job;
            let mut jobs = vec![("lead".to_owned(), lead_job)];
            if with_harmony {
                jobs.push((
                    "harmony".to_owned(),
                    RenderJob {
                        graph: None,
                        notes: harmony.clone(),
                        tpqn,
                        bpm,
                        tempo: crate::RenderTempoMap::constant(tpqn, bpm, 0),
                        body: crate::synth::VoiceBody::Female,
                        pitch_engine: PitchEngineKind::Portamento,
                        pitch_offsets: Vec::new(),
                        score_pitches: Vec::new(),
                        duration_overrides: Vec::new(),
                        start_tick: 0,
                        port_deliveries: None,
                    },
                ));
            }
            jobs
        };

        let cancel = AtomicBool::new(false);
        let mut caches = HashMap::new();
        let (mix_st, _) = render_tracks_stereo(&mk_jobs(true), &mut caches, &cancel).unwrap();
        let mut caches2 = HashMap::new();
        let (mix_lead_only, _) =
            render_tracks_stereo(&mk_jobs(false), &mut caches2, &cancel).unwrap();

        assert_eq!(mix_st.left.len(), mix_st.right.len());
        assert_ne!(
            mix_st.left, mix_st.right,
            "stereo channels should differ (harmony Haas + reverb)"
        );
        let dur = mix_st.duration_sec();
        eprintln!(
            "master dur={dur:.3}s, t(3840)={:.3}s, lead peak={:.3}, stereo peak={:.3}",
            t_of(3840.0),
            mix_st.peak(),
            mix_st.peak()
        );
        assert!(
            dur > t_of(3840.0) + 0.25,
            "master tail shorter than expected: {dur}"
        );

        // 和声 A3 220Hz 基频功率（lead 最低音 MIDI 62=D4 293.7Hz，基频不在 220Hz）
        let win = (0.6 * SR) as usize;
        let p_with = goertzel_power(&mix_st.left, (t_of(300.0) * SR) as usize, win, 220.0);
        let p_lead = goertzel_power(&mix_lead_only.left, (t_of(300.0) * SR) as usize, win, 220.0);
        eprintln!(
            "Goertzel 220Hz power with harmony={p_with:.4}, lead-only={p_lead:.4}, ratio={:.1}",
            p_with / p_lead.max(1e-12)
        );
        assert!(
            p_with > p_lead * 5.0,
            "harmony A3 fundamental not clearly present!"
        );

        // 换气休止切口候选区间 RMS（tick 1720..1840）
        for &tk in &[
            1560.0, 1600.0, 1640.0, 1680.0, 1700.0, 1720.0, 1750.0, 1780.0, 1800.0, 1820.0,
        ] {
            let s0 = (t_of(tk) * SR) as usize;
            let w = (0.025 * SR) as usize;
            let rms = (mix_st.left[s0..s0 + w]
                .iter()
                .map(|x| (*x as f64) * (*x as f64))
                .sum::<f64>()
                / w as f64)
                .sqrt();
            eprintln!(
                "RMS near tick {tk}: {rms:.5} ({:.1} dBFS)",
                20.0 * rms.max(1e-9).log10()
            );
        }
        let _ = note_tokens;
    }
}
