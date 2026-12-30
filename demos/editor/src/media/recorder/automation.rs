//! 确定性截图画廊与连续帧序列渲染器（仅由命令行参数显式启用）。
//!
//! 协议要点：任意时刻最多一帧截图在途。收到 OpenGL framebuffer 回读的
//! `Event::Screenshot` 后先编码/发出该帧，再把模拟时钟推进到下一帧并渲染下一帧。
//! 因此视频帧数严格等于脚本帧数、顺序严格递增、与机器墙钟快慢无关。
//!
//! 音频也不走声卡实时时钟：每段试听从当时真实 `SvsSession` 快照与检查 lowering 同步调用
//! `run_pipeline` 生成 PCM，按精确 `start_sec` 放进统一 48kHz 音轨；画面播放头使用同一时钟。

use std::collections::BTreeSet;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use eframe::egui::{self, Pos2};
use serde_json::{Value, json};

use crate::{
    BottomLane, DemoScene, Editor, ExplainAnim, InspectorTab, ToolMode,
    pipeline::{self, PipelineCache, RenderJob},
    synth::SAMPLE_RATE,
};

const GALLERY_NAMES: [&str; 16] = [
    "01_studio_main_pitch",
    "02_studio_phoneme_duration_lane",
    "03_draw_pitch_tool_active",
    "04_stale_draft_input_preserved",
    "05_split_preflight_banner",
    "06_split_right_half_melisma",
    "07_merged_conflict_receipt_hero",
    "08_redirect_explain_animation_mid",
    "09_after_repatch_healed_receipt",
    "10_undo_repatch_restores_conflict",
    "11_out_of_range_degrade_ghost",
    "12_all_degraded_zero_edge_verified",
    "13_explicit_rescale_recovers_curve",
    "14_follow_partial_per_pin_effective",
    "15_time_machine_readonly_preview",
    "16_presets_pin_cards_developer_diag",
];

const MOTION_DURATION_SEC: f64 = 12.8;

enum CaptureMode {
    Gallery {
        dir: PathBuf,
    },
    Sequence {
        cut: String,
        dir: PathBuf,
        fps: u32,
        total_frames: u32,
        stdout_frames: bool,
    },
}

pub struct CaptureRunner {
    mode: CaptureMode,
    frame: u32,
    awaiting: bool,
    shot_pass: u32,
    shot_applied: bool,
    seq_frame_ready: bool,
    entries: Vec<Value>,
    audio_bus: super::hero::SequenceAudioBus,
    hero: Option<super::hero::HeroDirector>,
    rendered_audio_ids: BTreeSet<String>,
    last_size: [u32; 2],
    sim_only: bool,
    sim_audio: bool,
}

pub fn initial_scene_from_args(args: &[String]) -> Option<DemoScene> {
    let idx = args.iter().position(|a| a == "--scene")?;
    let name = args.get(idx + 1).map(String::as_str).unwrap_or("studio");
    match name {
        "studio" => Some(DemoScene::Studio),
        "follow" => Some(DemoScene::Follow),
        "split_merge" | "split-merge" => Some(DemoScene::SplitMerge),
        "out_of_range" | "out-of-range" => Some(DemoScene::OutOfRange),
        _ => None,
    }
}

impl CaptureRunner {
    pub fn from_args(args: &[String]) -> Option<Self> {
        let dir_flag = |flag: &str| -> Option<PathBuf> {
            args.iter()
                .position(|a| a == flag)
                .and_then(|i| args.get(i + 1))
                .map(PathBuf::from)
        };
        let fps = args
            .iter()
            .position(|a| a == "--fps")
            .and_then(|i| args.get(i + 1))
            .and_then(|s| s.parse::<u32>().ok())
            .filter(|f| *f > 0)
            .unwrap_or(30);
        let stdout_frames = args.iter().any(|a| a == "--stdout-frames");

        let mut hero_director: Option<super::hero::HeroDirector> = None;
        let mode = if let Some(dir) = dir_flag("--gallery") {
            CaptureMode::Gallery { dir }
        } else if let Some(cut_idx) = args.iter().position(|a| a == "--sequence") {
            let cut = args
                .get(cut_idx + 1)
                .cloned()
                .unwrap_or_else(|| "hero".to_owned());
            let dir = dir_flag("--out-dir").unwrap_or_else(|| PathBuf::from("parhelion-frames"));
            let duration = match cut.as_str() {
                "motion_check" => MOTION_DURATION_SEC,
                _ => {
                    let tl_path = dir_flag("--hero-timeline")
                        .or_else(|| std::env::var_os("PARHELION_HERO_TIMELINE").map(PathBuf::from))
                        .unwrap_or_else(|| PathBuf::from("hero_timeline.json"));
                    let text = std::fs::read_to_string(&tl_path).unwrap_or_else(|e| {
                        eprintln!("Cannot read --hero-timeline {}: {e}", tl_path.display());
                        std::process::exit(2);
                    });
                    let tl: super::hero::HeroTimeline =
                        serde_json::from_str(&text).unwrap_or_else(|e| {
                            eprintln!("Invalid hero timeline JSON {}: {e}", tl_path.display());
                            std::process::exit(2);
                        });
                    let d = tl.duration_sec;
                    hero_director = Some(super::hero::HeroDirector::from_timeline(tl, fps));
                    d
                }
            };
            let total_frames = (duration * fps as f64).ceil() as u32;
            CaptureMode::Sequence {
                cut,
                dir,
                fps,
                total_frames,
                stdout_frames,
            }
        } else {
            return None;
        };

        if let Err(error) = std::fs::create_dir_all(match &mode {
            CaptureMode::Gallery { dir } => dir,
            CaptureMode::Sequence { dir, .. } => dir,
        }) {
            eprintln!("Parhelion capture: cannot create output dir: {error}");
            std::process::exit(2);
        }

        Some(Self {
            mode,
            frame: 0,
            awaiting: false,
            shot_pass: 0,
            shot_applied: false,
            seq_frame_ready: false,
            entries: Vec::new(),
            audio_bus: super::hero::SequenceAudioBus::default(),
            hero: hero_director,
            rendered_audio_ids: BTreeSet::new(),
            last_size: [0, 0],
            sim_only: args.iter().any(|a| a == "--sim-check"),
            sim_audio: args.iter().any(|a| a == "--sim-audio"),
        })
    }

    pub fn drives_simulation(&self) -> bool {
        true
    }

    pub fn is_sequence(&self) -> bool {
        matches!(self.mode, CaptureMode::Sequence { .. })
    }

    pub fn process_before_ui(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        let events = ctx.input(|i| i.events.clone());
        for event in events {
            if let egui::Event::Screenshot {
                image, user_data, ..
            } = event
            {
                if !self.awaiting {
                    continue;
                }
                let tag_ok = user_data
                    .data
                    .as_ref()
                    .and_then(|d| d.downcast_ref::<u32>())
                    .is_some_and(|tag| *tag == self.frame);
                if !tag_ok {
                    continue;
                }
                self.handle_screenshot(image.as_ref(), ctx);
                if !self.awaiting {
                    break;
                }
            }
        }

        if !self.awaiting {
            match &self.mode {
                CaptureMode::Gallery { .. } => {
                    if !self.shot_applied {
                        self.apply_gallery_shot(self.frame as usize, ctx, editor);
                        editor.refresh_caches();
                        self.assert_gallery_invariants(self.frame as usize, editor);
                        let check = editor.cache.check_cache.clone().unwrap_or_default();
                        self.entries.push(json!({
                            "index": self.frame,
                            "name": GALLERY_NAMES.get(self.frame as usize).copied().unwrap_or("unknown"),
                            "history_pin": editor.controller.session.history_pin().value(),
                            "track_passed": check.track_passed,
                            "pins_total": check.pins.len(),
                            "pins_effective": check.effective_count(),
                            "kernel_probe_issues": check.kernel_probe_issues,
                        }));
                        self.shot_applied = true;
                    }
                }
                CaptureMode::Sequence { cut, fps, .. } => {
                    if !self.seq_frame_ready {
                        // 尺寸尚未收敛到目标 1920×1080 对应逻辑尺寸时先不发脚本，防止首帧在错误宽度上排程。
                        let ppp = ctx.pixels_per_point();
                        let target_logical = egui::Vec2::new(1920.0 / ppp, 1080.0 / ppp);
                        if (ctx.screen_rect().size() - target_logical).length() > 0.5 {
                            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(target_logical));
                            ctx.request_repaint();
                            return;
                        }
                        let fps = *fps;
                        let t = self.frame as f64 / fps as f64;
                        editor.guide.sim_time_override = Some(t);
                        let cut_name = cut.clone();
                        self.apply_sequence_frame(&cut_name, self.frame, fps, t, ctx, editor);
                        editor.refresh_caches();
                        let check = editor.cache.check_cache.clone().unwrap_or_default();
                        let screen = ctx.screen_rect();
                        let center_area = eframe::egui::Rect::from_min_max(
                            eframe::egui::Pos2::new(214.0, 56.0),
                            eframe::egui::Pos2::new(screen.right() - 340.0, screen.bottom() - 62.0),
                        );
                        let wl = crate::roll::compute_workspace_layout(
                            center_area,
                            editor.panels.show_bottom(),
                            editor.view.lane_height,
                        );
                        self.entries.push(json!({
                            "frame": self.frame,
                            "t_sec": (t * 1000.0).round() / 1000.0,
                            "caption": editor.guide.capture_caption,
                            "history_pin": editor.controller.session.history_pin().value(),
                            "track_passed": check.track_passed,
                            "pins_effective": check.effective_count(),
                            "pins_total": check.pins.len(),
                            "virtual_playhead_tick": editor.guide.virtual_playhead_tick,
                            "roll_top": wl.roll_rect.min.y,
                            "roll_bottom": wl.roll_rect.max.y,
                            "row_h": wl.row_h,
                        }));
                        self.seq_frame_ready = true;
                    }
                }
            }
        }
    }

    pub fn after_ui_rendered(&mut self, ctx: &egui::Context) {
        if self.sim_only {
            if let CaptureMode::Sequence {
                fps,
                total_frames,
                stdout_frames,
                dir,
                ..
            } = &self.mode
            {
                if !self.seq_frame_ready {
                    // 本帧未运行脚本（例如尺寸尚未收敛），直接请求重绘等待收敛，不推进逻辑帧。
                    ctx.request_repaint();
                    return;
                }
                self.frame += 1;
                self.seq_frame_ready = false;
                self.awaiting = false;
                if self.frame >= *total_frames {
                    if self.sim_audio {
                        self.finish_sequence(dir, *fps, *total_frames, 1920, 1080, stdout_frames);
                    } else {
                        self.write_manifest_only(
                            dir,
                            *fps,
                            *total_frames,
                            1920,
                            1080,
                            *stdout_frames,
                        );
                    }
                    std::process::exit(0);
                }
            }
            ctx.request_repaint();
            return;
        }
        if !self.awaiting {
            // 物理帧缓冲精确对齐 1920×1080；窗口尺寸尚未收敛时不发截图、不推进状态。
            let ppp = ctx.pixels_per_point();
            let target_logical = egui::Vec2::new(1920.0 / ppp, 1080.0 / ppp);
            let current_logical = ctx.screen_rect().size();
            if (current_logical - target_logical).length() > 0.5 {
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(0.0, 0.0)));
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(target_logical));
                ctx.request_repaint();
                return;
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::new(
                self.frame,
            )));
            self.awaiting = true;
        }
        ctx.request_repaint();
    }

    fn handle_screenshot(&mut self, image: &egui::ColorImage, _ctx: &egui::Context) {
        let width = image.width() as u32;
        let height = image.height() as u32;
        self.last_size = [width, height];

        match &self.mode {
            CaptureMode::Gallery { dir } => {
                if width != 1920 || height != 1080 {
                    // 系统窗口尺寸变化途中的迟到截图直接丢弃，下一帧尺寸收敛后重拍同一逻辑状态。
                    eprintln!(
                        "Drop transitional gallery screenshot {width}x{height} (await resize)"
                    );
                    self.awaiting = false;
                    return;
                }
                if self.shot_pass == 0 {
                    // 第一遍丢弃，第二遍再保存，确保纹理/字体/布局缓存完全稳定。
                    self.shot_pass = 1;
                    self.awaiting = false;
                    return;
                }
                let name = GALLERY_NAMES
                    .get(self.frame as usize)
                    .copied()
                    .unwrap_or("shot");
                let path = dir.join(format!("{name}.png"));
                save_png(image, &path);
                self.frame += 1;
                self.shot_pass = 0;
                self.shot_applied = false;
                self.awaiting = false;
                if self.frame as usize >= GALLERY_NAMES.len() {
                    let manifest = json!({
                        "kind": "parhelion-gallery-v1",
                        "width": width,
                        "height": height,
                        "count": self.entries.len(),
                        "shots": self.entries,
                    });
                    write_json_file(&dir.join("manifest.json"), &manifest);
                    eprintln!(
                        "Parhelion gallery complete: {} PNGs in {}",
                        self.entries.len(),
                        dir.display()
                    );
                    std::process::exit(0);
                }
            }
            CaptureMode::Sequence {
                dir,
                fps,
                total_frames,
                stdout_frames,
                cut,
            } => {
                if width != 1920 || height != 1080 {
                    // 不推进 self.frame、不重置 seq_frame_ready：同一逻辑帧只执行一次脚本动作，
                    // 尺寸恢复后重拍并只产出这一帧。
                    eprintln!(
                        "Drop transitional sequence screenshot {width}x{height} at frame {}",
                        self.frame
                    );
                    self.awaiting = false;
                    return;
                }
                if *stdout_frames {
                    // 走 stdout 二进制分帧给 Python -> ffmpeg；GUI 不写帧盘。
                    let mut bytes = Vec::with_capacity(image.pixels.len() * 4);
                    for p in &image.pixels {
                        bytes.extend_from_slice(&p.to_srgba_unmultiplied());
                    }
                    let mut out = std::io::stdout().lock();
                    out.write_all(b"PHF1").unwrap_or_else(|e| {
                        eprintln!("stdout frame header write failed: {e}");
                        std::process::exit(6);
                    });
                    out.write_all(&width.to_le_bytes()).unwrap();
                    out.write_all(&height.to_le_bytes()).unwrap();
                    out.write_all(&self.frame.to_le_bytes()).unwrap();
                    out.write_all(&bytes).unwrap_or_else(|e| {
                        eprintln!("stdout frame body write failed: {e}");
                        std::process::exit(6);
                    });
                    out.flush().unwrap();
                } else {
                    let path = dir.join(format!("frame_{:05}.png", self.frame));
                    save_png(image, &path);
                }

                self.frame += 1;
                self.seq_frame_ready = false;
                self.awaiting = false;
                if self.frame.is_multiple_of(fps * 2) {
                    eprintln!(
                        "Parhelion sequence '{cut}': {}/{} frames captured",
                        self.frame, total_frames
                    );
                }
                if self.frame >= *total_frames {
                    self.finish_sequence(dir, *fps, *total_frames, width, height, stdout_frames);
                    std::process::exit(0);
                }
            }
        }
    }

    fn write_manifest_only(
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

    fn finish_sequence(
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

    /// 在 raw_input_hook 中精确预演紧随其后的 process_before_ui 的截图消费逻辑，
    /// 只有本 pass 确实会执行脚本步骤 script_f 时才把 script_f 的输入事件放进 RawInput，
    /// 保证事件与该逻辑帧的 egui 输入/绘制一一对应（不受截图等待 pass 干扰、不重拍重复注入）。
    pub fn inject_hero_input(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        let CaptureMode::Sequence { fps, .. } = &self.mode else {
            return;
        };
        if self.hero.is_none() {
            return;
        }
        let fps_f = *fps as f64;
        let ppp = ctx.pixels_per_point();
        let target_logical = egui::Vec2::new(1920.0 / ppp, 1080.0 / ppp);

        let mut sim_frame = self.frame;
        let mut sim_awaiting = self.awaiting;
        let mut sim_ready = self.seq_frame_ready;

        for ev in &raw_input.events {
            if let egui::Event::Screenshot {
                image, user_data, ..
            } = ev
            {
                if !sim_awaiting {
                    continue;
                }
                let tag_ok = user_data
                    .data
                    .as_ref()
                    .and_then(|d| d.downcast_ref::<u32>())
                    .is_some_and(|tag| *tag == sim_frame);
                if !tag_ok {
                    continue;
                }
                // 对应 handle_screenshot 在 Sequence 分支的状态迁移
                let ok_size = (image.width() as u32) == 1920 && (image.height() as u32) == 1080;
                if ok_size {
                    sim_frame += 1;
                    sim_ready = false;
                    sim_awaiting = false;
                } else {
                    sim_awaiting = false;
                }
                if !sim_awaiting {
                    break;
                }
            }
        }

        let will_run_script = !sim_awaiting && !sim_ready;
        if will_run_script {
            // 本 pass 的 screen_rect 将由 process_before_ui 再校验一次（与 pass_rect 同源）
            let pass_rect = raw_input.screen_rect.unwrap_or_else(|| ctx.screen_rect());
            let size_ok = (pass_rect.size() - target_logical).length() <= 0.5;
            if size_ok {
                let (mods, evs) = self.hero.as_ref().unwrap().events_for_hook_frame(sim_frame);
                raw_input.modifiers = mods;
                for ev in evs {
                    raw_input.events.push(ev);
                }
            }
        }
        // 让 egui 内部时钟与模拟时间对齐（脚本 pass 用 script_f/fps，其余 pass 用当前进度）
        let clock_frame = if will_run_script {
            sim_frame
        } else {
            self.frame
        };
        raw_input.time = Some(clock_frame as f64 / fps_f);
        raw_input.predicted_dt = 1.0 / fps_f as f32;
    }

    fn mode_cut_name(&self) -> &str {
        match &self.mode {
            CaptureMode::Gallery { .. } => "gallery",
            CaptureMode::Sequence { cut, .. } => cut.as_str(),
        }
    }

    fn clean_overlay(&self, editor: &mut Editor) {
        editor.feedback.toast = None;
        editor.guide.virtual_cursor = None;
        editor.guide.capture_caption = None;
        editor.guide.virtual_playhead_tick = None;
        editor.editing.inline_lyric = None;
        editor.drags.note_drag = None;
        editor.drags.param_drag = None;
        editor.drags.curve_stroke = None;
        editor.panels.inspector_scroll_offset = None;
        editor.receipt.highlight_note = None;
        editor.guide.card_spotlight.clear();
        editor.guide.hud = crate::OverlayHud::default();
        editor.receipt.explain_anim = None;
    }

    fn setup_splitmerge_pins(&mut self, editor: &mut Editor, ctx: &egui::Context) {
        // 与左栏第 1、2 步完全同一套真实入口，保证画廊/导览/交互 fixture 一致。
        editor.split_merge_scene_action(1, ctx);
        editor.split_merge_scene_action(2, ctx);
        editor.feedback.toast = None;
        editor.editing.draft = None;
    }

    fn setup_merged_conflict(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        editor.load_scene(DemoScene::SplitMerge, ctx);
        self.setup_splitmerge_pins(editor, ctx);
        let ids = vec!["n_chuang".to_owned(), editor.find_right_chuang_id()];
        editor.remember_merge_members("lead", &ids);
        editor
            .controller
            .session
            .merge_notes(editor.displayed_pin, "lead", ids)
            .expect("merge with transported pins");
        editor.displayed_pin = editor.controller.session.history_pin();
        editor.sync_after_history_change();
        editor.select_single("n_chuang");
        editor.panels.inspector_tab = InspectorTab::Receipt;
        editor.view.view_start_tick = 0.0;
        editor.view.px_per_beat = 118.0;
        editor.refresh_caches();
        editor.feedback.toast = None;
    }

    fn apply_gallery_shot(&mut self, idx: usize, ctx: &egui::Context, editor: &mut Editor) {
        self.clean_overlay(editor);
        editor.panels.history_open = false;
        editor.panels.developer_mode = false;
        editor.panels.tool = ToolMode::Select;
        editor.view.view_start_tick = 0.0;
        editor.view.px_per_beat = 108.0;
        editor.view.top_pitch = 77;
        editor.view.top_pitch_frac = 0.0;

        match idx {
            0 => {
                editor.load_scene(DemoScene::Studio, ctx);
                editor.panels.bottom_lane = BottomLane::PitchOffset;
                editor.select_single("n_yun");
                editor.panels.inspector_tab = InspectorTab::Props;
            }
            1 => {
                editor.load_scene(DemoScene::Studio, ctx);
                editor.panels.bottom_lane = BottomLane::Duration;
                editor.select_single("n_chuang");
                editor.panels.inspector_tab = InspectorTab::Props;
            }
            2 => {
                editor.load_scene(DemoScene::Studio, ctx);
                editor.panels.tool = ToolMode::DrawPitch;
                editor.panels.bottom_lane = BottomLane::PitchOffset;
                editor.select_single("n_bian");
                editor.apply_pitch_preset("lift", ctx);
                editor.feedback.toast = None;
            }
            3 => {
                editor.load_scene(DemoScene::Studio, ctx);
                editor.panels.bottom_lane = BottomLane::PitchOffset;
                editor.select_single("n_yun");
                if let Some(d) = editor.editing.draft.as_mut() {
                    d.lyric = "月".to_owned();
                }
                // 期间另一处乐谱发生真实修改，游标推进，面板草稿保留。
                let mut other = editor
                    .controller
                    .session
                    .snapshot()
                    .note("lead", "n_de")
                    .unwrap()
                    .content();
                other.lyric = Some("地".to_owned());
                editor
                    .controller
                    .session
                    .update_note(editor.displayed_pin, "lead", "n_de", other)
                    .unwrap();
                editor.displayed_pin = editor.controller.session.history_pin();
                editor.refresh_caches();
            }
            4 => {
                editor.load_scene(DemoScene::OutOfRange, ctx);
                editor.panels.bottom_lane = BottomLane::PitchOffset;
                editor.select_single("n_chuang");
                editor.out_of_range_split(ctx);
            }
            5 => {
                editor.load_scene(DemoScene::SplitMerge, ctx);
                editor.split_merge_scene_action(1, ctx);
                let snap = editor.controller.session.snapshot();
                if let Some(rn) = snap
                    .track("lead")
                    .and_then(|t| t.notes.iter().find(|n| n.start_tick == 1440))
                {
                    editor.select_single(&rn.id.clone());
                }
                editor.panels.bottom_lane = BottomLane::Duration;
                editor.panels.inspector_tab = InspectorTab::Props;
            }
            6 => {
                self.setup_merged_conflict(ctx, editor);
                editor.panels.bottom_lane = BottomLane::PitchOffset;
            }
            7 => {
                self.setup_merged_conflict(ctx, editor);
                editor.panels.bottom_lane = BottomLane::Duration;
                editor.guide.sim_time_override = Some(20.0);
                let redirect_idx = editor
                    .cache
                    .receipt_plan
                    .as_ref()
                    .and_then(|p| {
                        p.items
                            .iter()
                            .position(|i| i.action == parhelion_app::RepatchAction::Redirect)
                    })
                    .unwrap_or(0);
                editor.receipt.explain_anim = Some(ExplainAnim {
                    item_index: redirect_idx,
                    started_at: 20.0 - 0.32,
                });
                if let Some(item) = editor
                    .cache
                    .receipt_plan
                    .as_ref()
                    .and_then(|p| p.items.get(redirect_idx))
                {
                    editor.receipt.highlight_note = Some((item.note_id.clone(), 20.0 - 0.32));
                }
            }
            8 => {
                self.setup_merged_conflict(ctx, editor);
                editor.panels.bottom_lane = BottomLane::PitchOffset;
                // 模拟用户在对账单上勾选 Redirect（Keep 默认已勾）：不硬清整个集合，保留真实默认状态来源。
                Self::check_all_redirect_items(editor);
                editor.apply_repatch_checked(ctx);
            }
            9 => {
                self.setup_merged_conflict(ctx, editor);
                editor.panels.bottom_lane = BottomLane::PitchOffset;
                Self::check_all_redirect_items(editor);
                editor.apply_repatch_checked(ctx);
                editor.undo(ctx);
                editor.refresh_caches();
            }
            10 => {
                editor.load_scene(DemoScene::OutOfRange, ctx);
                editor.panels.bottom_lane = BottomLane::PitchOffset;
                editor.out_of_range_split(ctx);
                editor.confirm_pending_gesture(ctx);
                editor.panels.inspector_tab = InspectorTab::Receipt;
            }
            11 => {
                editor.load_scene(DemoScene::OutOfRange, ctx);
                editor.panels.bottom_lane = BottomLane::PitchOffset;
                editor.out_of_range_split(ctx);
                editor.confirm_pending_gesture(ctx);
                editor.run_all_degraded_to_prove_zero_edge(ctx);
                editor.panels.inspector_tab = InspectorTab::Receipt;
            }
            12 => {
                editor.load_scene(DemoScene::OutOfRange, ctx);
                editor.panels.bottom_lane = BottomLane::PitchOffset;
                editor.out_of_range_split(ctx);
                editor.confirm_pending_gesture(ctx);
                editor.rescale_all_degraded(ctx);
                editor.panels.inspector_tab = InspectorTab::Receipt;
            }
            13 => {
                editor.load_scene(DemoScene::Follow, ctx);
                // 固定缩放，保证观众看到「云」真的向右移动了一拍，而不是被自动缩放宽相抵消。
                editor.view.auto_fit_view = false;
                editor.view.px_per_beat = 96.0;
                editor.panels.bottom_lane = BottomLane::PitchOffset;
                editor.follow_slice_move(ctx);
                editor.follow_slice_change_lyric(ctx);
                editor.panels.inspector_tab = InspectorTab::Receipt;
            }
            14 => {
                self.setup_merged_conflict(ctx, editor);
                editor.panels.history_open = true;
                editor.panels.bottom_lane = BottomLane::PitchOffset;
                editor.panels.inspector_tab = InspectorTab::Receipt;
                let target_node = editor
                    .controller
                    .session
                    .history_nodes()
                    .into_iter()
                    .find(|n| n.label.as_deref() == Some("upsert_pins"));
                if let Some(node) = target_node
                    && let Ok(snap) = editor.controller.session.snapshot_at(node.pin)
                {
                    editor.preview_node = Some((node.pin, snap));
                }
            }
            _ => {
                editor.load_scene(DemoScene::Studio, ctx);
                editor.panels.bottom_lane = BottomLane::PitchOffset;
                editor.select_single("n_yun");
                editor.panels.inspector_tab = InspectorTab::Props;
                editor.panels.developer_mode = true;
                editor.panels.inspector_scroll_offset = Some(10_000.0);
            }
        }
        if idx != 7 {
            editor.feedback.toast = None;
            editor.receipt.explain_anim = None;
        }
    }

    fn check_all_redirect_items(editor: &mut Editor) {
        if let Some(plan) = editor.cache.receipt_plan.clone() {
            for it in plan
                .items
                .iter()
                .filter(|it| it.action == parhelion_app::RepatchAction::Redirect)
            {
                editor.receipt.receipt_unchecked.remove(&it.old_patch_id);
            }
        }
    }

    fn assert_gallery_invariants(&self, idx: usize, editor: &Editor) {
        let check = editor.cache.check_cache.clone().unwrap_or_default();
        let fail = |msg: &str| -> ! {
            eprintln!(
                "Gallery invariant FAILED at shot {idx} ({}): {msg} | pin={} pass={} eff={}/{} issues={} | status={} | draft_error={:?}",
                GALLERY_NAMES.get(idx).copied().unwrap_or("?"),
                editor.controller.session.history_pin().value(),
                check.track_passed,
                check.effective_count(),
                check.pins.len(),
                check.kernel_probe_issues,
                editor.feedback.status,
                editor.editing.draft_error
            );
            std::process::exit(8);
        };

        match idx {
            0 => {
                if !check.track_passed || check.effective_count() != 2 {
                    fail("studio must start with 2 effective pins");
                }
            }
            3 => {
                let Some(d) = &editor.editing.draft else {
                    fail("stale draft must exist");
                };
                if d.lyric != "月" || d.opened_pin == editor.displayed_pin {
                    fail("stale draft must preserve user text and hold old opened pin");
                }
            }
            4 => {
                if editor.editing.pending_gesture.is_none() {
                    fail("split with pin impact must show preflight banner before commit");
                }
            }
            5 => {
                let snap = editor.controller.session.snapshot();
                let left_ok = snap
                    .note("lead", "n_chuang")
                    .is_some_and(|n| n.end_tick == 1440);
                let right_melisma = snap
                    .track("lead")
                    .and_then(|t| t.notes.iter().find(|n| n.start_tick == 1440))
                    .is_some_and(|n| n.end_tick == 1680 && n.content.melisma_flag);
                if !left_ok || !right_melisma {
                    fail(
                        "split must shorten n_chuang to 1440 and leave a 1440..1680 melisma continuation",
                    );
                }
            }
            6 => {
                let plan = editor.cache.receipt_plan.as_ref();
                let two_kinds = plan.is_some_and(|p| {
                    p.items.len() == 2
                        && p.items
                            .iter()
                            .any(|i| i.action == parhelion_app::RepatchAction::Keep)
                        && p.items
                            .iter()
                            .any(|i| i.action == parhelion_app::RepatchAction::Redirect)
                });
                let two_review = check
                    .pins
                    .iter()
                    .filter(|p| p.status == parhelion_app::PinStatus::NeedsReview)
                    .count()
                    == 2;
                if check.track_passed || !two_review || !two_kinds || check.issues.is_empty() {
                    fail(
                        "merge conflict must yield 2 NeedsReview pins with 1 Keep + 1 Redirect and issue details",
                    );
                }
            }
            7 => {
                if editor.receipt.explain_anim.is_none() {
                    fail("redirect explain animation must be active");
                }
            }
            8 => {
                if !check.track_passed
                    || check.effective_count() != 2
                    || editor.receipt.last_repatch_done.is_none()
                {
                    fail("after repatch both pins must be effective and healed");
                }
            }
            9 => {
                if check.track_passed || editor.controller.session.history_pin().value() != 3 {
                    fail("one undo after repatch must return to merge conflict cursor 3");
                }
            }
            10 => {
                if check.track_passed
                    || check
                        .pins
                        .iter()
                        .filter(|p| p.status == parhelion_app::PinStatus::Inapplicable)
                        .count()
                        != 1
                    || !editor
                        .cache
                        .receipt_plan
                        .as_ref()
                        .is_some_and(|p| p.applicable_count == 0 && p.degraded_count == 1)
                {
                    fail("out-of-range pin must be Inapplicable and all-degraded plan");
                }
            }
            11 => {
                let ok = editor.receipt.last_degraded_run.as_ref().is_some_and(|r| {
                    r.history_pin_before == r.history_pin_after
                        && r.node_count_before == r.node_count_after
                });
                if !ok || check.track_passed {
                    fail("all-degraded run must prove zero cursor and zero node changes");
                }
            }
            12 => {
                if !check.track_passed || check.effective_count() != 2 {
                    fail(
                        "explicit rescale must recover effective pitch curve while yun bend stays effective",
                    );
                }
            }
            13 => {
                let yun_pitch_effective = check
                    .lowered_pitch_offsets
                    .iter()
                    .any(|(id, _)| id == "n_yun");
                let moved_yun = editor
                    .controller
                    .session
                    .snapshot()
                    .note("lead", "n_yun")
                    .is_some_and(|n| n.start_tick == 3360 && n.end_tick == 4320);
                if editor.controller.session.history_pin().value() != 2
                    || check.track_passed
                    || check.effective_count() != 1
                    || !yun_pitch_effective
                    || !moved_yun
                {
                    fail(
                        "Follow slice must commit move(pin 1) + lyric(pin 2), moving yun to 3360..4320 with pitch pin still effective while duration conflicts",
                    );
                }
            }
            14 => {
                if editor.preview_node.is_none() {
                    fail("time machine preview must be active");
                }
            }
            _ => {}
        }
    }

    fn apply_sequence_frame(
        &mut self,
        cut: &str,
        frame: u32,
        fps: u32,
        t: f64,
        ctx: &egui::Context,
        editor: &mut Editor,
    ) {
        let f = |sec: f64| -> u32 { (sec * fps as f64).round() as u32 };
        if cut == "motion_check" {
            if frame == 0 {
                editor.view.px_per_beat = 108.0;
                editor.view.lane_height = 168.0;
                editor.view.top_pitch = 77;
                editor.view.top_pitch_frac = 0.0;
            }
            self.apply_motion_cut(frame, f, t, ctx, editor);
        } else {
            self.hero
                .as_mut()
                .expect("hero director must be initialized for hero sequence")
                .apply_frame(ctx, editor, &mut self.audio_bus, frame, t);
        }

        // 虚拟播放头与离线 PCM 时钟严格同步
        editor.guide.virtual_playhead_tick = self
            .audio_bus
            .clocks
            .iter()
            .rev()
            .find_map(|clock| clock.tick_at(t));
        if editor.receipt.explain_anim.is_some() {
            ctx.request_repaint();
        }
    }

    fn apply_motion_cut(
        &mut self,
        frame: u32,
        f: impl Fn(f64) -> u32,
        t: f64,
        ctx: &egui::Context,
        editor: &mut Editor,
    ) {
        if frame == 0 {
            editor.load_scene(DemoScene::Studio, ctx);
            editor.panels.bottom_lane = BottomLane::PitchOffset;
            editor.select_single("n_yun");
        }
        editor.guide.virtual_cursor = None;
        editor.guide.capture_caption = None;

        if frame == f(0.6) {
            self.schedule_audio("motion_A", editor, 0.6, 0, 3.0);
        }
        if frame == f(4.0) {
            // 故意做一次有结果的拆合冲突落位，随后静止 1.8s 测闪烁。
            self.setup_merged_conflict(ctx, editor);
            editor.panels.bottom_lane = BottomLane::PitchOffset;
        }
        if frame == f(6.0) {
            let redirect_idx = editor
                .cache
                .receipt_plan
                .as_ref()
                .and_then(|p| {
                    p.items
                        .iter()
                        .position(|i| i.action == parhelion_app::RepatchAction::Redirect)
                })
                .unwrap_or(0);
            editor.receipt.explain_anim = Some(ExplainAnim {
                item_index: redirect_idx,
                started_at: t,
            });
            if let Some(item) = editor
                .cache
                .receipt_plan
                .as_ref()
                .and_then(|p| p.items.get(redirect_idx))
            {
                editor.receipt.highlight_note = Some((item.note_id.clone(), t));
            }
        }
        if frame == f(7.4) {
            editor.receipt.receipt_unchecked.clear();
            editor.apply_repatch_checked(ctx);
            editor.feedback.toast = None;
        }
        if frame == f(9.0) {
            self.schedule_audio("motion_B", editor, 9.0, 0, 3.2);
            editor.panels.inspector_tab = InspectorTab::Props;
            editor.select_single("n_yun");
        }

        editor.guide.capture_caption = Some(
            match t {
                0.0..0.6 => "连续帧检查 A1：光标在卷帘平滑移动，其余画面静止",
                0.6..4.0 => "连续帧检查 A2：离线 PCM 时钟推进，播放头匀速扫过乐谱",
                4.0..6.0 => "连续帧检查 B：合并冲突落位后完全静止（逐帧差 = 0）",
                6.0..6.55 => "连续帧检查 C：仅解释动画局部移动（卷帘轨迹 + 卡片槽位）",
                6.55..7.4 => "连续帧检查 C2：动画结束后完全静止（无残留重绘）",
                7.4..9.0 => "连续帧检查 D：重适配落位 1 条历史边后再次完全静止",
                _ => "连续帧检查 E：重适配后试听，播放头按 PCM 时钟推进",
            }
            .to_owned(),
        );

        // 光标在卷帘内部平滑走，静止段完全不动
        let cursor = if t < 0.08 {
            Some((Pos2::new(740.0, 430.0), false))
        } else if t < 0.5 {
            let x = cubic_ease(((t - 0.08) / 0.42) as f32);
            Some((Pos2::new(740.0 - 140.0 * x, 430.0 - 50.0 * x), false))
        } else if t < 1.2 {
            Some((Pos2::new(600.0, 380.0), false))
        } else {
            None
        };
        editor.guide.virtual_cursor = cursor;
        editor.feedback.toast = None;
    }

    fn schedule_audio(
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
            body: editor.playback.voice_body,
            pitch_engine: editor.playback.pitch_engine,
            pitch_offsets: Vec::new(),
            score_pitches: Vec::new(),
            duration_overrides: Vec::new(),
            start_tick,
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
                self.audio_bus.clocks.push(super::hero::PlayheadSpan {
                    start_sec,
                    beat_video_t: start_sec + pipeline::LEAD_IN_SEC,
                    end_sec: start_sec + dur,
                    tick_a: start_tick as f64,
                    tpqn: snap.timeline.tpqn as f64,
                    bpm,
                });
                self.audio_bus.slices.push(super::hero::StereoSlice {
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

fn save_png(image: &egui::ColorImage, path: &std::path::Path) {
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

fn write_json_file(path: &std::path::Path, value: &Value) {
    let text = serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".to_owned());
    if let Err(error) = std::fs::write(path, text) {
        eprintln!("Failed to write JSON {}: {error}", path.display());
        std::process::exit(4);
    }
}

fn cubic_ease(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

// ============================================================================
// 后台交互回放驱动（`--play-ctl <dir>`）：经 `raw_input_hook` 在 `egui_ctx.run` 之前
// 注入原生 egui 事件，走完整 `begin_pass` 指针/键盘/IME/焦点管线与真实 `update`、
// 真实快捷键处理、真实音频线程。截图走 OpenGL 帧缓冲回读，窗口被遮挡也不受影响，
// 不移动系统鼠标、不抢占前台焦点、不读写系统剪贴板；回放期间丢弃同帧真实 OS 指针与键盘
// 事件，避免用户真实鼠标移动或按键在 `wait` 帧混入并改写拖拽预览或按下原点。
// ============================================================================

const PLAY_SHOT_TAG: u32 = u32::MAX - 77;

struct ActivePlayCmd {
    seq: u32,
    ops: Vec<Value>,
    op_idx: usize,
    wait_frames: u32,
    shot_name: Option<String>,
    shot_requested: bool,
    shot_wait: u32,
    finished: bool,
}

pub struct PlayDriver {
    dir: PathBuf,
    next_cmd: u32,
    cur_modifiers: egui::Modifiers,
    sim_time: f64,
    active: Option<ActivePlayCmd>,
}

impl PlayDriver {
    pub fn from_args(args: &[String]) -> Option<Self> {
        let idx = args.iter().position(|a| a == "--play-ctl")?;
        let dir = args.get(idx + 1).map(PathBuf::from)?;
        if let Err(e) = std::fs::create_dir_all(&dir) {
            eprintln!("--play-ctl cannot create dir {}: {e}", dir.display());
            std::process::exit(2);
        }
        let dir = std::path::absolute(&dir).unwrap_or(dir);
        eprintln!("Parhelion PlayDriver active: {}", dir.display());
        Some(Self {
            dir,
            next_cmd: 0,
            cur_modifiers: egui::Modifiers::NONE,
            sim_time: 0.0,
            active: None,
        })
    }

    pub fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        raw_input.events.retain(|event| {
            !matches!(
                event,
                egui::Event::PointerMoved(_)
                    | egui::Event::PointerButton { .. }
                    | egui::Event::PointerGone
                    | egui::Event::MouseMoved(_)
                    | egui::Event::MouseWheel { .. }
                    | egui::Event::Touch { .. }
                    | egui::Event::Zoom(_)
                    | egui::Event::Key { .. }
                    | egui::Event::Text(_)
                    | egui::Event::Copy
                    | egui::Event::Cut
                    | egui::Event::Paste(_)
                    | egui::Event::Ime(_)
            )
        });
        // 固定 60Hz 逻辑时钟：双击窗口、点击时长与动画不受后台遮挡节流影响。
        self.sim_time += 1.0 / 60.0;
        raw_input.time = Some(self.sim_time);
        raw_input.predicted_dt = 1.0 / 60.0;
        if self.active.is_none() {
            let json_path = self.dir.join(format!("cmd_{:04}.json", self.next_cmd));
            let ready_path = self.dir.join(format!("cmd_{:04}.ready", self.next_cmd));
            if json_path.exists() && ready_path.exists() {
                match std::fs::read_to_string(&json_path)
                    .ok()
                    .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                {
                    Some(v) => {
                        let ops = v["ops"].as_array().cloned().unwrap_or_default();
                        let shot_name = v["shot"].as_str().map(str::to_owned);
                        self.active = Some(ActivePlayCmd {
                            seq: self.next_cmd,
                            ops,
                            op_idx: 0,
                            wait_frames: 0,
                            shot_name,
                            shot_requested: false,
                            shot_wait: 0,
                            finished: false,
                        });
                        self.next_cmd += 1;
                    }
                    None => {
                        eprintln!("PlayDriver failed to parse {}", json_path.display());
                    }
                }
            }
        }

        raw_input.modifiers = self.cur_modifiers;
        let Some(active) = self.active.as_mut() else {
            return;
        };
        if active.shot_requested || active.finished {
            return;
        }
        if active.wait_frames > 0 {
            active.wait_frames -= 1;
            return;
        }

        if active.op_idx < active.ops.len() {
            let op = active.ops[active.op_idx].clone();
            active.op_idx += 1;
            let kind = op["op"].as_str().unwrap_or("");
            if matches!(kind, "down" | "up" | "move" | "wheel") {
                if let Some(b) = op["shift"].as_bool() {
                    self.cur_modifiers.shift = b;
                }
                if let Some(b) = op["ctrl"].as_bool() {
                    self.cur_modifiers.ctrl = b;
                    self.cur_modifiers.command = b;
                }
                if let Some(b) = op["alt"].as_bool() {
                    self.cur_modifiers.alt = b;
                }
                raw_input.modifiers = self.cur_modifiers;
            }

            let default_wait = match op["op"].as_str().unwrap_or("") {
                "move" | "wheel" => 1,
                "down" | "up" => 1,
                _ => 2,
            };
            let wait = op["wait"].as_u64().unwrap_or(default_wait) as u32;
            apply_play_op(&op, self.cur_modifiers, ctx, raw_input);
            active.wait_frames = wait;
            return;
        }

        // 所有 op 执行完：若要求截图则请求帧缓冲回读，否则标记完成由 process_update 写 ack。
        if active.shot_name.is_some() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::new(
                PLAY_SHOT_TAG,
            )));
            active.shot_requested = true;
            active.shot_wait = 0;
        } else {
            active.finished = true;
        }
    }

    pub fn process_update(&mut self, ctx: &egui::Context, editor: &Editor) {
        ctx.request_repaint_after(std::time::Duration::from_millis(16));
        let Some(active) = self.active.as_mut() else {
            return;
        };
        if !active.shot_requested {
            if active.finished {
                let ui_state = editor.debug_ui_state(ctx);
                let ack = json!({ "seq": active.seq, "ok": true, "ui": ui_state });
                write_json_file(&self.dir.join(format!("ack_{:04}.json", active.seq)), &ack);
                self.active = None;
            }
            return;
        }
        active.shot_wait += 1;
        let mut found = None;
        for ev in ctx.input(|i| i.events.clone()) {
            if let egui::Event::Screenshot {
                image, user_data, ..
            } = ev
                && user_data
                    .data
                    .as_ref()
                    .and_then(|d| d.downcast_ref::<u32>())
                    .is_some_and(|t| *t == PLAY_SHOT_TAG)
            {
                found = Some(image);
                break;
            }
        }
        if let Some(image) = found {
            let shot_name = active
                .shot_name
                .clone()
                .unwrap_or_else(|| "shot.png".to_owned());
            let path = self.dir.join(&shot_name);
            let mut save_err = None;
            for _ in 0..20 {
                let mut bytes = Vec::with_capacity(image.pixels.len() * 4);
                for p in &image.pixels {
                    bytes.extend_from_slice(&p.to_srgba_unmultiplied());
                }
                match image::save_buffer_with_format(
                    &path,
                    &bytes,
                    image.width() as u32,
                    image.height() as u32,
                    image::ColorType::Rgba8,
                    image::ImageFormat::Png,
                ) {
                    Ok(()) => {
                        save_err = None;
                        break;
                    }
                    Err(e) => {
                        save_err = Some(e.to_string());
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                }
            }
            if let Some(err) = save_err {
                write_json_file(
                    &self.dir.join(format!("ack_{:04}.json", active.seq)),
                    &json!({ "seq": active.seq, "ok": false, "error": err }),
                );
                self.active = None;
                return;
            }
            let ui_state = editor.debug_ui_state(ctx);
            let ack = json!({
                "seq": active.seq,
                "ok": true,
                "shot": shot_name,
                "width": image.width(),
                "height": image.height(),
                "logical_w": ui_state["logical_w"].clone(),
                "logical_h": ui_state["logical_h"].clone(),
                "ui": ui_state,
            });
            write_json_file(&self.dir.join(format!("ack_{:04}.json", active.seq)), &ack);
            self.active = None;
        } else if active.shot_wait > 600 {
            eprintln!("PlayDriver screenshot timed out at seq {}", active.seq);
            write_json_file(
                &self.dir.join(format!("ack_{:04}.json", active.seq)),
                &json!({ "seq": active.seq, "ok": false, "error": "screenshot timeout" }),
            );
            self.active = None;
        }
    }
}

fn pos_of(op: &Value) -> Pos2 {
    let a = op["pos"].as_array();
    let x = a
        .and_then(|v| v.first())
        .and_then(Value::as_f64)
        .unwrap_or(0.0) as f32;
    let y = a
        .and_then(|v| v.get(1))
        .and_then(Value::as_f64)
        .unwrap_or(0.0) as f32;
    Pos2::new(x, y)
}

fn apply_play_op(
    op: &Value,
    modifiers: egui::Modifiers,
    ctx: &egui::Context,
    raw_input: &mut egui::RawInput,
) {
    match op["op"].as_str().unwrap_or("") {
        "move" => raw_input.events.push(egui::Event::PointerMoved(pos_of(op))),
        "down" => {
            let pos = pos_of(op);
            raw_input.events.push(egui::Event::PointerMoved(pos));
            raw_input.events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers,
            });
        }
        "up" => {
            let pos = pos_of(op);
            raw_input.events.push(egui::Event::PointerMoved(pos));
            raw_input.events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers,
            });
        }
        "key" => {
            let key = key_from_name(op["key"].as_str().unwrap_or(""));
            let _ = modifiers;
            let mut local_mods = egui::Modifiers::NONE;
            local_mods.shift = op["shift"].as_bool().unwrap_or(false);
            local_mods.ctrl = op["ctrl"].as_bool().unwrap_or(false);
            local_mods.command = local_mods.ctrl;
            local_mods.alt = op["alt"].as_bool().unwrap_or(false);
            raw_input.modifiers = local_mods;
            match op["pressed"].as_bool() {
                Some(pressed) => raw_input.events.push(egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed,
                    repeat: false,
                    modifiers: local_mods,
                }),
                None => {
                    raw_input.events.push(egui::Event::Key {
                        key,
                        physical_key: Some(key),
                        pressed: true,
                        repeat: false,
                        modifiers: local_mods,
                    });
                    raw_input.events.push(egui::Event::Key {
                        key,
                        physical_key: Some(key),
                        pressed: false,
                        repeat: false,
                        modifiers: local_mods,
                    });
                }
            }
        }
        "text" => {
            let text = op["text"].as_str().unwrap_or("").to_owned();
            if !text.is_empty() {
                raw_input.events.push(egui::Event::Text(text));
            }
        }
        "paste" => {
            raw_input.events.push(egui::Event::Paste(
                op["text"].as_str().unwrap_or("").to_owned(),
            ));
        }
        "ime" => {
            let text = op["text"].as_str().unwrap_or("").to_owned();
            let ev = match op["kind"].as_str().unwrap_or("preedit") {
                "commit" => egui::ImeEvent::Commit(text),
                "enabled" => egui::ImeEvent::Enabled,
                "disabled" => egui::ImeEvent::Disabled,
                _ => egui::ImeEvent::Preedit(text),
            };
            raw_input.events.push(egui::Event::Ime(ev));
        }
        "wheel" => {
            let d = op["delta"].as_array();
            let dx = d
                .and_then(|v| v.first())
                .and_then(Value::as_f64)
                .unwrap_or(0.0) as f32;
            let dy = d
                .and_then(|v| v.get(1))
                .and_then(Value::as_f64)
                .unwrap_or(0.0) as f32;
            raw_input.events.push(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::Vec2::new(dx, dy),
                modifiers,
            });
        }
        "mod" | "wait" => {
            // modifiers 已在上方写入 self.cur_modifiers / raw_input.modifiers；wait 只消耗帧数
        }
        "resize" => {
            let p = pos_of(op);
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::Vec2::new(p.x, p.y)));
        }
        "close" => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
        other => eprintln!("PlayDriver unknown op '{other}' (skipped explicitly)"),
    }
}

fn key_from_name(name: &str) -> egui::Key {
    use egui::Key::*;
    match name {
        "A" => A,
        "B" => B,
        "C" => C,
        "D" => D,
        "E" => E,
        "F" => F,
        "G" => G,
        "H" => H,
        "I" => I,
        "J" => J,
        "K" => K,
        "L" => L,
        "M" => M,
        "N" => N,
        "O" => O,
        "P" => P,
        "Q" => Q,
        "R" => R,
        "S" => S,
        "T" => T,
        "U" => U,
        "V" => V,
        "W" => W,
        "X" => X,
        "Y" => Y,
        "Z" => Z,
        "0" => Num0,
        "1" => Num1,
        "2" => Num2,
        "3" => Num3,
        "4" => Num4,
        "5" => Num5,
        "6" => Num6,
        "7" => Num7,
        "8" => Num8,
        "9" => Num9,
        "Space" => Space,
        "Enter" => Enter,
        "Escape" => Escape,
        "Tab" => Tab,
        "Delete" => Delete,
        "Backspace" => Backspace,
        "ArrowUp" => ArrowUp,
        "ArrowDown" => ArrowDown,
        "ArrowLeft" => ArrowLeft,
        "ArrowRight" => ArrowRight,
        "Home" => Home,
        "End" => End,
        other => {
            eprintln!("PlayDriver unknown key '{other}', defaulting to Escape");
            Escape
        }
    }
}
