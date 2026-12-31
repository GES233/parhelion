//! 确定性截图画廊与连续帧序列渲染器（仅由命令行参数显式启用）。
//!
//! 协议要点：任意时刻最多一帧截图在途。收到 OpenGL framebuffer 回读的
//! `Event::Screenshot` 后先编码/发出该帧，再把模拟时钟推进到下一帧并渲染下一帧。
//! 因此视频帧数严格等于脚本帧数、顺序严格递增、与机器墙钟快慢无关。
//!
//! 音频也不走声卡实时时钟：每段试听从当时真实 `SvsSession` 快照与检查 lowering 同步调用
//! `run_pipeline` 生成 PCM，按精确 `start_sec` 放进统一 48kHz 音轨；画面播放头使用同一时钟。

mod gallery;
mod io;
mod motion;
mod play_driver;

use std::collections::BTreeSet;
use std::io::Write;
use std::path::PathBuf;

use eframe::egui;
use serde_json::{Value, json};

use crate::{DemoScene, Editor, InspectorTab};

use gallery::GALLERY_NAMES;
use io::{save_png, write_json_file};
use motion::MOTION_DURATION_SEC;
pub(super) use play_driver::PlayDriver;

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
                        let center_area =
                            crate::ui::chrome::compute_chrome_layout(screen, true).center;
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
}
