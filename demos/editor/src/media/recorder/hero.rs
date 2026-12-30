//! hero 导览分镜编排：由 `tools/build_hero_timeline.py` 生成的单一时间表驱动。
//!
//! - 动作、字幕、旁白与歌声切片全部读取同一份 `hero_timeline.json`；
//! - 鼠标点击、拖动音符、手绘笔迹、快捷键经 `raw_input_hook` 注入真实 egui 事件；
//! - 歌声按 `start_tick = 0` 完整渲染母带后按乐句/气口精确切出，播放头按同一 tick→秒映射推进；
//! - 每帧核验当前字幕对应的模型断言（字幕承诺未改时 `history_pin` 不变、说暂停时确实暂停、说生效时确实生效）。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::AtomicBool;

use eframe::egui::{self, Key, Modifiers, PointerButton, Pos2, Rect, Vec2};
use parhelion_app::{HistoryPin, PinStatus};
use serde::Deserialize;

use crate::TimelineGeom;
use crate::audio::{StereoPcm, UiSfxKind, render_tracks_stereo};
use crate::pipeline::{LEAD_IN_SEC, PipelineCache};
use crate::roll::{compute_workspace_layout, note_rect, pitch_to_y_f};
use crate::synth::SAMPLE_RATE;
use crate::{BottomLane, DemoScene, Editor, InspectorTab, KEY_GUTTER, ToolMode, curve};

#[derive(Clone, Debug, Deserialize)]
pub struct HeroCaption {
    pub t0: f64,
    pub t1: f64,
    pub text: String,
    pub check: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct HeroChapter {
    pub kicker: String,
    pub title: String,
    pub t0: f64,
    pub switch_at: f64,
    pub t1: f64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct HeroViewportKey {
    pub t: f64,
    pub vst: f64,
    pub ppb: f32,
    pub tp: i64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct HeroBeat {
    pub id: String,
    pub t0: f64,
    pub t1: f64,
    #[allow(dead_code)]
    pub speech_start: Option<f64>,
    #[allow(dead_code)]
    pub speech_end: Option<f64>,
    pub captions: Vec<HeroCaption>,
    pub marks: HashMap<String, f64>,
    pub viewport: Vec<HeroViewportKey>,
    pub chapter: Option<HeroChapter>,
    pub switch_scene: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct HeroSliceDef {
    pub tick_a: u64,
    pub tick_b: u64,
    pub pre: f64,
    pub post: f64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct HeroSliceDefs {
    pub full: HeroSliceDef,
    pub bar1: HeroSliceDef,
    pub moved_bar2: HeroSliceDef,
}

#[derive(Clone, Debug, Deserialize)]
pub struct HeroTimeline {
    pub duration_sec: f64,
    pub bpm: f64,
    pub tpqn: u64,
    pub leadin_sec: f64,
    pub slice_defs: HeroSliceDefs,
    pub beats: Vec<HeroBeat>,
}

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

struct AbWindow {
    start: f64,
    end: f64,
    label: String,
    is_b: bool,
}

struct KeycapWindow {
    start: f64,
    end: f64,
    label: String,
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

pub struct HeroDirector {
    pub timeline: HeroTimeline,
    pub fps: f64,
    executed_once: BTreeSet<String>,
    initialized_beats: BTreeSet<usize>,
    move_targets: BTreeMap<u32, (u8, Pos2)>,
    btn_events: BTreeMap<u32, Vec<egui::Event>>,
    key_events: BTreeMap<u32, Vec<egui::Event>>,
    mods_by_frame: BTreeMap<u32, Modifiers>,
    press_keys: Vec<(f64, bool)>,
    cursor_home: Pos2,
    ab_windows: Vec<AbWindow>,
    keycap_windows: Vec<KeycapWindow>,
    pending_highlights: Vec<(f64, String)>,
    expected_roll_frame: Option<(f32, f32, f32)>,
    preflight_pin: u64,
    preview_saved_pin: u64,
    preut_check: Option<(f64, f64, f64)>,
    preut_master_before: Option<StereoPcm>,
}

fn smooth01(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

fn center_area_for(screen: Rect) -> Rect {
    // 与 Editor::update 中 sequence 模式 status_h=62、left_w=214、right_w=340、top_h=56 一致。
    Rect::from_min_max(
        Pos2::new(214.0, 56.0),
        Pos2::new(screen.right() - 340.0, screen.bottom() - 62.0),
    )
}

impl HeroDirector {
    pub fn from_timeline(timeline: HeroTimeline, fps: u32) -> Self {
        assert!(
            (timeline.leadin_sec - LEAD_IN_SEC).abs() < 1e-6,
            "timeline leadin_sec must match pipeline LEAD_IN_SEC"
        );
        Self {
            timeline,
            fps: fps as f64,
            executed_once: BTreeSet::new(),
            initialized_beats: BTreeSet::new(),
            move_targets: BTreeMap::new(),
            btn_events: BTreeMap::new(),
            key_events: BTreeMap::new(),
            mods_by_frame: BTreeMap::new(),
            press_keys: Vec::new(),
            cursor_home: Pos2::new(680.0, 320.0),
            ab_windows: Vec::new(),
            keycap_windows: Vec::new(),
            pending_highlights: Vec::new(),
            expected_roll_frame: None,
            preflight_pin: 0,
            preview_saved_pin: 0,
            preut_check: None,
            preut_master_before: None,
        }
    }

    pub fn events_for_hook_frame(&self, frame: u32) -> (Modifiers, Vec<egui::Event>) {
        let mods = self
            .mods_by_frame
            .range(..=frame)
            .next_back()
            .map(|(_, m)| *m)
            .unwrap_or(Modifiers::NONE);
        let mut out = Vec::new();
        // 1) 本帧唯一一个 PointerMoved（按压/拖拽位置优先级高于纯移动路径，绝不压到按钮之后）
        if let Some((_, pos)) = self.move_targets.get(&frame) {
            out.push(egui::Event::PointerMoved(*pos));
        }
        // 2) 指针按键事件（自带精确 pos）
        if let Some(btns) = self.btn_events.get(&frame) {
            out.extend(btns.iter().cloned());
        }
        // 3) 键盘与文本事件
        if let Some(keys) = self.key_events.get(&frame) {
            out.extend(keys.iter().cloned());
        }
        (mods, out)
    }

    fn once(&mut self, key: &str, cond: bool) -> bool {
        if cond && !self.executed_once.contains(key) {
            self.executed_once.insert(key.to_owned());
            true
        } else {
            false
        }
    }

    fn set_mods_span(&mut self, f0: u32, f1: u32, m: Modifiers) {
        for f in f0..=f1 {
            self.mods_by_frame.insert(f, m);
        }
    }

    fn set_move(&mut self, frame: u32, pos: Pos2, prio: u8) {
        let replace = self
            .move_targets
            .get(&frame)
            .map(|(p, _)| prio >= *p)
            .unwrap_or(true);
        if replace {
            self.move_targets.insert(frame, (prio, pos));
        }
    }

    fn cursor_pos_at(&self, t: f64) -> Pos2 {
        if self.move_targets.is_empty() {
            return self.cursor_home;
        }
        let ft = t * self.fps;
        let first_f = *self.move_targets.keys().next().unwrap();
        if ft <= first_f as f64 {
            return self.move_targets[&first_f].1;
        }
        // 找到 ft 前后两个有定义的关键帧线性插值
        let prev = self
            .move_targets
            .range(..=(ft as u32))
            .next_back()
            .map(|(&f, &(_, p))| (f, p));
        let f_next = self
            .move_targets
            .range((ft as u32).saturating_add(1)..)
            .next()
            .map(|(&f, &(_, p))| (f, p));
        if let Some((f0, p0)) = prev {
            if let Some((f1, p1)) = f_next
                && f1 != f0
            {
                let frac = ((ft - f0 as f64) / (f1 - f0) as f64).clamp(0.0, 1.0) as f32;
                return p0 + (p1 - p0) * frac;
            }
            return p0;
        }
        self.cursor_home
    }

    fn is_pressed_at(&self, t: f64) -> bool {
        self.press_keys
            .iter()
            .rev()
            .find(|(tk, _)| *tk <= t + 1e-6)
            .map(|(_, b)| *b)
            .unwrap_or(false)
    }

    fn schedule_move(&mut self, at_t: f64, target: Pos2, dur_sec: f64) {
        let fps = self.fps;
        let f0 = (at_t * fps).round() as u32;
        let dur_f = ((dur_sec * fps).round() as u32).max(2);
        let start_pos = self.cursor_pos_at(at_t);
        for k in 0..=dur_f {
            let frac = k as f64 / dur_f as f64;
            let pos = start_pos + (target - start_pos) * (smooth01(frac) as f32);
            self.set_move(f0 + k, pos, 1);
        }
        self.cursor_home = target;
    }

    /// 排程一次点击：down 在 fd 帧，up 在 fd+2 帧；按压窗口位置优先级 3（不被移动路径覆盖）。
    fn schedule_click_at(&mut self, pos: Pos2, press_t: f64, mods: Modifiers) -> (f64, f64) {
        self.schedule_move(press_t - 0.38, pos, 0.32);
        let fps = self.fps;
        let fd = (press_t * fps).round() as u32;
        let fu = fd + 2;
        for f in fd..=fu {
            self.set_move(f, pos, 3);
        }
        self.btn_events
            .entry(fd)
            .or_default()
            .push(egui::Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: mods,
            });
        self.btn_events
            .entry(fu)
            .or_default()
            .push(egui::Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: mods,
            });
        self.press_keys.push((fd as f64 / fps, true));
        self.press_keys.push((fu as f64 / fps, false));
        self.press_keys.sort_by(|a, b| a.0.total_cmp(&b.0));
        if mods != Modifiers::NONE {
            self.set_mods_span(fd, fu, mods);
            self.set_mods_span(fu + 1, fu + 2, Modifiers::NONE);
        }
        self.cursor_home = pos;
        (fd as f64 / fps, fu as f64 / fps)
    }

    fn schedule_double_click(&mut self, pos: Pos2, first_press_t: f64) -> f64 {
        self.schedule_move(first_press_t - 0.34, pos, 0.28);
        let fps = self.fps;
        let fd1 = (first_press_t * fps).round() as u32;
        for (fd, fu) in [(fd1, fd1 + 1), (fd1 + 3, fd1 + 4)] {
            for f in fd..=fu {
                self.set_move(f, pos, 3);
            }
            self.btn_events
                .entry(fd)
                .or_default()
                .push(egui::Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                });
            self.btn_events
                .entry(fu)
                .or_default()
                .push(egui::Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                });
            self.press_keys.push((fd as f64 / fps, true));
            self.press_keys.push((fu as f64 / fps, false));
        }
        self.press_keys.sort_by(|a, b| a.0.total_cmp(&b.0));
        self.cursor_home = pos;
        (fd1 + 4) as f64 / fps
    }

    fn push_key_tap(&mut self, frame: u32, key: Key, mods: Modifiers) {
        self.key_events
            .entry(frame)
            .or_default()
            .push(egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
                modifiers: mods,
            });
        self.key_events
            .entry(frame + 1)
            .or_default()
            .push(egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed: false,
                repeat: false,
                modifiers: mods,
            });
        if mods != Modifiers::NONE {
            self.set_mods_span(frame, frame + 1, mods);
            self.set_mods_span(frame + 2, frame + 3, Modifiers::NONE);
        }
    }

    fn schedule_drag_note(&mut self, start_pos: Pos2, end_pos: Pos2, down_t: f64, up_t: f64) {
        self.schedule_move(down_t - 0.45, start_pos, 0.38);
        let fps = self.fps;
        let fd = (down_t * fps).round() as u32;
        let fu = (up_t * fps).round() as u32;
        self.btn_events
            .entry(fd)
            .or_default()
            .push(egui::Event::PointerButton {
                pos: start_pos,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            });
        self.press_keys.push((fd as f64 / fps, true));

        for f in fd..=fu {
            let pos = if f <= fd + 3 {
                start_pos
            } else if f >= fu.saturating_sub(2) {
                end_pos
            } else {
                let total = (fu - fd - 6).max(1) as f64;
                let step = (f - fd - 3) as f64 / total;
                start_pos + (end_pos - start_pos) * (smooth01(step) as f32)
            };
            self.set_move(f, pos, 3);
        }
        self.btn_events
            .entry(fu)
            .or_default()
            .push(egui::Event::PointerButton {
                pos: end_pos,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            });
        self.press_keys.push((fu as f64 / fps, false));
        self.press_keys.sort_by(|a, b| a.0.total_cmp(&b.0));
        self.cursor_home = end_pos;
    }

    fn schedule_hand_draw(&mut self, path: &[Pos2], down_t: f64, up_t: f64) {
        if path.len() < 2 {
            return;
        }
        self.schedule_move(down_t - 0.40, path[0], 0.34);
        let fps = self.fps;
        let fd = (down_t * fps).round() as u32;
        let fu = (up_t * fps).round() as u32;
        self.btn_events
            .entry(fd)
            .or_default()
            .push(egui::Event::PointerButton {
                pos: path[0],
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            });
        self.press_keys.push((fd as f64 / fps, true));

        for f in fd..=fu {
            let pos = if f <= fd + 2 {
                path[0]
            } else {
                let u = ((f - fd - 2) as f64 / (fu - fd - 2).max(1) as f64).clamp(0.0, 1.0);
                let pos_f = u * (path.len() - 1) as f64;
                let idx = pos_f.floor() as usize;
                let frac = pos_f - idx as f64;
                let p0 = path[idx.min(path.len() - 1)];
                let p1 = path[(idx + 1).min(path.len() - 1)];
                p0 + (p1 - p0) * frac as f32
            };
            self.set_move(f, pos, 3);
        }
        let last = *path.last().unwrap();
        self.btn_events
            .entry(fu)
            .or_default()
            .push(egui::Event::PointerButton {
                pos: last,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            });
        self.press_keys.push((fu as f64 / fps, false));
        self.press_keys.sort_by(|a, b| a.0.total_cmp(&b.0));
        self.cursor_home = last;
    }

    fn mark_f(&self, beat: &HeroBeat, name: &str) -> u32 {
        (self.msec(beat, name) * self.fps).round() as u32
    }

    fn msec(&self, beat: &HeroBeat, name: &str) -> f64 {
        beat.marks[name]
    }

    fn viewport_at(beat: &HeroBeat, t: f64) -> Option<(f64, f32, f32)> {
        if beat.viewport.is_empty() {
            return None;
        }
        let v = &beat.viewport;
        if t <= v[0].t {
            return Some((v[0].vst, v[0].ppb, v[0].tp as f32));
        }
        let last = &v[v.len() - 1];
        if t >= last.t {
            return Some((last.vst, last.ppb, last.tp as f32));
        }
        let idx = v.partition_point(|k| k.t <= t).max(1).min(v.len() - 1);
        let a = &v[idx - 1];
        let b = &v[idx];
        let u = smooth01((t - a.t) / (b.t - a.t).max(1e-6)) as f32;
        Some((
            a.vst + (b.vst - a.vst) * u as f64,
            a.ppb + (b.ppb - a.ppb) * u,
            a.tp as f32 + (b.tp - a.tp) as f32 * u,
        ))
    }

    fn geom_and_layout(
        &self,
        screen: Rect,
        editor: &Editor,
        beat: &HeroBeat,
        at_t: f64,
    ) -> (TimelineGeom, f32, f32, Rect) {
        let ca = center_area_for(screen);
        let layout =
            compute_workspace_layout(ca, editor.panels.show_bottom(), editor.view.lane_height);
        let (vst, ppb, _tp) = Self::viewport_at(beat, at_t).unwrap_or((
            editor.view.view_start_tick,
            editor.view.px_per_beat,
            editor.top_pitch_f(),
        ));
        let geom = TimelineGeom::new(ca.left() + KEY_GUTTER, ca.right(), vst, ppb);
        (geom, layout.roll_rect.top(), layout.row_h, layout.roll_rect)
    }

    fn note_rect_at(
        &self,
        editor: &Editor,
        screen: Rect,
        beat: &HeroBeat,
        note_id: &str,
        at_t: f64,
    ) -> Option<Rect> {
        let snap = editor.controller.session.snapshot();
        let n = snap.track("lead")?.note(note_id)?;
        let (geom, roll_top, row_h, _) = self.geom_and_layout(screen, editor, beat, at_t);
        let tp = Self::viewport_at(beat, at_t)
            .map(|v| v.2)
            .unwrap_or(editor.top_pitch_f());
        Some(note_rect(n, &geom, roll_top, tp, row_h))
    }

    fn master_for_pin(
        &mut self,
        editor: &Editor,
        bus: &mut SequenceAudioBus,
        pin: HistoryPin,
    ) -> StereoPcm {
        let key = format!("pin_{}", pin.value());
        if let Some(pcm) = bus.master_cache.get(&key) {
            return pcm.clone();
        }
        let snap = editor
            .controller
            .session
            .snapshot_at(pin)
            .expect("snapshot_at must succeed for live history pin");
        let jobs = editor
            .build_track_jobs(&snap, Some(pin), false, 0)
            .expect("history graph must resolve");
        let cancel = AtomicBool::new(false);
        let (pcm, summary) = render_tracks_stereo(&jobs, &mut bus.pipeline_caches, &cancel)
            .expect("master render for history pin must succeed");
        eprintln!("[hero master {key}] {summary}, {:.3}s", pcm.duration_sec());
        bus.master_cache.insert(key, pcm.clone());
        pcm
    }

    fn conflict_master(&mut self, editor: &Editor, bus: &mut SequenceAudioBus) -> StereoPcm {
        let reference = editor
            .receipt
            .conflict_reference
            .clone()
            .expect("conflict_reference must be captured before healing");
        let key = format!("conflict_{}", reference.captured_at_pin);
        if let Some(pcm) = bus.master_cache.get(&key) {
            return pcm.clone();
        }
        let mut jobs = reference.jobs;
        for (_, j) in &mut jobs {
            j.start_tick = 0;
        }
        let cancel = AtomicBool::new(false);
        let (pcm, summary) = render_tracks_stereo(&jobs, &mut bus.pipeline_caches, &cancel)
            .expect("conflict master render must succeed");
        eprintln!(
            "[hero conflict master {}] {summary}",
            reference.captured_at_pin
        );
        bus.master_cache.insert(key, pcm.clone());
        pcm
    }

    fn place_slice(
        &self,
        bus: &mut SequenceAudioBus,
        master: &StereoPcm,
        def: &HeroSliceDef,
        slice_video_start: f64,
        gain: f32,
    ) -> (f64, f64, f64) {
        let (slice, audio_lead) =
            slice_master_exact(master, self.timeline.tpqn, self.timeline.bpm, def)
                .expect("slice parameters validated by timeline builder");
        let dur = slice.duration_sec();
        let end_video = slice_video_start + dur;
        bus.slices.push(StereoSlice {
            start_sec: slice_video_start,
            pcm: slice,
            gain,
        });
        let t_place_beat = slice_video_start + audio_lead;
        bus.clocks.push(PlayheadSpan {
            start_sec: slice_video_start,
            beat_video_t: t_place_beat,
            end_sec: end_video,
            tick_a: def.tick_a as f64,
            tpqn: self.timeline.tpqn as f64,
            bpm: self.timeline.bpm,
        });
        (slice_video_start, end_video, t_place_beat)
    }

    #[allow(clippy::too_many_arguments)]
    fn schedule_ab_pair(
        &mut self,
        bus: &mut SequenceAudioBus,
        master_a: &StereoPcm,
        master_b: &StereoPcm,
        def: &HeroSliceDef,
        ab_a_start: f64,
        ab_b_start: f64,
        label_a: &str,
        label_b: &str,
        hi_note: Option<(f64, &str)>,
    ) {
        let (sa, _ea, _tba) = self.place_slice(bus, master_a, def, ab_a_start, 0.85);
        let (sb, eb, _tbb) = self.place_slice(bus, master_b, def, ab_b_start, 0.85);
        self.ab_windows.push(AbWindow {
            start: sa,
            end: sb,
            label: label_a.to_owned(),
            is_b: false,
        });
        self.ab_windows.push(AbWindow {
            start: sb,
            end: eb + 0.15,
            label: label_b.to_owned(),
            is_b: true,
        });

        // 两遍各自唱到指定音高起始 tick（如「窗」1200）时亮起 1.2s 柔和描边。
        if let Some((hi_tick, note_id)) = hi_note {
            let beat_sec = 60.0 / self.timeline.bpm;
            let rel_a = (hi_tick - def.tick_a as f64) / self.timeline.tpqn as f64 * beat_sec;
            let rel_b = rel_a;
            let ta = sa + (_tba - sa) + rel_a;
            let tb = sb + rel_b;
            self.pending_highlights.push((ta, note_id.to_owned()));
            self.pending_highlights.push((tb, note_id.to_owned()));
        }
    }

    fn add_sfx(&mut self, bus: &mut SequenceAudioBus, at_sec: f64, kind: UiSfxKind, gain: f32) {
        bus.sfx.push(SfxEvent { at_sec, kind, gain });
    }

    fn fail(&self, msg: impl AsRef<str>) -> ! {
        eprintln!("HERO INVARIANT FAILED at frame check: {}", msg.as_ref());
        std::process::exit(11);
    }
}

impl HeroDirector {
    /// 在目标按下帧之前 18 帧用当前已稳定的 `ui_hit_rects` 排程平滑移动与点击。
    fn lazy_click_frame(
        &mut self,
        tag: &str,
        f: u32,
        down_frame: u32,
        key: &str,
        editor: &Editor,
        mods: Modifiers,
    ) {
        let sched_f = down_frame.saturating_sub(18);
        let once_key = format!("lazy_click_{tag}");
        if self.executed_once.contains(&once_key) {
            return;
        }
        if f >= sched_f && f < down_frame && editor.ui_hit_rects.contains_key(key) {
            self.executed_once.insert(once_key);
            let pos = editor.ui_hit_rects[key].center();
            self.schedule_click_at(pos, down_frame as f64 / self.fps, mods);
        } else if f >= down_frame {
            self.fail(format!(
                "button '{key}' not in ui_hit_rects by click frame {down_frame} (at f={f})"
            ));
        }
    }

    fn init_scene_view(&self, editor: &mut Editor, scene: DemoScene, ctx: &egui::Context) {
        editor.load_scene(scene, ctx);
        editor.guide.guide_panel_visible = false;
        editor.view.lane_height = 168.0;
        editor.panels.bottom_lane = BottomLane::PitchOffset;
        editor.panels.inspector_tab = InspectorTab::Props;
        editor.panels.tool = ToolMode::Select;
        editor.view.auto_fit_view = false;
        editor.view.snap = 120;
        editor.editing.track = "lead".to_owned();
        editor.panels.developer_mode = false;
        editor.preview_node = None;
        editor.feedback.toast = None;
    }

    fn init_beat(
        &mut self,
        b_idx: usize,
        ctx: &egui::Context,
        editor: &mut Editor,
        bus: &mut SequenceAudioBus,
    ) {
        let b = self.timeline.beats[b_idx].clone();
        let bid = b.id.as_str();
        self.cursor_home = self.cursor_pos_at(b.t0);

        match bid {
            "open_listen" => {
                self.init_scene_view(editor, DemoScene::Studio, ctx);
                editor.select_single("n_yun");
                let pin = editor.controller.session.history_pin();
                let master = self.master_for_pin(editor, bus, pin);
                self.place_slice(
                    bus,
                    &master,
                    &self.timeline.slice_defs.full,
                    self.msec(&b, "slice_start"),
                    0.85,
                );
                self.add_sfx(bus, b.t0 + 0.25, UiSfxKind::Tick, 0.18);
            }
            "move_yun" => {
                let down_t = self.msec(&b, "drag_start");
                let up_t = self.msec(&b, "drag_end");
                let (geom, _, _, _) = self.geom_and_layout(ctx.screen_rect(), editor, &b, down_t);
                let Some(r) = self.note_rect_at(editor, ctx.screen_rect(), &b, "n_yun", down_t)
                else {
                    self.fail("n_yun missing for drag");
                };
                let c = r.center();
                let end = c + Vec2::new(480.0 * geom.px_per_tick, 0.0);
                self.schedule_drag_note(c, end, down_t, up_t);
                self.add_sfx(bus, down_t, UiSfxKind::Tick, 0.4);
                self.add_sfx(bus, up_t + 0.04, UiSfxKind::Snap, 0.65);
            }
            "lyric_change" => {
                let dbl_t = self.msec(&b, "dbl_at");
                let Some(r) = self.note_rect_at(editor, ctx.screen_rect(), &b, "n_chuang", dbl_t)
                else {
                    self.fail("n_chuang missing for double click");
                };
                let pos = r.center();
                self.schedule_double_click(pos, dbl_t);
                let fps = self.fps;
                // 全部用秒偏移（与 fps 无关）：双击后 0.72s 起 Backspace×2，再 Text，再 Enter。
                let bs1_f = ((dbl_t + 0.72) * fps).round() as u32;
                let bs2_f = ((dbl_t + 0.90) * fps).round() as u32;
                let text_f = ((dbl_t + 1.08) * fps).round() as u32;
                self.push_key_tap(bs1_f, Key::Backspace, Modifiers::NONE);
                self.push_key_tap(bs2_f, Key::Backspace, Modifiers::NONE);
                self.key_events
                    .entry(text_f)
                    .or_default()
                    .push(egui::Event::Text("长".to_owned()));
                let enter_f = (self.msec(&b, "enter_at") * fps).round() as u32;
                self.push_key_tap(enter_f, Key::Enter, Modifiers::NONE);
                self.add_sfx(bus, dbl_t, UiSfxKind::Tick, 0.4);
                self.add_sfx(bus, self.msec(&b, "commit_t") + 0.12, UiSfxKind::Warn, 0.45);
            }
            "lyric_heal_ab" => {
                self.add_sfx(bus, self.msec(&b, "apply_at") + 0.12, UiSfxKind::Chime, 0.6);
            }
            "preutterance" => {
                editor.panels.bottom_lane = BottomLane::Duration;
                editor.panels.inspector_tab = InspectorTab::Props;
                editor.select_single("n_chuang");
                self.preut_master_before =
                    Some(self.master_for_pin(editor, bus, editor.controller.session.history_pin()));

                let down_t = self.msec(&b, "pre_drag_down");
                let up_t = self.msec(&b, "pre_drag_up");
                let undo_t = self.msec(&b, "undo_at");

                self.add_sfx(bus, down_t + 0.06, UiSfxKind::Tick, 0.35);
                self.add_sfx(bus, up_t + 0.05, UiSfxKind::Snap, 0.55);

                let undo_f = (undo_t * self.fps).round() as u32;
                let cmd = Modifiers {
                    ctrl: true,
                    command: true,
                    ..Default::default()
                };
                self.push_key_tap(undo_f, Key::Z, cmd);
                self.keycap_windows.push(KeycapWindow {
                    start: undo_t - 0.06,
                    end: undo_t + 1.25,
                    label: "Ctrl+Z".to_owned(),
                });
                self.add_sfx(bus, undo_t + 0.02, UiSfxKind::Rewind, 0.5);
            }
            "ch2_split" => {
                self.add_sfx(bus, b.t0 + 0.05, UiSfxKind::Whoosh, 0.55);
                let tool_t = self.msec(&b, "split_tool_at");
                let click_t = self.msec(&b, "split_click_at");
                let sel_r_t = self.msec(&b, "sel_right_at");
                let fps = self.fps;
                // 点击切点 1440 处
                let screen = ctx.screen_rect();
                let (geom, roll_top, row_h, _) = self.geom_and_layout(screen, editor, &b, click_t);
                let x = geom.tick_to_x(1440.0);
                let y = pitch_to_y_f(69.0, roll_top, 78.0, row_h);
                self.schedule_click_at(Pos2::new(x, y), click_t, Modifiers::NONE);
                let v_frame = (click_t * fps).round() as u32 + 9;
                self.push_key_tap(v_frame, Key::V, Modifiers::NONE);
                // 选中右半
                let (geom2, roll_top2, row_h2, _) =
                    self.geom_and_layout(screen, editor, &b, sel_r_t);
                let rx = geom2.tick_to_x(1560.0);
                let ry = pitch_to_y_f(69.0, roll_top2, 78.0, row_h2);
                self.schedule_click_at(Pos2::new(rx, ry), sel_r_t, Modifiers::NONE);
                let _ = tool_t;
                self.add_sfx(bus, click_t + 0.10, UiSfxKind::Slice, 0.55);
                self.add_sfx(bus, sel_r_t + 0.10, UiSfxKind::Tick, 0.4);
            }
            "draw_bend" => {
                let draw_start = self.msec(&b, "draw_start");
                let draw_end = self.msec(&b, "draw_end");
                // 弯音曲线 pen 轨迹：沿 demo_right_pitch_points 的 PCHIP 插值采样 24 点。
                let local_pts: Vec<(f64, f32)> = crate::demo_right_pitch_points()
                    .iter()
                    .map(|p| {
                        (
                            p.offset_tick as f64,
                            crate::pitch_support::local_semitone_f32(p),
                        )
                    })
                    .collect();
                let screen = ctx.screen_rect();
                let (geom, roll_top, row_h, _) =
                    self.geom_and_layout(screen, editor, &b, draw_start);
                let tp = Self::viewport_at(&b, draw_start)
                    .map(|v| v.2)
                    .unwrap_or(editor.top_pitch_f());
                let mut path = Vec::new();
                for k in 0..24 {
                    let off = 24.0 + (188.0 - 24.0) * (k as f64 / 23.0);
                    let st = f64::from(curve::pchip_eval(&local_pts, off));
                    let x = geom.tick_to_x(1440.0 + off);
                    let y = pitch_to_y_f(69.0 + st as f32, roll_top, tp, row_h);
                    path.push(Pos2::new(x, y));
                }
                let tool_t = draw_start - 0.42;
                let _ = tool_t;
                self.schedule_hand_draw(&path, draw_start, draw_end);
                // 画完按 V 切回选择工具（在松手提交之后）
                let v_frame = (draw_end * self.fps).round() as u32 + 6;
                self.push_key_tap(v_frame, Key::V, Modifiers::NONE);
                self.add_sfx(bus, draw_start, UiSfxKind::Tick, 0.35);
                self.add_sfx(bus, draw_end + 0.08, UiSfxKind::Snap, 0.6);
            }
            "preflight_merge" => {
                let sel_l_t = self.msec(&b, "sel_l_at");
                let sel_r_t = self.msec(&b, "sel_r_at");
                let shift_mods = Modifiers {
                    shift: true,
                    ..Default::default()
                };
                if let Some(rl) =
                    self.note_rect_at(editor, ctx.screen_rect(), &b, "n_chuang", sel_l_t)
                {
                    self.schedule_click_at(rl.center(), sel_l_t, Modifiers::NONE);
                } else {
                    self.fail("left chuang missing in preflight beat");
                }
                let (geom_r, rt2, rh2, _) =
                    self.geom_and_layout(ctx.screen_rect(), editor, &b, sel_r_t);
                let rx = geom_r.tick_to_x(1560.0);
                let tp2 = Self::viewport_at(&b, sel_r_t)
                    .map(|v| v.2)
                    .unwrap_or(editor.top_pitch_f());
                let ry2 = pitch_to_y_f(69.0, rt2, tp2, rh2);
                self.schedule_click_at(Pos2::new(rx, ry2), sel_r_t, shift_mods);
                self.add_sfx(
                    bus,
                    self.msec(&b, "merge_confirm_at") + 0.12,
                    UiSfxKind::Merge,
                    0.6,
                );
                self.add_sfx(
                    bus,
                    self.msec(&b, "merge_confirm_at") + 0.42,
                    UiSfxKind::Warn,
                    0.45,
                );
            }
            "explain_redirect" => {
                self.add_sfx(
                    bus,
                    self.msec(&b, "explain_at") + 0.05,
                    UiSfxKind::Tick,
                    0.35,
                );
            }
            "heal_and_ab" => {
                self.add_sfx(bus, self.msec(&b, "check_at") + 0.06, UiSfxKind::Tick, 0.4);
                self.add_sfx(
                    bus,
                    self.msec(&b, "apply_at") + 0.12,
                    UiSfxKind::Chime,
                    0.65,
                );
            }
            "undo_redo" => {
                let undo_f = self.mark_f(&b, "undo_at");
                let redo_f = self.mark_f(&b, "redo_at");
                let cmd = Modifiers {
                    ctrl: true,
                    command: true,
                    ..Default::default()
                };
                let cmd_shift = Modifiers {
                    ctrl: true,
                    command: true,
                    shift: true,
                    ..Default::default()
                };
                self.push_key_tap(undo_f, Key::Z, cmd);
                self.push_key_tap(redo_f, Key::Z, cmd_shift);
                self.keycap_windows.push(KeycapWindow {
                    start: self.msec(&b, "undo_at") - 0.06,
                    end: self.msec(&b, "undo_at") + 1.2,
                    label: "Ctrl+Z".to_owned(),
                });
                self.keycap_windows.push(KeycapWindow {
                    start: self.msec(&b, "redo_at") - 0.06,
                    end: self.msec(&b, "redo_at") + 1.2,
                    label: "Ctrl+Shift+Z".to_owned(),
                });
                self.add_sfx(bus, self.msec(&b, "undo_at") + 0.02, UiSfxKind::Rewind, 0.6);
                self.add_sfx(bus, self.msec(&b, "redo_at") + 0.06, UiSfxKind::Chime, 0.5);
            }
            "time_machine_ab" => {
                self.add_sfx(
                    bus,
                    self.msec(&b, "open_hist_at") + 0.08,
                    UiSfxKind::Tick,
                    0.4,
                );
                self.add_sfx(
                    bus,
                    self.msec(&b, "pick_card_at") + 0.1,
                    UiSfxKind::Snap,
                    0.45,
                );
                self.add_sfx(bus, self.msec(&b, "esc_at") + 0.02, UiSfxKind::Rewind, 0.4);
            }
            "ch3_split" => {
                self.add_sfx(bus, b.t0 + 0.05, UiSfxKind::Whoosh, 0.55);
                let click_t = self.msec(&b, "split_click_at");
                let (geom, roll_top, row_h, _) =
                    self.geom_and_layout(ctx.screen_rect(), editor, &b, click_t);
                let x = geom.tick_to_x(1440.0);
                let tp = Self::viewport_at(&b, click_t).map(|v| v.2).unwrap_or(78.0);
                let y = pitch_to_y_f(69.0, roll_top, tp, row_h);
                self.schedule_click_at(Pos2::new(x, y), click_t, Modifiers::NONE);
                let v_frame = (click_t * self.fps).round() as u32 + 9;
                self.push_key_tap(v_frame, Key::V, Modifiers::NONE);
                self.add_sfx(bus, click_t + 0.12, UiSfxKind::Tick, 0.45);
            }
            "confirm_split_degrade" => {
                self.add_sfx(
                    bus,
                    self.msec(&b, "confirm_split_at") + 0.14,
                    UiSfxKind::Slice,
                    0.5,
                );
                self.add_sfx(
                    bus,
                    self.msec(&b, "confirm_split_at") + 0.45,
                    UiSfxKind::Warn,
                    0.4,
                );
                self.add_sfx(
                    bus,
                    self.msec(&b, "verify_at") + 0.12,
                    UiSfxKind::Tick,
                    0.45,
                );
            }
            "rescale_and_merge_back" => {
                let rescale_t = self.msec(&b, "rescale_at");
                let sel_l_t = rescale_t + 0.55;
                let sel_r_t = rescale_t + 0.90;
                let shift_mods = Modifiers {
                    shift: true,
                    ..Default::default()
                };
                if let Some(rl) =
                    self.note_rect_at(editor, ctx.screen_rect(), &b, "n_chuang", sel_l_t)
                {
                    self.schedule_click_at(rl.center(), sel_l_t, Modifiers::NONE);
                }
                let screen = ctx.screen_rect();
                let (geom2, rt2, rh2, _) = self.geom_and_layout(screen, editor, &b, sel_r_t);
                let tp2 = Self::viewport_at(&b, sel_r_t)
                    .map(|v| v.2)
                    .unwrap_or(editor.top_pitch_f());
                let rx2 = geom2.tick_to_x(1560.0);
                let ry2 = pitch_to_y_f(69.0, rt2, tp2, rh2);
                self.schedule_click_at(Pos2::new(rx2, ry2), sel_r_t, shift_mods);
                self.add_sfx(bus, rescale_t + 0.12, UiSfxKind::Chime, 0.6);
                self.add_sfx(
                    bus,
                    self.msec(&b, "merge_confirm_at") + 0.12,
                    UiSfxKind::Merge,
                    0.55,
                );
            }
            "final_listen" => {
                let pin = editor.controller.session.history_pin();
                let master = self.master_for_pin(editor, bus, pin);
                self.place_slice(
                    bus,
                    &master,
                    &self.timeline.slice_defs.full,
                    self.msec(&b, "slice_start"),
                    0.85,
                );
                self.ab_windows.push(AbWindow {
                    start: self.msec(&b, "slice_start"),
                    end: self.msec(&b, "slice_start")
                        + slice_duration_sec(
                            &self.timeline.slice_defs.full,
                            self.timeline.tpqn,
                            self.timeline.bpm,
                        ),
                    label: "完整回放 · 手调全部生效".to_owned(),
                    is_b: true,
                });
            }
            "end_card" => {
                self.add_sfx(bus, self.msec(&b, "sfx_bell"), UiSfxKind::Chime, 0.7);
            }
            _ => {}
        }
        self.initialized_beats.insert(b_idx);
    }

    fn live_check(&self, editor: &Editor) -> parhelion_app::PinCheckReport {
        editor
            .controller
            .session
            .inspect_pins(&editor.editing.track, &editor.pin_host())
            .unwrap_or_default()
    }

    fn verify_caption_check(&self, editor: &Editor, tag: &str, text: &str, t: f64) {
        let ok = match tag {
            "none" => true,
            "healed_effective" => {
                let c = self.live_check(editor);
                c.track_passed && c.pins.iter().all(|p| p.status == PinStatus::Effective)
            }
            "moved_yun_effective" => {
                let c = self.live_check(editor);
                let yun_ok = c
                    .pins
                    .iter()
                    .any(|p| p.note_id == "n_yun" && p.status == PinStatus::Effective);
                let moved = editor
                    .controller
                    .session
                    .snapshot()
                    .note("lead", "n_yun")
                    .is_some_and(|n| n.start_tick == 3360);
                moved && yun_ok
            }
            "lyric_conflict" => {
                let c = self.live_check(editor);
                let dur_pending = c.pins_for_note("n_chuang").iter().any(|p| {
                    p.kind == parhelion_app::PinKind::Duration && p.status == PinStatus::NeedsReview
                });
                let yun_eff = c
                    .pins_for_note("n_yun")
                    .iter()
                    .any(|p| p.status == PinStatus::Effective);
                !c.track_passed && dur_pending && yun_eff
            }
            "split_done" => {
                let snap = editor.controller.session.snapshot();
                let left_ok = snap
                    .note("lead", "n_chuang")
                    .is_some_and(|n| n.end_tick == 1440);
                let right_ok = snap.track("lead").is_some_and(|tr| {
                    tr.notes
                        .iter()
                        .any(|n| n.start_tick == 1440 && n.content.melisma_flag)
                });
                left_ok && right_ok
            }
            "two_effective" => {
                let c = self.live_check(editor);
                c.track_passed && c.effective_count() == 2 && c.pins.len() == 2
            }
            "preflight_open" => {
                editor.editing.pending_gesture.is_some()
                    && editor.controller.session.history_pin().value() == self.preflight_pin
            }
            // 零风险合并现在直接执行（仅手调会暂停发声时才弹预检）；保留旧标签兼容既有时间线 JSON。
            "merged_clean_direct" | "preflight_clean" => {
                let snap = editor.controller.session.snapshot();
                snap.track("lead").is_some_and(|tr| tr.notes.len() == 7)
                    && self.live_check(editor).track_passed
                    && editor.editing.pending_gesture.is_none()
            }
            "conflict_paused" => {
                let c = self.live_check(editor);
                !c.track_passed && c.pins.iter().any(|p| p.status != PinStatus::Effective)
            }
            "inapplicable_kept" => {
                let snap = editor.controller.session.snapshot();
                let left_short = snap
                    .note("lead", "n_chuang")
                    .is_some_and(|n| n.end_tick == 1440);
                let c = self.live_check(editor);
                let pin_kept = c.pins.iter().any(|p| {
                    p.status == PinStatus::Inapplicable
                        && p.points.iter().any(|pt| pt.offset_tick == 300)
                });
                left_short && pin_kept
            }
            "degrade_verified" => {
                let run_ok = editor.receipt.last_degraded_run.as_ref().is_some_and(|r| {
                    r.history_pin_before == r.history_pin_after
                        && r.node_count_before == r.node_count_after
                });
                let c = self.live_check(editor);
                run_ok && !c.track_passed
            }
            "preview_only" => {
                editor.preview_node.is_some()
                    && editor.controller.session.history_pin().value() == self.preview_saved_pin
            }
            "after_exit_preview" => {
                editor.preview_node.is_none()
                    && editor.controller.session.history_pin().value() == self.preview_saved_pin
            }
            "final_seven_effective" => {
                let snap = editor.controller.session.snapshot();
                let seven = snap.track("lead").is_some_and(|tr| tr.notes.len() == 7);
                let c = self.live_check(editor);
                seven && c.track_passed && c.effective_count() == 2
            }
            "preutterance_intro" => {
                let c = self.live_check(editor);
                let dur_eff = c.pins_for_note("n_chuang").iter().any(|p| {
                    p.kind == parhelion_app::PinKind::Duration && p.status == PinStatus::Effective
                });
                let span_pre = editor
                    .cache
                    .token_timing_map
                    .get("n_chuang")
                    .and_then(|ts| ts.first())
                    .zip(
                        editor
                            .controller
                            .session
                            .snapshot()
                            .note("lead", "n_chuang")
                            .map(|n| n.start_tick),
                    )
                    .is_some_and(|(sp, st)| sp.t0_tick < st as f64 - 5.0);
                c.track_passed && dur_eff && span_pre
            }
            "preutterance_stretched" => {
                let c = self.live_check(editor);
                match (
                    self.preut_check,
                    editor
                        .cache
                        .token_timing_map
                        .get("n_chuang")
                        .and_then(|ts| ts.first()),
                ) {
                    (Some((_, target_a, fixed_b)), Some(sp)) => {
                        (sp.t0_tick - target_a).abs() < 0.8
                            && (sp.t1_tick - fixed_b).abs() < 1e-3
                            && c.track_passed
                            && c.pins_for_note("n_chuang").iter().any(|p| {
                                p.kind == parhelion_app::PinKind::Duration
                                    && p.status == PinStatus::Effective
                            })
                    }
                    _ => false,
                }
            }
            "preutterance_restored" => {
                let c = self.live_check(editor);
                match (
                    self.preut_check,
                    editor
                        .cache
                        .token_timing_map
                        .get("n_chuang")
                        .and_then(|ts| ts.first()),
                ) {
                    (Some((orig_a, _, fixed_b)), Some(sp)) => {
                        (sp.t0_tick - orig_a).abs() < 0.05
                            && (sp.t1_tick - fixed_b).abs() < 1e-3
                            && c.track_passed
                            && c.pins_for_note("n_chuang").iter().any(|p| {
                                p.kind == parhelion_app::PinKind::Duration
                                    && p.status == PinStatus::Effective
                            })
                    }
                    _ => false,
                }
            }
            "two_selected" => {
                let c = self.live_check(editor);
                let sel_cnt = editor
                    .cache
                    .receipt_plan
                    .as_ref()
                    .map(|p| {
                        p.items
                            .iter()
                            .filter(|it| {
                                it.action != parhelion_app::RepatchAction::Degrade
                                    && !editor.receipt.receipt_unchecked.contains(&it.old_patch_id)
                            })
                            .count()
                    })
                    .unwrap_or(0);
                sel_cnt == 2 && !c.track_passed && editor.editing.pending_gesture.is_none()
            }
            other => {
                self.fail(format!("unknown caption check tag '{other}'"));
            }
        };
        if !ok {
            let c = self.live_check(editor);
            eprintln!("=== CAPTION CHECK FAIL DUMP === tag={tag} text={text} t={t:.3}");
            eprintln!(
                "tool={:?} selected={:?} pending={} preview={} inline={} history_pin={} track_passed={} pins={} vstart={:.1} ppb={:.2} tp={}",
                editor.panels.tool,
                editor.editing.selected,
                editor.editing.pending_gesture.is_some(),
                editor.preview_node.is_some(),
                editor.editing.inline_lyric.is_some(),
                editor.controller.session.history_pin().value(),
                c.track_passed,
                c.pins.len(),
                editor.view.view_start_tick,
                editor.view.px_per_beat,
                editor.view.top_pitch,
            );
            for pv in &c.pins {
                eprintln!(
                    "  pin {} note={} kind={:?} status={:?} offsets={:?} durs={:?}",
                    pv.id,
                    pv.note_id,
                    pv.kind,
                    pv.status,
                    pv.points.iter().map(|p| p.offset_tick).collect::<Vec<_>>(),
                    pv.durations
                        .iter()
                        .map(|d| (d.index, d.duration_tick))
                        .collect::<Vec<_>>()
                );
            }
            let snap = editor.controller.session.snapshot();
            if let Some(tr) = snap.track("lead") {
                for n in &tr.notes {
                    eprintln!(
                        "  note {} {}..{} pitch={} mel={} lyric={:?}",
                        n.id,
                        n.start_tick,
                        n.end_tick,
                        crate::pitch_support::midi_key(&n.content.pitch),
                        n.content.melisma_flag,
                        n.content.lyric
                    );
                }
            }
            self.fail(format!(
                "caption invariant '{tag}' violated by caption '{text}' at t={t:.3}s"
            ));
        }
    }

    pub fn apply_frame(
        &mut self,
        ctx: &egui::Context,
        editor: &mut Editor,
        bus: &mut SequenceAudioBus,
        f: u32,
        t: f64,
    ) {
        if !self.initialized_beats.contains(&0) {
            self.init_scene_view(editor, DemoScene::Studio, ctx);
        }

        let screen = ctx.screen_rect();
        let b_idx = self
            .timeline
            .beats
            .iter()
            .position(|b| t >= b.t0 - 1e-6 && t < b.t1 - 1e-6)
            .unwrap_or(self.timeline.beats.len() - 1);
        if !self.initialized_beats.contains(&b_idx) {
            self.init_beat(b_idx, ctx, editor, bus);
        }
        let b = self.timeline.beats[b_idx].clone();
        let bid = b.id.as_str();

        // 固定垂直几何：bottom_lane 只在 PitchOffset / Duration 间切换（同为 lane_height=168），roll_rect 逐像素恒定。
        editor.guide.guide_panel_visible = false;
        editor.view.lane_height = 168.0;
        editor.view.auto_fit_view = false;
        editor.feedback.toast = None;

        if let Some((vst, ppb, tp)) = Self::viewport_at(&b, t) {
            editor.view.view_start_tick = vst;
            editor.view.px_per_beat = ppb;
            editor.view.top_pitch = tp.floor() as i64;
            editor.view.top_pitch_frac = tp - editor.view.top_pitch as f32;
        }

        let layout = compute_workspace_layout(
            center_area_for(screen),
            editor.panels.show_bottom(),
            editor.view.lane_height,
        );
        let roll_sig = (layout.roll_rect.min.y, layout.roll_rect.max.y, layout.row_h);
        if let Some(exp) = self.expected_roll_frame {
            if (roll_sig.0 - exp.0).abs() > 0.01
                || (roll_sig.1 - exp.1).abs() > 0.01
                || (roll_sig.2 - exp.2).abs() > 0.01
            {
                self.fail(format!(
                    "roll_rect/row_h reflowed: {roll_sig:?} != expected {exp:?} at t={t:.3}"
                ));
            }
        } else {
            self.expected_roll_frame = Some(roll_sig);
        }

        // 章节叠化
        if let Some(ch) = &b.chapter {
            let alpha = if t < ch.t0 || t > ch.t1 {
                0.0
            } else if t < ch.switch_at {
                smooth01((t - ch.t0) / (ch.switch_at - ch.t0).max(1e-6)) as f32
            } else {
                (1.0 - smooth01((t - ch.switch_at) / (ch.t1 - ch.switch_at).max(1e-6))) as f32
            };
            if self.once(
                &format!("chapter_switch_load_{bid}"),
                self.mark_f(&b, "chapter_switch") == f,
            ) && let Some(sc) = &b.switch_scene
            {
                let scene = match sc.as_str() {
                    "split_merge" => DemoScene::SplitMerge,
                    "out_of_range" => DemoScene::OutOfRange,
                    _ => DemoScene::Studio,
                };
                self.init_scene_view(editor, scene, ctx);
                editor.select_single("n_chuang");
            }
            // 切场景 load_scene 会重置 hud，必须在切场景之后再写 chapter_card，避免切换帧 1 帧掉卡闪屏。
            if alpha > 0.004 {
                editor.guide.hud.chapter_card = Some((ch.kicker.clone(), ch.title.clone(), alpha));
            } else {
                editor.guide.hud.chapter_card = None;
            }
        } else {
            editor.guide.hud.chapter_card = None;
        }

        // 品牌收尾落版
        if bid == "end_card" {
            let s0 = self.msec(&b, "endcard_start");
            let s1 = self.msec(&b, "endcard_full");
            editor.guide.hud.end_card = Some(if t < s0 {
                0.0
            } else {
                smooth01((t - s0) / (s1 - s0).max(1e-6)) as f32
            });
        } else {
            editor.guide.hud.end_card = None;
        }

        // A/B 胶囊与键帽窗口
        let active_ab = self.ab_windows.iter().find(|w| t >= w.start && t < w.end);
        editor.guide.hud.ab_pill = active_ab.map(|w| (w.label.clone(), w.is_b, w.start));
        let active_kc = self
            .keycap_windows
            .iter()
            .find(|w| t >= w.start && t < w.end);
        editor.guide.hud.keycaps = active_kc.map(|w| (w.label.clone(), w.start));

        // 预定高亮触发（A/B 中受影响音符唱到的精确时刻）
        let due_hl: Vec<String> = self
            .pending_highlights
            .iter()
            .filter(|(tt, _)| t >= *tt)
            .map(|(_, id)| id.clone())
            .collect();
        if !due_hl.is_empty() {
            self.pending_highlights.retain(|(tt, _)| t < *tt);
            for id in due_hl {
                editor.receipt.highlight_note = Some((id, t));
            }
        }

        // 分镜专属逐帧/懒加载动作
        match bid {
            "open_listen" => {
                let hi_t = self.msec(&b, "hi_yun");
                if self.once("open_hl_yun", t >= hi_t) {
                    editor.receipt.highlight_note = Some(("n_yun".to_owned(), t));
                }
            }
            "move_yun" => {
                let after_drag_f = self.mark_f(&b, "drag_end") + 5;
                if self.once("move_yun_verify_and_schedule", f == after_drag_f) {
                    let snap = editor.controller.session.snapshot();
                    let n = snap
                        .note("lead", "n_yun")
                        .map(|n| (n.start_tick, n.end_tick));
                    if n != Some((3360, 4320)) {
                        self.fail(format!(
                            "drag of n_yun expected (3360,4320), got {n:?} (selected={:?})",
                            editor.editing.selected
                        ));
                    }
                    let pin = editor.controller.session.history_pin();
                    let master = self.master_for_pin(editor, bus, pin);
                    self.place_slice(
                        bus,
                        &master,
                        &self.timeline.slice_defs.moved_bar2,
                        self.msec(&b, "aud_start"),
                        0.85,
                    );
                }
            }
            "lyric_change" => {
                let dbl_t_pre = self.msec(&b, "dbl_at");
                let bs_check_f = ((dbl_t_pre + 0.64) * self.fps).round() as u32;
                if self.once("lyric_inline_open_check", f == bs_check_f)
                    && editor.editing.inline_lyric.is_none()
                {
                    self.fail(format!("inline lyric editor not open before Backspace at frame {f} (selected={:?})", editor.editing.selected));
                }
                let commit_f = self.mark_f(&b, "commit_t");
                if self.once("lyric_change_post_ui", f == commit_f) {
                    let snap = editor.controller.session.snapshot();
                    let lyric = snap
                        .note("lead", "n_chuang")
                        .and_then(|n| n.content.lyric.clone());
                    if lyric.as_deref() != Some("长") {
                        self.fail(format!(
                            "inline lyric commit expected '长', got {lyric:?}, inline={:?}",
                            editor.editing.inline_lyric.is_some()
                        ));
                    }
                    editor.select_single("n_chuang");
                    editor.panels.bottom_lane = BottomLane::Duration;
                    editor.panels.inspector_tab = InspectorTab::Receipt;
                    editor.receipt.conflict_reference = None;
                }
            }
            "lyric_heal_ab" => {
                let apply_f = self.mark_f(&b, "apply_at");
                let listen_f = self.mark_f(&b, "listen_at");
                self.lazy_click_frame(
                    "lyric_apply",
                    f,
                    apply_f,
                    "receipt_apply",
                    editor,
                    Modifiers::NONE,
                );
                if self.once("lyric_heal_check_applied", f == apply_f + 6) {
                    let c = self.live_check(editor);
                    if !c.track_passed || c.effective_count() != 2 {
                        self.fail(format!(
                            "lyric heal expected 2 effective pins, got pass={} eff={}",
                            c.track_passed,
                            c.effective_count()
                        ));
                    }
                    editor.panels.bottom_lane = BottomLane::PitchOffset;
                }
                if self.once("lyric_heal_place_single_listen", f == listen_f - 12) {
                    let mb =
                        self.master_for_pin(editor, bus, editor.controller.session.history_pin());
                    let bar1_def = self.timeline.slice_defs.bar1.clone();
                    self.place_slice(bus, &mb, &bar1_def, self.msec(&b, "listen_at"), 0.85);
                }
            }
            "preutterance" => {
                editor.panels.bottom_lane = BottomLane::Duration;
                let down_f = self.mark_f(&b, "pre_drag_down");
                let up_f = self.mark_f(&b, "pre_drag_up");
                let undo_f = self.mark_f(&b, "undo_at");

                // 真实读取画面上已绘制的前发声左缘句柄矩形中心作为拖拽起点（与用户手点完全一致）。
                // 此时视口早已进入平台期（pre_drag_down - 1.1 起不变），句柄坐标在拖拽期间恒定。
                if !self.executed_once.contains("preut_drag_sched") {
                    let sched_f = down_f.saturating_sub(16);
                    let deadline_f = down_f.saturating_sub(14);
                    if f >= sched_f {
                        if let Some(&hr) = editor.ui_hit_rects.get("pre_handle_n_chuang_0")
                            && let Some((orig_a, fixed_b, min_d, max_d)) = editor
                                .cache
                                .token_timing_map
                                .get("n_chuang")
                                .and_then(|ts| ts.first())
                                .map(|sp| {
                                    (sp.t0_tick, sp.t1_tick, sp.min_dur_tick, sp.max_dur_tick)
                                })
                        {
                            let start_pos = hr.center();
                            let down_t = self.msec(&b, "pre_drag_down");
                            let up_t = self.msec(&b, "pre_drag_up");
                            let ca = center_area_for(ctx.screen_rect());
                            let (vst, ppb, _tp) =
                                Self::viewport_at(&b, down_t).unwrap_or((560.0, 210.0, 78.0));
                            let geom =
                                TimelineGeom::new(ca.left() + KEY_GUTTER, ca.right(), vst, ppb);
                            let orig_d = fixed_b - orig_a;
                            let lo = min_d.clamp(12, 7600).max(12);
                            let hi = max_d.clamp(min_d.clamp(12, 7600), 7680).max(lo);
                            let mut chosen = None;
                            for dx in [-12.0f32, -16.0, -20.0, -24.0] {
                                let end_pos = Pos2::new(start_pos.x + dx, start_pos.y);
                                let cur_tick = geom.x_to_tick(end_pos.x);
                                let raw_d = fixed_b - cur_tick;
                                let snapped = ((raw_d / 4.0).round() as i64) * 4;
                                let exp_dur = snapped.clamp(lo, hi) as f64;
                                if exp_dur > orig_d + 6.0 && end_pos.x > geom.left + 24.0 {
                                    chosen = Some((end_pos, exp_dur));
                                    break;
                                }
                            }
                            if let Some((end_pos, exp_dur)) = chosen {
                                let target_a = fixed_b - exp_dur;
                                self.schedule_drag_note(start_pos, end_pos, down_t, up_t);
                                // 松手后把光标停到条右缘外侧空白带，避免箭头遮住下方 ch 标签首字母或触发悬停提示。
                                let park =
                                    Pos2::new(geom.tick_to_x(fixed_b) + 38.0, start_pos.y - 3.0);
                                self.schedule_move(up_t + 0.22, park, 0.32);
                                self.preut_check = Some((orig_a, target_a, fixed_b));
                                self.executed_once.insert("preut_drag_sched".to_owned());
                            }
                        }
                        if f >= deadline_f && !self.executed_once.contains("preut_drag_sched") {
                            self.fail(
                                "preutterance: pre_handle_n_chuang_0 rect or stretch plan missing before drag",
                            );
                        }
                    }
                }

                if self.once("preut_check_stretched", f == up_f + 6) {
                    if let (Some((_, target_a, fixed_b)), Some(sp)) = (
                        self.preut_check,
                        editor
                            .cache
                            .token_timing_map
                            .get("n_chuang")
                            .and_then(|ts| ts.first()),
                    ) {
                        if (sp.t0_tick - target_a).abs() > 0.8
                            || (sp.t1_tick - fixed_b).abs() > 1e-3
                        {
                            self.fail(format!(
                                "preutterance stretch mismatch after drag: t0={} t1={} expected t0~{} t1={}",
                                sp.t0_tick, sp.t1_tick, target_a, fixed_b
                            ));
                        }
                    } else {
                        self.fail("preutterance check missing token timings after stretch");
                    }
                }

                if self.once(
                    "preut_schedule_ab_pair",
                    f == self.mark_f(&b, "ab_a_start") - 12,
                ) {
                    let ma = match self.preut_master_before.take() {
                        Some(m) => m,
                        None => self.master_for_pin(
                            editor,
                            bus,
                            editor.controller.session.history_pin(),
                        ),
                    };
                    let mb =
                        self.master_for_pin(editor, bus, editor.controller.session.history_pin());
                    let win_def = HeroSliceDef {
                        tick_a: 960,
                        tick_b: 1680,
                        pre: 0.12,
                        post: 0.24,
                    };
                    self.schedule_ab_pair(
                        bus,
                        &ma,
                        &mb,
                        &win_def,
                        self.msec(&b, "ab_a_start"),
                        self.msec(&b, "ab_b_start"),
                        "A · 原前发声",
                        "B · 拉长前发声",
                        Some((1200.0, "n_chuang")),
                    );
                }

                if self.once("preut_check_restored", f == undo_f + 8) {
                    if let (Some((orig_a, _, fixed_b)), Some(sp)) = (
                        self.preut_check,
                        editor
                            .cache
                            .token_timing_map
                            .get("n_chuang")
                            .and_then(|ts| ts.first()),
                    ) {
                        if (sp.t0_tick - orig_a).abs() > 0.05 || (sp.t1_tick - fixed_b).abs() > 1e-3
                        {
                            self.fail(format!(
                                "preutterance undo did not restore original onset start: t0={} expected {}",
                                sp.t0_tick, orig_a
                            ));
                        }
                    } else {
                        self.fail("preutterance check missing token timings after undo");
                    }
                }
            }
            "ch2_split" => {
                let tool_f = self.mark_f(&b, "split_tool_at");
                self.lazy_click_frame(
                    "ch2_split_tool",
                    f,
                    tool_f,
                    "tool_split",
                    editor,
                    Modifiers::NONE,
                );
                let sel_r_f = self.mark_f(&b, "sel_right_at");
                if self.once("ch2_split_verify", f == sel_r_f + 6) {
                    let snap = editor.controller.session.snapshot();
                    let ok_l = snap
                        .note("lead", "n_chuang")
                        .is_some_and(|n| n.end_tick == 1440);
                    let ok_r = snap.track("lead").is_some_and(|tr| {
                        tr.notes
                            .iter()
                            .any(|n| n.start_tick == 1440 && n.content.melisma_flag)
                    });
                    if !ok_l || !ok_r {
                        self.fail(format!(
                            "ch2 split failed: ok_l={ok_l}, ok_r={ok_r}, selected={:?}, pending={}",
                            editor.editing.selected,
                            editor.editing.pending_gesture.is_some()
                        ));
                    }
                    editor.panels.inspector_tab = InspectorTab::Props;
                }
            }
            "draw_bend" => {
                let draw_start_f = self.mark_f(&b, "draw_start");
                let draw_tool_f = (self.msec(&b, "draw_start") - 0.40) * self.fps;
                let draw_tool_down_f = (draw_tool_f.round() as u32).max(1);
                self.lazy_click_frame(
                    "draw_tool_btn",
                    f,
                    draw_tool_down_f,
                    "tool_draw",
                    editor,
                    Modifiers::NONE,
                );
                if self.once("draw_tool_mode_check", f == draw_start_f.saturating_sub(1))
                    && editor.panels.tool != ToolMode::DrawPitch
                {
                    self.fail(format!(
                        "expected DrawPitch tool before hand draw, got {:?}",
                        editor.panels.tool
                    ));
                }
                let draw_end_f = self.mark_f(&b, "draw_end");
                if self.once("draw_stroke_commit_check", f == draw_end_f + 4) {
                    let c0 = self.live_check(editor);
                    let has_pitch_pin = c0.pins.iter().any(|p| {
                        p.kind == parhelion_app::PinKind::PitchOffset
                            && p.status == PinStatus::Effective
                    });
                    if !has_pitch_pin {
                        self.fail(format!("hand-draw stroke did not commit an effective pitch pin (pins={}, note_drag={}, curve_stroke={})", c0.pins.len(), editor.drags.note_drag.is_some(), editor.drags.curve_stroke.is_some()));
                    }
                }

                let dur_pin_f = self.mark_f(&b, "dur_pin_at");
                if f == dur_pin_f {
                    let snap = editor.controller.session.snapshot();
                    let right_id = snap
                        .track("lead")
                        .and_then(|tr| {
                            tr.notes
                                .iter()
                                .find(|n| n.start_tick == 1440)
                                .map(|n| n.id.clone())
                        })
                        .unwrap_or_default();
                    if right_id.is_empty() {
                        self.fail("draw_bend: right half note not found");
                    }
                    let res = editor.controller.session.upsert_pin(
                        editor.displayed_pin,
                        "lead",
                        &right_id,
                        parhelion_app::PinDraft::Duration {
                            index: 0,
                            duration_tick: 96,
                        },
                        &editor.pin_host(),
                    );
                    editor.report_edit(res, "已挂上右半韵母时长 96 tick（约 107 ms）", ctx);
                    editor.displayed_pin = editor.controller.session.history_pin();
                    editor.select_single(&right_id);
                    editor.panels.bottom_lane = BottomLane::Duration;
                    editor.panels.inspector_tab = InspectorTab::Props;
                    self.add_sfx(bus, t + 0.02, UiSfxKind::Snap, 0.5);
                }
                if self.once("draw_bend_verify", f == dur_pin_f + 4) {
                    let c = self.live_check(editor);
                    if !c.track_passed
                        || c.effective_count() != 2
                        || c.lowered_pitch_offsets.is_empty()
                    {
                        self.fail(format!(
                            "draw_bend expected 2 effective pins incl hand-drawn pitch curve, got pass={} eff={} pitch_pins={} pins={}",
                            c.track_passed, c.effective_count(), c.lowered_pitch_offsets.len(), c.pins.len()
                        ));
                    }
                }

                let listen_f = self.mark_f(&b, "listen_at");
                if self.once("draw_bend_listen_right_pins", f == listen_f - 12) {
                    let pin = editor.controller.session.history_pin();
                    let master = self.master_for_pin(editor, bus, pin);
                    let right_def = HeroSliceDef {
                        tick_a: 1200,
                        tick_b: 1760,
                        pre: 0.12,
                        post: 0.22,
                    };
                    self.place_slice(bus, &master, &right_def, self.msec(&b, "listen_at"), 0.85);
                }
            }
            "preflight_merge" => {
                let pf_open_f = self.mark_f(&b, "pf_open_at");
                if f == pf_open_f {
                    self.preflight_pin = editor.controller.session.history_pin().value();
                }
                self.lazy_click_frame(
                    "pf_merge_open",
                    f,
                    pf_open_f,
                    "merge_btn",
                    editor,
                    Modifiers::NONE,
                );

                let confirm_f = self.mark_f(&b, "merge_confirm_at");
                if f == confirm_f {
                    editor.receipt.conflict_reference = None;
                }
                self.lazy_click_frame(
                    "pf_merge_confirm",
                    f,
                    confirm_f,
                    "preflight_confirm",
                    editor,
                    Modifiers::NONE,
                );

                if self.once("pf_merge_post_ui", f == confirm_f + 5) {
                    let c = self.live_check(editor);
                    let plan_items = editor
                        .cache
                        .receipt_plan
                        .as_ref()
                        .map(|p| p.items.len())
                        .unwrap_or(0);
                    if c.track_passed || plan_items != 2 {
                        self.fail(format!("after merge confirm expected 2-item conflict receipt, got pass={} plan_items={plan_items} pins={}", c.track_passed, c.pins.len()));
                    }
                    editor.panels.inspector_tab = InspectorTab::Receipt;
                    editor.panels.bottom_lane = BottomLane::PitchOffset;
                }
                let keep_t = self.msec(&b, "merge_confirm_at") + 0.6;
                if self.once("pf_spotlight_keep", t >= keep_t) {
                    let idx = editor
                        .cache
                        .receipt_plan
                        .as_ref()
                        .and_then(|p| {
                            p.items
                                .iter()
                                .position(|i| i.action == parhelion_app::RepatchAction::Keep)
                        })
                        .unwrap_or(0);
                    editor.guide.card_spotlight.push((idx, t));
                }
                let red_t = self.msec(&b, "merge_confirm_at") + 1.4;
                if self.once("pf_spotlight_red", t >= red_t) {
                    let idx = editor
                        .cache
                        .receipt_plan
                        .as_ref()
                        .and_then(|p| {
                            p.items
                                .iter()
                                .position(|i| i.action == parhelion_app::RepatchAction::Redirect)
                        })
                        .unwrap_or(1);
                    editor.guide.card_spotlight.push((idx, t));
                }
            }
            "explain_redirect" => {
                if self.once("explain_keep_spotlight", t >= self.msec(&b, "keep_hl_at")) {
                    let idx = editor
                        .cache
                        .receipt_plan
                        .as_ref()
                        .and_then(|p| {
                            p.items
                                .iter()
                                .position(|i| i.action == parhelion_app::RepatchAction::Keep)
                        })
                        .unwrap_or(0);
                    editor.guide.card_spotlight.push((idx, t));
                }
                let explain_f = self.mark_f(&b, "explain_at");
                if self.once(
                    "explain_lane_set",
                    f >= explain_f.saturating_sub(20) && f < explain_f,
                ) {
                    editor.panels.bottom_lane = BottomLane::Duration;
                }
                let ridx_ex = editor
                    .cache
                    .receipt_plan
                    .as_ref()
                    .and_then(|p| {
                        p.items
                            .iter()
                            .position(|i| i.action == parhelion_app::RepatchAction::Redirect)
                    })
                    .unwrap_or(1);
                let key_ex = format!("explain_{ridx_ex}");
                let ex_ready = f >= explain_f.saturating_sub(18)
                    && f < explain_f
                    && editor.ui_hit_rects.contains_key(&key_ex);
                if self.once("explain_btn_sched", ex_ready) {
                    let r = editor.ui_hit_rects[&key_ex];
                    self.schedule_click_at(
                        r.center(),
                        explain_f as f64 / self.fps,
                        Modifiers::NONE,
                    );
                } else if f >= explain_f && !self.executed_once.contains("explain_btn_sched") {
                    self.fail(format!(
                        "missing ui_hit_rects '{key_ex}' by explain click frame"
                    ));
                }
                if self.once("explain_active_check", f == explain_f + 6)
                    && editor.receipt.explain_anim.is_none()
                {
                    self.fail("explain_anim not active after clicking 演示移动过程");
                }
            }
            "heal_and_ab" => {
                let apply_f = self.mark_f(&b, "apply_at");
                let check_f = self.mark_f(&b, "check_at");
                if f <= check_f {
                    if let Some(r_idx) = editor.cache.receipt_plan.as_ref().and_then(|p| {
                        p.items
                            .iter()
                            .position(|it| it.action == parhelion_app::RepatchAction::Redirect)
                    }) {
                        let key_cb = format!("receipt_check_{r_idx}");
                        self.lazy_click_frame(
                            "heal_check_redirect_cb",
                            f,
                            check_f,
                            &key_cb,
                            editor,
                            Modifiers::NONE,
                        );
                    } else {
                        self.fail(
                            "heal_and_ab expected a Redirect item in receipt_plan before check",
                        );
                    }
                }
                if self.once("heal_cb_checked_verify", f == check_f + 12)
                    && !editor.receipt.receipt_unchecked.is_empty()
                {
                    self.fail(format!(
                        "heal checkbox click did not clear receipt_unchecked: {}",
                        editor.receipt.receipt_unchecked.len()
                    ));
                }
                self.lazy_click_frame(
                    "heal_apply_btn",
                    f,
                    apply_f,
                    "receipt_apply",
                    editor,
                    Modifiers::NONE,
                );
                if self.once("heal_post_and_ab", f == apply_f + 6) {
                    let c = self.live_check(editor);
                    if !c.track_passed || c.effective_count() != 2 {
                        self.fail(format!(
                            "heal_and_ab expected 2 effective pins after apply, got pass={} eff={}",
                            c.track_passed,
                            c.effective_count()
                        ));
                    }
                    editor.panels.bottom_lane = BottomLane::PitchOffset;
                    editor.panels.inspector_tab = InspectorTab::Receipt;
                    let ma = self.conflict_master(editor, bus);
                    let mb =
                        self.master_for_pin(editor, bus, editor.controller.session.history_pin());
                    let bar1_def = self.timeline.slice_defs.bar1.clone();
                    let ab_a = self.msec(&b, "ab_a_start");
                    let ab_b = self.msec(&b, "ab_b_start");
                    self.schedule_ab_pair(
                        bus,
                        &ma,
                        &mb,
                        &bar1_def,
                        ab_a,
                        ab_b,
                        "A · 手调暂停时",
                        "B · 手调恢复后",
                        Some((1200.0, "n_chuang")),
                    );
                }
            }
            "undo_redo" => {
                let undo_f = self.mark_f(&b, "undo_at");
                let redo_f = self.mark_f(&b, "redo_at");
                if self.once("undo_verify", f == undo_f + 5) {
                    let c = self.live_check(editor);
                    if c.track_passed {
                        self.fail("Ctrl+Z undo did not restore merge conflict");
                    }
                    editor.panels.inspector_tab = InspectorTab::Receipt;
                    editor.panels.bottom_lane = BottomLane::PitchOffset;
                }
                if self.once("redo_verify", f == redo_f + 5) {
                    let c = self.live_check(editor);
                    if !c.track_passed || c.effective_count() != 2 {
                        self.fail("Ctrl+Shift+Z redo did not restore healed state");
                    }
                    editor.panels.inspector_tab = InspectorTab::Receipt;
                }
            }
            "time_machine_ab" => {
                let open_f = self.mark_f(&b, "open_hist_at");
                self.lazy_click_frame(
                    "tm_open_drawer",
                    f,
                    open_f,
                    "history_btn",
                    editor,
                    Modifiers::NONE,
                );

                let pick_f = self.mark_f(&b, "pick_card_at");
                let hist_node = editor
                    .controller
                    .session
                    .history_nodes()
                    .into_iter()
                    .find(|n| n.label.as_deref() == Some("upsert_pins"));
                if let Some(node) = &hist_node {
                    let key = format!("hist_card_{}", node.pin.value());
                    let ready = f >= pick_f.saturating_sub(18)
                        && f < pick_f
                        && editor.panels.history_open
                        && editor.ui_hit_rects.contains_key(&key);
                    if self.once("tm_card_sched", ready) {
                        self.preview_saved_pin = editor.controller.session.history_pin().value();
                        let r = editor.ui_hit_rects[&key];
                        self.schedule_click_at(
                            r.center(),
                            pick_f as f64 / self.fps,
                            Modifiers::NONE,
                        );
                    } else if f >= pick_f && !self.executed_once.contains("tm_card_sched") {
                        self.fail(format!(
                            "history card '{key}' not ready by click frame (history_open={})",
                            editor.panels.history_open
                        ));
                    }
                } else if self.once("tm_node_missing_fail", f >= pick_f) {
                    self.fail("upsert_pins history node not found for time machine preview");
                }
                if self.once("tm_preview_and_audio", f == pick_f + 6) {
                    let Some((hpin, _snap)) = editor.preview_node.clone() else {
                        self.fail("clicking history card did not open read-only preview");
                    };
                    editor.panels.bottom_lane = BottomLane::PitchOffset;
                    // 确保快照内容与现在确实不同（拆分右半 vs 合回整字）
                    let preview_notes = _snap.track("lead").map(|tr| tr.notes.len()).unwrap_or(0);
                    let now_notes = editor
                        .controller
                        .session
                        .snapshot()
                        .track("lead")
                        .map(|tr| tr.notes.len())
                        .unwrap_or(0);
                    if preview_notes == now_notes {
                        self.fail(format!("preview snapshot has same note count {preview_notes} as current — uninformative preview"));
                    }
                    let ma =
                        self.master_for_pin(editor, bus, editor.controller.session.history_pin());
                    let mb = self.master_for_pin(editor, bus, hpin);
                    let bar1_def = self.timeline.slice_defs.bar1.clone();
                    let ab_a = self.msec(&b, "ab_a_start");
                    let ab_b = self.msec(&b, "ab_b_start");
                    self.schedule_ab_pair(
                        bus,
                        &ma,
                        &mb,
                        &bar1_def,
                        ab_a,
                        ab_b,
                        "A · 现在的工程",
                        "B · 历史版本快照",
                        None,
                    );
                }
                // Esc 已在 init 或这里排程：放在这里排程避免 init 时序遗漏
                if self.once(
                    "tm_esc_scheduled",
                    f >= self.mark_f(&b, "esc_at").saturating_sub(18)
                        && f < self.mark_f(&b, "esc_at"),
                ) {
                    self.push_key_tap(self.mark_f(&b, "esc_at"), Key::Escape, Modifiers::NONE);
                }
                let esc_f = self.mark_f(&b, "esc_at");
                if self.once("tm_esc_verify", f == esc_f + 5)
                    && (editor.preview_node.is_some()
                        || editor.controller.session.history_pin().value()
                            != self.preview_saved_pin)
                {
                    self.fail("Esc did not exit preview cleanly or history pin changed");
                }
                let close_f = self.mark_f(&b, "close_hist_at");
                self.lazy_click_frame(
                    "tm_close_drawer",
                    f,
                    close_f,
                    "history_btn",
                    editor,
                    Modifiers::NONE,
                );
            }
            "ch3_split" => {
                let tool_f = self.mark_f(&b, "split_tool_at");
                self.lazy_click_frame(
                    "ch3_split_tool",
                    f,
                    tool_f,
                    "tool_split",
                    editor,
                    Modifiers::NONE,
                );
                let click_f = self.mark_f(&b, "split_click_at");
                if f == click_f {
                    self.preflight_pin = editor.controller.session.history_pin().value();
                }
                if self.once("ch3_preflight_check", f == click_f + 6) {
                    if editor.editing.pending_gesture.is_none() {
                        self.fail(format!(
                            "out-of-range split did not open preflight (note_drag={}, tool={:?})",
                            editor.drags.note_drag.is_some(),
                            editor.panels.tool
                        ));
                    }
                    let snap = editor.controller.session.snapshot();
                    if snap
                        .note("lead", "n_chuang")
                        .is_none_or(|n| n.end_tick != 1680)
                    {
                        self.fail("preflight opened but note was modified before confirm!");
                    }
                }
            }
            "confirm_split_degrade" => {
                let confirm_f = self.mark_f(&b, "confirm_split_at");
                self.lazy_click_frame(
                    "ch3_confirm_split",
                    f,
                    confirm_f,
                    "preflight_confirm",
                    editor,
                    Modifiers::NONE,
                );
                if self.once("ch3_split_post_ui", f == confirm_f + 5) {
                    editor.panels.inspector_tab = InspectorTab::Receipt;
                    editor.panels.bottom_lane = BottomLane::PitchOffset;
                    editor.select_single("n_chuang");
                    editor.panels.inspector_scroll_offset = None;
                    let c = self.live_check(editor);
                    let inapp = c
                        .pins
                        .iter()
                        .filter(|p| p.status == PinStatus::Inapplicable)
                        .count();
                    if inapp != 1 {
                        self.fail(format!(
                            "after out-of-range split expected 1 Inapplicable pin, got {inapp}"
                        ));
                    }
                }
                let verify_f = self.mark_f(&b, "verify_at");
                self.lazy_click_frame(
                    "ch3_verify_btn",
                    f,
                    verify_f,
                    "receipt_verify",
                    editor,
                    Modifiers::NONE,
                );
                if self.once("ch3_verify_scroll", f == verify_f + 6) {
                    if editor.receipt.last_degraded_run.is_none() {
                        self.fail("receipt_verify click did not produce LastDegradedRun");
                    }
                    editor.panels.inspector_scroll_offset = Some(64.0);
                }
            }
            "rescale_and_merge_back" => {
                let rescale_f = self.mark_f(&b, "rescale_at");
                self.lazy_click_frame(
                    "ch3_rescale_btn",
                    f,
                    rescale_f,
                    "receipt_rescale",
                    editor,
                    Modifiers::NONE,
                );
                if self.once("ch3_rescale_verify", f == rescale_f + 6) {
                    let c = self.live_check(editor);
                    if !c.track_passed || c.effective_count() != 2 {
                        self.fail(format!(
                            "rescale did not heal both pins: pass={} eff={}",
                            c.track_passed,
                            c.effective_count()
                        ));
                    }
                    editor.panels.bottom_lane = BottomLane::PitchOffset;
                    editor.panels.inspector_tab = InspectorTab::Receipt;
                    editor.panels.inspector_scroll_offset = None;
                }
                let merge_open_f = self.mark_f(&b, "merge_open_at");
                if f == merge_open_f {
                    self.preflight_pin = editor.controller.session.history_pin().value();
                }
                self.lazy_click_frame(
                    "ch3_remerge_open",
                    f,
                    merge_open_f,
                    "merge_btn",
                    editor,
                    Modifiers::NONE,
                );

                let merge_confirm_f = self.mark_f(&b, "merge_confirm_at");
                if editor.ui_hit_rects.contains_key("preflight_confirm") {
                    self.lazy_click_frame(
                        "ch3_remerge_confirm",
                        f,
                        merge_confirm_f,
                        "preflight_confirm",
                        editor,
                        Modifiers::NONE,
                    );
                } else {
                    // 合并后手调仍全部生效时不弹预检，merge_open_at 已直接完成合并。
                    self.executed_once
                        .insert("lazy_click_ch3_remerge_confirm".to_owned());
                }
                // 在字幕「回到 7 个音符」生效（merge_confirm_at + 0.14）之前的安全落点（+4 帧）兜底确认，保证终态干净
                if f == merge_confirm_f + 4 {
                    let c = self.live_check(editor);
                    if !c.track_passed {
                        editor.apply_repatch_checked(ctx);
                    }
                    editor.panels.inspector_tab = InspectorTab::Receipt;
                    editor.panels.bottom_lane = BottomLane::PitchOffset;
                    editor.editing.selected.clear();
                    editor.editing.draft = None;
                }
                if self.once("ch3_final_seven_verify", f == merge_confirm_f + 6) {
                    let snap = editor.controller.session.snapshot();
                    let count = snap.track("lead").map(|tr| tr.notes.len()).unwrap_or(0);
                    let c = self.live_check(editor);
                    if count != 7 || !c.track_passed {
                        self.fail(format!("final merge expected 7 lead notes and track_passed, got notes={count}, pass={}", c.track_passed));
                    }
                }
            }
            "final_listen" => {
                editor.panels.bottom_lane = BottomLane::PitchOffset;
                editor.panels.inspector_tab = InspectorTab::Receipt;
            }
            "end_card" => {
                editor.panels.bottom_lane = BottomLane::PitchOffset;
                editor.panels.inspector_tab = InspectorTab::Receipt;
            }
            _ => {}
        }

        // 字幕区间（同一帧取覆盖 t 的字幕；Python 已保证互不重叠）
        let mut caption_text: Option<String> = None;
        for c in &b.captions {
            let cf0 = (c.t0 * self.fps).round() as u32;
            let cf1 = (c.t1 * self.fps).round() as u32;
            if f >= cf0 && f < cf1 {
                caption_text = Some(c.text.clone());
                self.verify_caption_check(editor, &c.check, &c.text, t);
            }
        }
        editor.guide.capture_caption = caption_text;

        // 视觉光标与真实排程的指针位置一致
        editor.guide.virtual_cursor = Some((self.cursor_pos_at(t), self.is_pressed_at(t)));
    }
}
