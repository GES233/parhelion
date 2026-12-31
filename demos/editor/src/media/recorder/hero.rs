//! hero 导览分镜编排：由 `tools/build_hero_timeline.py` 生成的单一时间表驱动。
//!
//! - 动作、字幕、旁白与歌声切片全部读取同一份 `hero_timeline.json`；
//! - 鼠标点击、拖动音符、手绘笔迹、快捷键经 `raw_input_hook` 注入真实 egui 事件；
//! - 歌声按 `start_tick = 0` 完整渲染母带后按乐句/气口精确切出，播放头按同一 tick→秒映射推进；
//! - 每帧核验当前字幕对应的模型断言（字幕承诺未改时 `history_pin` 不变、说暂停时确实暂停、说生效时确实生效）。

mod audio;
mod beats_merge;
mod beats_open;
mod beats_split;
mod checks;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::AtomicBool;

use eframe::egui::{self, Key, Modifiers, PointerButton, Pos2, Rect};
use parhelion_app::HistoryPin;
use serde::Deserialize;

use crate::TimelineGeom;
use crate::audio::{StereoPcm, UiSfxKind, render_tracks_stereo};
use crate::pipeline::LEAD_IN_SEC;
use crate::roll::{compute_workspace_layout, note_rect};
use crate::{BottomLane, DemoScene, Editor, InspectorTab, KEY_GUTTER, ToolMode};

use audio::slice_master_exact;
pub(super) use audio::{PlayheadSpan, SequenceAudioBus, SfxEvent, StereoSlice};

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
    crate::ui::chrome::compute_chrome_layout(screen, true).center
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
            "open_listen" | "move_yun" | "lyric_change" | "lyric_heal_ab" | "preutterance"
            | "ch2_split" | "draw_bend" => {
                self.init_beat_open(bid, &b, ctx, editor, bus);
            }
            "preflight_merge" | "explain_redirect" | "heal_and_ab" | "undo_redo"
            | "time_machine_ab" => {
                self.init_beat_merge(bid, &b, ctx, editor, bus);
            }
            "ch3_split"
            | "confirm_split_degrade"
            | "rescale_and_merge_back"
            | "final_listen"
            | "end_card" => {
                self.init_beat_split(bid, &b, ctx, editor, bus);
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
            "open_listen" | "move_yun" | "lyric_change" | "lyric_heal_ab" | "preutterance"
            | "ch2_split" | "draw_bend" => {
                self.apply_frame_open(bid, &b, ctx, editor, bus, f, t);
            }
            "preflight_merge" | "explain_redirect" | "heal_and_ab" | "undo_redo"
            | "time_machine_ab" => {
                self.apply_frame_merge(bid, &b, ctx, editor, bus, f, t);
            }
            "ch3_split"
            | "confirm_split_degrade"
            | "rescale_and_merge_back"
            | "final_listen"
            | "end_card" => {
                self.apply_frame_split(bid, &b, ctx, editor, bus, f, t);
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
