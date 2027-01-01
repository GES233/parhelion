use super::*;
use std::sync::atomic::AtomicBool;

use crate::pipeline::{self, PipelineCache, RenderJob};
use crate::synth::SAMPLE_RATE;

impl CaptureRunner {
    pub(super) fn write_manifest_only(
        &self,
        dir: &std::path::Path,
        fps: u32,
        total_frames: u32,
        width: u32,
        height: u32,
        stdout_frames: bool,
    ) {
        let total_sec = total_frames as f64 / fps as f64;
        let manifest = json!({
            "kind": "parhelion-sequence-v1",
            "cut": self.mode_cut_name(),
            "fps": fps,
            "frames": total_frames,
            "width": width,
            "height": height,
            "stdout_frames": stdout_frames,
            "duration_sec": total_sec,
            "sample_rate": SAMPLE_RATE,
            "sim_only": self.sim_only,
            "frames_meta": self.entries,
        });
        write_json_file(&dir.join("manifest.json"), &manifest);
        eprintln!(
            "Parhelion sim-check complete: {} entries written to {}",
            self.entries.len(),
            dir.join("manifest.json").display()
        );
    }

    pub(super) fn finish_sequence(
        &self,
        dir: &std::path::Path,
        fps: u32,
        total_frames: u32,
        width: u32,
        height: u32,
        stdout_frames: &bool,
    ) {
        if self.entries.len() != total_frames as usize {
            eprintln!(
                "Sequence internal invariant broken: entries={} but total_frames={total_frames}",
                self.entries.len()
            );
            std::process::exit(10);
        }
        let total_sec = total_frames as f64 / fps as f64;
        let total_samples = (total_sec * SAMPLE_RATE as f64).round() as usize;
        let mut mix_l = vec![0.0f32; total_samples];
        let mut mix_r = vec![0.0f32; total_samples];
        let sr = SAMPLE_RATE as f64;

        // 1) 歌声切片（已经过主唱+和声+房间混响的统一母线，不在此处做逐段归一）
        for seg in &self.audio_bus.slices {
            let start_idx = (seg.start_sec * sr).round().max(0.0) as usize;
            if start_idx >= total_samples {
                continue;
            }
            let len = seg.pcm.len().min(total_samples - start_idx);
            let fade_in = (0.02 * sr) as usize;
            let fade_out = (0.11 * sr) as usize;
            for i in 0..len {
                let mut gain = seg.gain;
                if i < fade_in {
                    gain *= i as f32 / fade_in.max(1) as f32;
                }
                if i + fade_out >= len {
                    gain *= ((len - i) as f32 / fade_out.max(1) as f32).clamp(0.0, 1.0);
                }
                mix_l[start_idx + i] += seg.pcm.left[i] * gain;
                mix_r[start_idx + i] += seg.pcm.right[i] * gain;
            }
        }

        // 2) 连续低音量 Dadd9 暖 pad 底床（非歌声段消除数字死寂；歌声段自动压低 ~10dB 让位）
        let pad = crate::audio::synth_pad(&[146.83, 220.0, 329.63, 369.99], total_sec, 0.042);
        let mut target = vec![1.0f32; total_samples];
        for seg in &self.audio_bus.slices {
            let s0 = ((seg.start_sec - 0.18).max(0.0) * sr) as usize;
            let e0 = ((seg.start_sec + seg.pcm.duration_sec() + 0.35).min(total_sec) * sr) as usize;
            let end = e0.min(total_samples);
            for v in &mut target[s0.min(total_samples)..end] {
                *v = 0.30;
            }
        }
        // 箱式平滑过渡（0.22s 窗口 O(N) 运行和），避免底床电平阶跃。
        let win = ((0.22 * sr) as usize).max(2) | 1;
        let half = win / 2;
        let mut smooth = vec![1.0f32; total_samples];
        let mut sum = 0.0f64;
        let mut right_idx = 0usize;
        let mut left_idx = 0usize;
        for (i, slot) in smooth.iter_mut().enumerate().take(total_samples) {
            while right_idx < total_samples && right_idx <= i + half {
                sum += f64::from(target[right_idx]);
                right_idx += 1;
            }
            while left_idx < i.saturating_sub(half) && left_idx < total_samples {
                sum -= f64::from(target[left_idx]);
                left_idx += 1;
            }
            let cnt = (right_idx - left_idx).max(1) as f64;
            *slot = (sum / cnt) as f32;
        }
        for (((ml, mr), (pl, pr)), sm) in mix_l
            .iter_mut()
            .zip(mix_r.iter_mut())
            .zip(pad.left.iter().zip(&pad.right))
            .zip(smooth.iter())
        {
            *ml += pl * sm;
            *mr += pr * sm;
        }

        // 3) UI 音效（确定性合成）
        for ev in &self.audio_bus.sfx {
            let samples = crate::audio::synth_ui_sfx(ev.kind);
            let start = (ev.at_sec * sr).round().max(0.0) as usize;
            for (k, s) in samples.iter().enumerate() {
                let idx = start + k;
                if idx >= total_samples {
                    break;
                }
                // SFX 总线 0.55 倍：保留点击反馈存在感，避免语音中途音效突发掩蔽旁白。
                let sfx_g = s * ev.gain * 0.55;
                mix_l[idx] += sfx_g;
                mix_r[idx] += sfx_g;
            }
        }

        // 4) 结尾 1.15s 全曲余弦淡出（不硬切电闸）
        let fade_n = (1.15 * sr) as usize;
        if total_samples > fade_n {
            for k in 0..fade_n {
                let u = k as f32 / fade_n as f32;
                let g = (0.5 + 0.5 * (std::f32::consts::PI * u).cos()).max(0.0);
                let idx = total_samples - fade_n + k;
                mix_l[idx] *= g;
                mix_r[idx] *= g;
            }
        }

        let mut interleaved = Vec::with_capacity(total_samples * 2);
        for (l, r) in mix_l.iter().zip(&mix_r) {
            interleaved.push(*l);
            interleaved.push(*r);
        }
        let wav_path = dir.join("soundtrack.wav");
        if let Err(error) =
            crate::synth::write_wav_pcm16_channels(&wav_path, &interleaved, SAMPLE_RATE, 2)
        {
            eprintln!(
                "Failed to write soundtrack WAV {}: {error}",
                wav_path.display()
            );
            std::process::exit(5);
        }

        let manifest = json!({
            "kind": "parhelion-sequence-v1",
            "cut": self.mode_cut_name(),
            "fps": fps,
            "frames": total_frames,
            "width": width,
            "height": height,
            "stdout_frames": stdout_frames,
            "duration_sec": total_sec,
            "sample_rate": SAMPLE_RATE,
            "channels": 2,
            "soundtrack": wav_path,
            "frames_meta": self.entries,
        });
        write_json_file(&dir.join("manifest.json"), &manifest);
        eprintln!(
            "Parhelion sequence complete: {} frames, stereo soundtrack {}s at {}",
            total_frames,
            total_sec,
            wav_path.display()
        );
    }

    pub(super) fn schedule_audio(
        &mut self,
        id: &str,
        editor: &Editor,
        start_sec: f64,
        start_tick: u64,
        use_sec: f64,
    ) {
        if !self.rendered_audio_ids.insert(id.to_owned()) {
            return;
        }
        let snap = editor.controller.session.snapshot();
        let Some(track) = snap.track(&editor.editing.track) else {
            return;
        };
        let notes = track.notes.clone();
        let check = editor
            .controller
            .session
            .inspect_pins(&editor.editing.track, &editor.pin_host())
            .unwrap_or_default();
        let bpm = editor.playback_bpm();
        let base = RenderJob {
            graph: editor
                .controller
                .graph_for(track)
                .expect("recording graph must resolve"),
            notes: notes.clone(),
            tpqn: snap.timeline.tpqn,
            bpm,
            tempo: editor.playback_tempo_map_for(&snap, start_tick),
            body: editor.playback.voice_body,
            pitch_engine: editor.playback.pitch_engine,
            pitch_offsets: Vec::new(),
            score_pitches: Vec::new(),
            duration_overrides: Vec::new(),
            start_tick,
            port_deliveries: None,
        };
        let job = base.with_track_notes(notes, &check);
        let cancel = AtomicBool::new(false);
        match pipeline::run_pipeline(&job, PipelineCache::default(), &cancel) {
            Ok(out) => {
                let dur = out.duration_sec.min(use_sec);
                eprintln!(
                    "Rendered audio segment '{id}': {:.2}s PCM for {:.2}s window",
                    out.duration_sec, dur
                );
                self.audio_bus
                    .clocks
                    .push(super::super::hero::PlayheadSpan {
                        start_sec,
                        beat_video_t: start_sec + pipeline::LEAD_IN_SEC,
                        end_sec: start_sec + dur,
                        tick_a: start_tick as f64,
                        tpqn: snap.timeline.tpqn as f64,
                        bpm,
                    });
                self.audio_bus.slices.push(super::super::hero::StereoSlice {
                    start_sec,
                    pcm: crate::audio::StereoPcm {
                        left: out.samples.clone(),
                        right: out.samples,
                    },
                    gain: 1.0,
                });
            }
            Err(error) => {
                eprintln!("Audio segment '{id}' render failed: {error}");
                std::process::exit(7);
            }
        }
    }
}

pub(super) fn save_png(image: &egui::ColorImage, path: &std::path::Path) {
    let mut bytes = Vec::with_capacity(image.pixels.len() * 4);
    for p in &image.pixels {
        bytes.extend_from_slice(&p.to_srgba_unmultiplied());
    }
    if let Err(error) = image::save_buffer(
        path,
        &bytes,
        image.width() as u32,
        image.height() as u32,
        image::ColorType::Rgba8,
    ) {
        eprintln!("Failed to save PNG {}: {error}", path.display());
        std::process::exit(3);
    }
}

pub(super) fn write_json_file(path: &std::path::Path, value: &Value) {
    let text = serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".to_owned());
    if let Err(error) = std::fs::write(path, text) {
        eprintln!("Failed to write JSON {}: {error}", path.display());
        std::process::exit(4);
    }
}
