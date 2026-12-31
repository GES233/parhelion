use std::collections::HashMap;

use crate::audio::{StereoPcm, UiSfxKind};
use crate::pipeline::{LEAD_IN_SEC, PipelineCache};
use crate::synth::SAMPLE_RATE;

use super::HeroSliceDef;

pub struct StereoSlice {
    pub start_sec: f64,
    pub pcm: StereoPcm,
    pub gain: f32,
}

pub struct SfxEvent {
    pub at_sec: f64,
    pub kind: UiSfxKind,
    pub gain: f32,
}

pub struct PlayheadSpan {
    pub start_sec: f64,
    pub beat_video_t: f64,
    pub end_sec: f64,
    pub tick_a: f64,
    pub tpqn: f64,
    pub bpm: f64,
}

impl PlayheadSpan {
    pub fn tick_at(&self, t: f64) -> Option<f64> {
        if t < self.start_sec || t > self.end_sec {
            return None;
        }
        if t <= self.beat_video_t {
            return Some(self.tick_a);
        }
        let beat_sec = 60.0 / self.bpm;
        Some(self.tick_a + (t - self.beat_video_t) * (self.tpqn / beat_sec))
    }
}

#[derive(Default)]
pub struct SequenceAudioBus {
    pub slices: Vec<StereoSlice>,
    pub sfx: Vec<SfxEvent>,
    pub clocks: Vec<PlayheadSpan>,
    pub master_cache: HashMap<String, StereoPcm>,
    pub pipeline_caches: HashMap<String, PipelineCache>,
}

pub fn slice_duration_sec(def: &HeroSliceDef, tpqn: u64, bpm: f64) -> f64 {
    let beat_sec = 60.0 / bpm;
    let t_a = LEAD_IN_SEC + (def.tick_a as f64 / tpqn as f64) * beat_sec;
    let t_b = LEAD_IN_SEC + (def.tick_b as f64 / tpqn as f64) * beat_sec;
    let src_start = (t_a - def.pre).max(0.0);
    (t_b + def.post) - src_start
}

pub fn slice_master_exact(
    master: &StereoPcm,
    tpqn: u64,
    bpm: f64,
    def: &HeroSliceDef,
) -> Result<(StereoPcm, f64), String> {
    let sr = SAMPLE_RATE as f64;
    let beat_sec = 60.0 / bpm;
    let t_a = LEAD_IN_SEC + (def.tick_a as f64 / tpqn as f64) * beat_sec;
    let t_b = LEAD_IN_SEC + (def.tick_b as f64 / tpqn as f64) * beat_sec;
    let src_start = (t_a - def.pre).max(0.0);
    let src_end = (t_b + def.post).min(master.duration_sec());
    if src_end <= t_a + 0.01 {
        return Err(format!(
            "母带长度 {} 不足以覆盖切片终点 {}（post={}）",
            master.duration_sec(),
            t_b,
            def.post
        ));
    }
    let i0 = (src_start * sr).round() as usize;
    let i1 = (src_end * sr).round() as usize;
    let i1 = i1.min(master.len()).max(i0);
    let pcm = StereoPcm {
        left: master.left[i0..i1].to_vec(),
        right: master.right[i0..i1].to_vec(),
    };
    let beat_sample_in_slice = (t_a * sr).round() - i0 as f64;
    let audio_lead = (beat_sample_in_slice / sr).max(0.0);
    Ok((pcm, audio_lead))
}
