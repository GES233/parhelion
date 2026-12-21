mod pipeline;
mod project;
mod synth;

use std::path::PathBuf;
use std::time::Duration;

use eframe::egui::{self, Color32, FontId, Pos2, Rect, Sense, Stroke, Vec2};
use parhelion_app::{EditOutcome, HistoryPin, NewNote, NoteContent, SvsSession};
use pipeline::{LEAD_IN_SEC, PitchEngineKind};
use synth::{AudioPlayer, PlaybackState, VoiceBody};

const DEFAULT_PROJECT_FILE: &str = "parhelion-demo.json";
const DEFAULT_WAV_FILE: &str = "parhelion-demo.wav";

const LOW: i64 = 48;
const HIGH: i64 = 83;
const ROW: f32 = 24.0;
const KEY: f32 = 58.0;
const RULER: f32 = 32.0;

fn main() -> eframe::Result {
    eprintln!("Parhelion: starting native window");
    eframe::run_native(
        "Parhelion · 调声工作台原型",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default().with_inner_size([1280.0, 820.0]),
            ..Default::default()
        },
        Box::new(|cc| Ok(Box::new(Editor::new(cc)))),
    )
}

struct Draft {
    id: String,
    pin: HistoryPin,
    content: NoteContent,
    lyric: String,
}

struct Editor {
    session: SvsSession,
    track: String,
    draft: Option<Draft>,
    zoom: f32,
    snap: u64,
    serial: u64,
    status: String,
    font_loaded: bool,
    drag_pin: Option<(HistoryPin, f32)>,
    player: AudioPlayer,
    voice_body: VoiceBody,
    pitch_engine: PitchEngineKind,
    preview_bpm: f64,
}

impl Editor {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        eprintln!("Parhelion: initializing editor");
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        let mut fonts = egui::FontDefinitions::default();
        let custom_font = std::env::var("PARHELION_FONT").ok();
        let font = custom_font
            .as_deref()
            .into_iter()
            .chain([
                "C:/Windows/Fonts/msyh.ttc",
                "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
                "/System/Library/Fonts/PingFang.ttc",
            ])
            .find_map(|path| std::fs::read(path).ok());
        let font_loaded = font.is_some();
        eprintln!("Parhelion: Chinese font loaded = {font_loaded}");
        if let Some(bytes) = font {
            fonts
                .font_data
                .insert("chinese".into(), egui::FontData::from_owned(bytes).into());
            for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts
                    .families
                    .entry(family)
                    .or_default()
                    .push("chinese".into());
            }
            cc.egui_ctx.set_fonts(fonts);
        }
        let mut session = SvsSession::new("demo", "lead", 480).expect("valid demo session");
        let mut previous = None;
        for (i, (lyric, pitch)) in [
            ("风", 60),
            ("吹", 62),
            ("过", 64),
            ("窗", 67),
            ("边", 64),
            ("的", 62),
            ("云", 60),
        ]
        .into_iter()
        .enumerate()
        {
            let mut note = NewNote::new(
                format!("seed-{i}"),
                i as u64 * 480,
                (i as u64 + 1) * 480,
                pitch,
            );
            note.content.lyric = Some(lyric.into());
            note.after_id = previous;
            previous = Some(note.id.clone());
            session
                .insert_note(session.history_pin(), "lead", note)
                .expect("valid demo note");
        }
        Self {
            session,
            track: "lead".into(),
            draft: None,
            zoom: 1.0,
            snap: 120,
            serial: 0,
            status: "已载入示例乐句 · 双击空白添加音符，点击音符编辑".into(),
            font_loaded,
            drag_pin: None,
            player: AudioPlayer::new(),
            voice_body: VoiceBody::Female,
            pitch_engine: PitchEngineKind::ChimeraDefault,
            preview_bpm: 120.0,
        }
    }

    fn toggle_playback(&mut self) {
        match self.player.state() {
            PlaybackState::Idle => {
                let snapshot = self.session.snapshot();
                let Some(track) = snapshot.track(&self.track) else {
                    self.status = "未找到当前声乐轨".into();
                    return;
                };
                let notes = track.notes.clone();
                let tpqn = snapshot.timeline.tpqn;
                let pitch_stage = self.pitch_engine.build();
                match self.player.start_render(
                    notes,
                    tpqn,
                    self.preview_bpm,
                    self.voice_body,
                    pitch_stage,
                ) {
                    Ok(()) => self.status = "Chimera 渲染中…".into(),
                    Err(error) => self.status = error,
                }
            }
            PlaybackState::Rendering | PlaybackState::Playing => {
                self.player.stop();
                self.status = "已停止试听".into();
            }
        }
    }

    fn save_to_disk(&mut self) {
        let path = PathBuf::from(DEFAULT_PROJECT_FILE);
        let snapshot = self.session.snapshot();
        self.status = match project::save_project(
            &path,
            &snapshot,
            self.preview_bpm,
            self.voice_body,
            self.pitch_engine,
        ) {
            Ok(()) => format!("已保存工程至 {}", path.display()),
            Err(error) => error,
        };
    }

    fn load_from_disk(&mut self) {
        let path = PathBuf::from(DEFAULT_PROJECT_FILE);
        match project::load_project(&path) {
            Ok(loaded) => {
                self.player.stop();
                self.session = loaded.session;
                self.track = loaded.initial_track;
                self.preview_bpm = loaded.preview_bpm;
                self.voice_body = loaded.voice_body;
                self.pitch_engine = loaded.pitch_engine;
                self.draft = None;
                self.status = format!("已载入工程 {}", path.display());
            }
            Err(error) => self.status = error,
        }
    }

    fn export_wav(&mut self) {
        let path = PathBuf::from(DEFAULT_WAV_FILE);
        self.status = match self.player.export_last_wav(&path) {
            Ok(secs) => format!("已导出 WAV（{secs:.1}s）至 {}", path.display()),
            Err(error) => error,
        };
    }

    fn report(&mut self, result: Result<EditOutcome, parhelion_app::AppError>, action: &str) {
        self.status = match result {
            Ok(outcome) if outcome.changed => action.into(),
            Ok(_) => "内容未变化".into(),
            Err(error) => format!("未修改：{error}"),
        };
    }

    fn select(&mut self, id: &str) {
        let snapshot = self.session.snapshot();
        self.draft = snapshot.note(&self.track, id).map(|note| Draft {
            id: id.into(),
            pin: snapshot.history_pin,
            content: note.content(),
            lyric: note.content.lyric.clone().unwrap_or_default(),
        });
    }

    fn history(&mut self, redo: bool) {
        let result = if redo {
            self.session.redo(self.session.history_pin())
        } else {
            self.session.undo(self.session.history_pin())
        };
        self.report(result, if redo { "已重做" } else { "已撤销" });
        self.draft = None;
        if self.session.snapshot().track(&self.track).is_none() {
            self.track = "lead".into();
        }
    }

    fn roll(&mut self, ui: &mut egui::Ui) {
        let snapshot = self.session.snapshot();
        let Some(track) = snapshot.track(&self.track) else {
            return;
        };
        let beat = 100.0 * self.zoom;
        let ticks = track
            .notes
            .iter()
            .map(|n| n.end_tick)
            .max()
            .unwrap_or(0)
            .saturating_add(1920)
            .max(7680);
        egui::ScrollArea::both()
            .id_salt("piano-roll")
            .show(ui, |ui| {
                let size = Vec2::new(
                    KEY + ticks as f32 / 480.0 * beat,
                    RULER + (HIGH - LOW + 1) as f32 * ROW,
                );
                let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                let painter = ui.painter_at(rect.intersect(ui.clip_rect()));
                for pitch in LOW..=HIGH {
                    let y = rect.top() + RULER + (HIGH - pitch) as f32 * ROW;
                    let black = matches!(pitch % 12, 1 | 3 | 6 | 8 | 10);
                    painter.rect_filled(
                        Rect::from_min_size(Pos2::new(rect.left(), y), Vec2::new(size.x, ROW)),
                        0.0,
                        if black {
                            Color32::from_rgb(24, 29, 38)
                        } else {
                            Color32::from_rgb(31, 37, 47)
                        },
                    );
                    painter.rect_filled(
                        Rect::from_min_size(
                            Pos2::new(rect.left(), y),
                            Vec2::new(KEY - 1.0, ROW - 1.0),
                        ),
                        0.0,
                        if black {
                            Color32::from_gray(25)
                        } else {
                            Color32::from_gray(65)
                        },
                    );
                    if pitch % 12 == 0 {
                        painter.text(
                            Pos2::new(rect.left() + 8.0, y + ROW / 2.0),
                            egui::Align2::LEFT_CENTER,
                            format!("C{}", pitch / 12 - 1),
                            FontId::proportional(12.0),
                            Color32::WHITE,
                        );
                    }
                }
                let steps = ticks / self.snap;
                for step in 0..=steps {
                    let tick = step * self.snap;
                    let x = rect.left() + KEY + tick as f32 / 480.0 * beat;
                    painter.line_segment(
                        [
                            Pos2::new(x, rect.top() + RULER),
                            Pos2::new(x, rect.bottom()),
                        ],
                        Stroke::new(
                            1.0,
                            if tick.is_multiple_of(480) {
                                Color32::from_gray(66)
                            } else {
                                Color32::from_gray(39)
                            },
                        ),
                    );
                    if tick.is_multiple_of(480) {
                        painter.text(
                            Pos2::new(x + 4.0, rect.top() + 16.0),
                            egui::Align2::LEFT_CENTER,
                            format!("{}拍", tick / 480 + 1),
                            FontId::proportional(12.0),
                            Color32::GRAY,
                        );
                    }
                }
                for note in &track.notes {
                    let x = rect.left() + KEY + note.start_tick as f32 / 480.0 * beat;
                    let y = rect.top() + RULER + (HIGH - note.content.pitch) as f32 * ROW;
                    let note_rect = Rect::from_min_size(
                        Pos2::new(x + 1.0, y + 2.0),
                        Vec2::new(
                            ((note.end_tick - note.start_tick) as f32 / 480.0 * beat - 2.0)
                                .max(3.0),
                            ROW - 4.0,
                        ),
                    );
                    let selected = self.draft.as_ref().is_some_and(|d| d.id == note.id);
                    painter.rect_filled(
                        note_rect,
                        4.0,
                        if selected {
                            Color32::from_rgb(147, 220, 204)
                        } else {
                            Color32::from_rgb(67, 149, 139)
                        },
                    );
                    painter
                        .with_clip_rect(note_rect.intersect(ui.clip_rect()))
                        .text(
                            note_rect.left_center() + Vec2::new(7.0, 0.0),
                            egui::Align2::LEFT_CENTER,
                            note.content.lyric.as_deref().unwrap_or("—"),
                            FontId::proportional(15.0),
                            Color32::from_rgb(12, 31, 32),
                        );
                    let hit = ui.interact(
                        note_rect,
                        ui.id().with((&self.track, &note.id)),
                        Sense::click_and_drag(),
                    );
                    if hit.clicked() {
                        self.select(&note.id);
                    }
                    if hit.drag_started() {
                        self.select(&note.id);
                        self.drag_pin = ui
                            .input(|i| i.pointer.press_origin())
                            .map(|origin| (snapshot.history_pin, origin.y));
                    }
                    if hit.dragged() || hit.drag_stopped() {
                        let delta = self
                            .drag_pin
                            .zip(ui.input(|i| i.pointer.interact_pos()))
                            .map_or(0.0, |((_, origin), pos)| pos.y - origin);
                        let pitch =
                            (note.content.pitch - (delta / ROW).round() as i64).clamp(LOW, HIGH);
                        let ghost = note_rect
                            .translate(Vec2::new(0.0, (note.content.pitch - pitch) as f32 * ROW));
                        painter.rect_filled(
                            ghost,
                            4.0,
                            Color32::from_rgba_unmultiplied(180, 240, 215, 150),
                        );
                        if hit.drag_stopped()
                            && let Some((pin, _)) = self.drag_pin.take()
                        {
                            let mut content = note.content();
                            content.pitch = pitch;
                            let result =
                                self.session
                                    .update_note(pin, &self.track, &note.id, content);
                            self.report(result, "已调整音高 · 可一次撤销");
                            self.select(&note.id);
                        }
                    }
                    hit.on_hover_text(format!(
                        "{} · MIDI {} · {}–{} tick",
                        note.content.lyric.as_deref().unwrap_or("未填词"),
                        note.content.pitch,
                        note.start_tick,
                        note.end_tick
                    ));
                }
                if let Some(secs) = self.player.playback_seconds() {
                    let song_sec = (secs - LEAD_IN_SEC).max(0.0);
                    let playhead_beats = song_sec * (self.preview_bpm / 60.0);
                    let playhead_x = rect.left() + KEY + playhead_beats as f32 * beat;
                    if playhead_x >= rect.left() + KEY && playhead_x <= rect.right() {
                        painter.line_segment(
                            [
                                Pos2::new(playhead_x, rect.top()),
                                Pos2::new(playhead_x, rect.bottom()),
                            ],
                            Stroke::new(2.0, Color32::from_rgb(245, 95, 95)),
                        );
                    }
                }
                if response.double_clicked()
                    && let Some(pos) = response.interact_pointer_pos()
                {
                    if pos.x < rect.left() + KEY || pos.y < rect.top() + RULER {
                        return;
                    }
                    let tick = (((pos.x - rect.left() - KEY) / beat * 480.0) as u64 / self.snap)
                        * self.snap;
                    let pitch = HIGH - ((pos.y - rect.top() - RULER) / ROW) as i64;
                    if !(LOW..=HIGH).contains(&pitch) {
                        return;
                    }
                    self.serial += 1;
                    let id = format!("note-{}", self.serial);
                    let mut note = NewNote::new(&id, tick, tick + self.snap, pitch);
                    note.after_id = track
                        .notes
                        .iter()
                        .filter(|n| n.start_tick <= tick)
                        .max_by_key(|n| n.start_tick)
                        .map(|n| n.id.clone());
                    let result = self
                        .session
                        .insert_note(snapshot.history_pin, &self.track, note);
                    let ok = result.is_ok();
                    self.report(result, "已添加音符");
                    if ok {
                        self.select(&id);
                    }
                }
            });
    }
}

impl eframe::App for Editor {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if let Some(result) = self.player.poll() {
            self.status = match result {
                Ok(message) | Err(message) => message,
            };
        }
        if !matches!(self.player.state(), PlaybackState::Idle) {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
        if !ctx.wants_keyboard_input() {
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Z)) {
                self.history(false);
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Y)) {
                self.history(true);
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::S)) {
                self.save_to_disk();
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Space)) {
                self.toggle_playback();
            }
        }
        let snapshot = self.session.snapshot();
        egui::TopBottomPanel::top("toolbar").show(ctx, |ui| {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.heading("PARHELION");
                ui.label("调声工作台 / 交互原型");
                ui.separator();
                if ui
                    .add_enabled(snapshot.can_undo, egui::Button::new("撤销"))
                    .clicked()
                {
                    self.history(false);
                }
                if ui
                    .add_enabled(snapshot.can_redo, egui::Button::new("重做"))
                    .clicked()
                {
                    self.history(true);
                }
                ui.separator();
                let play_label = match self.player.state() {
                    PlaybackState::Idle => "▶ 试听",
                    PlaybackState::Rendering => "⏳ 渲染中…",
                    PlaybackState::Playing => "⏹ 停止",
                };
                if ui.button(play_label).clicked() {
                    self.toggle_playback();
                }
                egui::ComboBox::from_id_salt("voice-body")
                    .width(68.0)
                    .selected_text(self.voice_body.label())
                    .show_ui(ui, |ui| {
                        for body in VoiceBody::ALL {
                            ui.selectable_value(&mut self.voice_body, body, body.label());
                        }
                    });
                egui::ComboBox::from_id_salt("pitch-engine")
                    .width(132.0)
                    .selected_text(self.pitch_engine.label())
                    .show_ui(ui, |ui| {
                        for engine in PitchEngineKind::ALL {
                            ui.selectable_value(&mut self.pitch_engine, engine, engine.label());
                        }
                    });
                ui.label("试听 BPM");
                ui.add(
                    egui::DragValue::new(&mut self.preview_bpm)
                        .range(40.0..=240.0)
                        .speed(1.0)
                        .max_decimals(0),
                );
                ui.separator();
                if ui.button("保存").clicked() {
                    self.save_to_disk();
                }
                if ui.button("打开").clicked() {
                    self.load_from_disk();
                }
                if ui
                    .add_enabled(
                        self.player.has_rendered_audio(),
                        egui::Button::new("导出 WAV"),
                    )
                    .clicked()
                {
                    self.export_wav();
                }
                ui.separator();
                egui::ComboBox::from_label("吸附")
                    .selected_text(format!("1/{}", 1920 / self.snap))
                    .show_ui(ui, |ui| {
                        for tick in [120, 240, 480] {
                            ui.selectable_value(&mut self.snap, tick, format!("1/{}", 1920 / tick));
                        }
                    });
                ui.add(egui::Slider::new(&mut self.zoom, 0.5..=2.5).text("缩放"));
            });
            ui.add_space(8.0);
        });
        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(&self.status);
                ui.separator();
                ui.weak("Chimera 物理建模引擎 · 空格键试听/停止 · Ctrl+S 保存工程");
            });
            if !self.font_loaded {
                ui.colored_label(
                    Color32::YELLOW,
                    "CJK font missing: set PARHELION_FONT to a Chinese font file.",
                );
            }
        });
        egui::SidePanel::left("tracks")
            .exact_width(160.0)
            .show(ctx, |ui| {
                ui.add_space(12.0);
                ui.heading("声乐轨");
                ui.add_space(12.0);
                for track in &snapshot.tracks {
                    if ui
                        .selectable_label(
                            self.track == track.id,
                            format!("{}  ·  {} 音符", track.id, track.notes.len()),
                        )
                        .clicked()
                    {
                        self.track = track.id.clone();
                        self.draft = None;
                    }
                }
                ui.add_space(16.0);
                if ui.button("＋ 添加声乐轨").clicked() {
                    self.serial += 1;
                    let id = format!("vocal-{}", self.serial);
                    let result = self.session.add_vocal_track(snapshot.history_pin, &id);
                    if result.is_ok() {
                        self.track = id;
                        self.draft = None;
                    }
                    self.report(result, "已添加声乐轨");
                }
            });
        egui::SidePanel::right("inspector")
            .exact_width(230.0)
            .show(ctx, |ui| {
                ui.add_space(12.0);
                ui.heading("音符");
                ui.add_space(12.0);
                let mut apply = false;
                if let Some(draft) = &mut self.draft {
                    ui.label("歌词");
                    ui.text_edit_singleline(&mut draft.lyric);
                    ui.add_space(12.0);
                    ui.label("音高 · MIDI");
                    ui.add(egui::DragValue::new(&mut draft.content.pitch).range(LOW..=HIGH));
                    ui.add_space(12.0);
                    if let Some(note) = snapshot.note(&self.track, &draft.id) {
                        ui.weak(format!(
                            "起点 {} tick\n长度 {} tick",
                            note.start_tick,
                            note.end_tick - note.start_tick
                        ));
                    }
                    ui.add_space(16.0);
                    apply = ui.button("应用修改").clicked();
                    ui.weak("一次应用对应一次撤销；切换音符会放弃未应用的输入。");
                } else {
                    ui.label("点击音符查看和编辑。\n双击卷帘空白处添加音符。");
                }
                if apply && let Some(draft) = &mut self.draft {
                    draft.content.lyric = if draft.lyric.is_empty() {
                        None
                    } else {
                        Some(draft.lyric.clone())
                    };
                    let id = draft.id.clone();
                    let result = self.session.update_note(
                        draft.pin,
                        &self.track,
                        &id,
                        draft.content.clone(),
                    );
                    let ok = result.is_ok();
                    self.report(result, "已应用音符修改");
                    if ok {
                        self.select(&id);
                    }
                }
                ui.separator();
                ui.weak("上下拖动音符调整音高。横向移动、时值拉伸、曲线与音素编辑尚未接入。");
            });
        egui::CentralPanel::default().show(ctx, |ui| self.roll(ui));
    }
}
