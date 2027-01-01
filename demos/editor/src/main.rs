#![forbid(unsafe_code)]

mod app;
mod media;
mod ui;

pub(crate) use editor_core::{adapter, audio, pipeline, pitch_support, project, tempo};

use app::controller;
use app::state::*;
use audio::{curve, phonetics, synth};
use project::midi;
use ui::chrome::pill_label;
use ui::state::*;
use ui::{icons, note_strip, roll, theme};

#[cfg(feature = "demo-harness")]
use app::scenes::demo_right_pitch_points;
#[cfg(feature = "demo-harness")]
use media::Recorder;
pub(crate) use tempo::RenderTempoMap;

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::time::Duration;

use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Stroke, StrokeKind, Vec2};
use parhelion_app::{
    AppError, EditOutcome, HistoryPin, InitialTrack, LocalPoint, MeterMap, NewNote, NoteContent,
    NoteRetime, PinDraft, PinHost, PinStatus, PinUpsert, RepatchPreview, SessionSnapshot,
    SvsSession,
};
use parhelion_host::WorkspaceScopedMinter;

use curve::DisplayCurves;
use icons::Icon;
use phonetics::PhonemeToken;
use pipeline::{PitchEngineKind, RenderJob};
use synth::{AudioPlayer, PlaybackState, VoiceBody};
use theme::*;

const GOOD_GREEN_LEFT: Color32 = Color32::from_rgb(108, 204, 158);
const TPQN_DEFAULT: u64 = 480;
const DEFAULT_BPM_MILLI: u64 = 112_000;
const DEFAULT_PROJECT_PATH: &str = "parhelion-studio-project.json";
const DEFAULT_WAV_PATH: &str = "parhelion-preview.wav";
pub const KEY_GUTTER: f32 = 56.0;
pub const RULER_H: f32 = 34.0;
pub const LOW_PITCH: i64 = 36;
pub const HIGH_PITCH: i64 = 88;
pub const MIN_EDIT_PITCH: i64 = 24;
pub const MAX_EDIT_PITCH: i64 = 108;
pub const VISIBLE_PITCH_ROWS: i64 = 19;
/// 横向缩放的唯一范围与百分比基准，工具栏、滚轮与适应视图共用。
pub const PX_PER_BEAT_DEFAULT: f32 = 76.0;
pub const PX_PER_BEAT_MIN: f32 = 28.0;
pub const PX_PER_BEAT_MAX: f32 = 260.0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ToolMode {
    Select,
    DrawPitch,
    Split,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BottomLane {
    PitchOffset,
    Duration,
    Custom(String),
    Hidden,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InspectorTab {
    Props,
    Receipt,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DemoScene {
    Studio,
    Follow,
    SplitMerge,
    OutOfRange,
}

impl DemoScene {
    pub const ALL: [Self; 4] = [
        Self::Studio,
        Self::Follow,
        Self::SplitMerge,
        Self::OutOfRange,
    ];

    pub const fn title(self) -> &'static str {
        match self {
            Self::Studio => "自由工作台",
            Self::Follow => "① 弯音跟着音符走",
            Self::SplitMerge => "② 拆开，再合回",
            Self::OutOfRange => "③ 放不下的点",
        }
    }

    pub const fn subtitle(self) -> &'static str {
        match self {
            Self::Studio => "完整示例 · 带尾音手调",
            Self::Follow => "横移、改词、改读音的不同命运",
            Self::SplitMerge => "拆字手调 → 合回冲突 → 明牌对账",
            Self::OutOfRange => "超范围不硬塞 · 不截断",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StatusKind {
    Info,
    Good,
    Warn,
    Error,
}

impl StatusKind {
    pub const fn color(self) -> Color32 {
        match self {
            Self::Info => SKY,
            Self::Good => HUMAN_GOLD,
            Self::Warn => SAND,
            Self::Error => CORAL,
        }
    }
}

#[derive(Clone, Debug)]
pub struct NoteDraft {
    pub track_id: String,
    pub note_id: String,
    pub opened_pin: HistoryPin,
    pub lyric: String,
    pub initial_lyric: String,
    pub pitch: parhelion::pitch::Pitch,
    pub initial_pitch: parhelion::pitch::Pitch,
    pub melisma: bool,
    pub initial_melisma: bool,
    pub explicit_text: String,
    pub initial_explicit_text: String,
    pub duration_index: u64,
    pub duration_value: i64,
    pub initial_duration_value: i64,
}

impl NoteDraft {
    pub fn note_dirty(&self) -> bool {
        self.lyric != self.initial_lyric
            || self.pitch != self.initial_pitch
            || self.melisma != self.initial_melisma
            || self.explicit_text != self.initial_explicit_text
    }

    pub fn duration_dirty(&self) -> bool {
        self.duration_value != self.initial_duration_value
    }

    pub fn content(&self) -> NoteContent {
        NoteContent {
            pitch: self.pitch.clone(),
            lyric: if self.lyric.trim().is_empty() {
                None
            } else {
                Some(self.lyric.trim().to_owned())
            },
            explicit_phonemes: if self.explicit_text.trim().is_empty() {
                None
            } else {
                Some(phonetics::explicit_phonemes_from_input(&self.explicit_text))
            },
            melisma_flag: self.melisma,
        }
    }
}

pub struct PendingGesture {
    pub request: parhelion_app::GestureRequest,
    pub preview: parhelion_app::GesturePreview,
    pub expected: HistoryPin,
    pub title: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileModalMode {
    Open,
    SaveAs,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoteDragKind {
    Move,
    ResizeLeft,
    ResizeRight,
}

#[derive(Clone)]
pub struct DragNoteOrigin {
    pub id: String,
    pub start: u64,
    pub end: u64,
    pub pitch: parhelion::pitch::Pitch,
}

#[derive(Clone)]
pub struct MarqueeState {
    pub origin: Pos2,
    pub current: Pos2,
    pub base_selected: Vec<String>,
    pub additive: bool,
}

pub struct NoteDragState {
    pub track_id: String,
    pub note_id: String,
    pub kind: NoteDragKind,
    pub origin_mouse: Pos2,
    pub origin_start: u64,
    pub origin_end: u64,
    pub origin_pitch: parhelion::pitch::Pitch,
    pub expected: HistoryPin,
    pub preview_start: u64,
    pub preview_end: u64,
    pub preview_pitch: parhelion::pitch::Pitch,
    /// 拖动开始时参与本次变动的全部音符（多选移动时包含整组）。
    pub origins: Vec<DragNoteOrigin>,
    /// 当前帧预览（也是松手提交）的音符位置与音高。
    pub preview_notes: Vec<DragNoteOrigin>,
}

pub struct ParamPointDrag {
    pub track_id: String,
    pub note_id: String,
    pub point_index: usize,
    pub points: Vec<LocalPoint>,
    pub expected: HistoryPin,
}

pub struct DurationBoundaryDrag {
    pub track_id: String,
    pub note_id: String,
    pub index: u64,
    /// 拖动时保持不动的另一端点 tick（前发声左拖时固定右端 b，其余右拖时固定左端 a）。
    pub fixed_abs_tick: f64,
    pub drag_left_edge: bool,
    pub duration_tick: i64,
    pub min_dur_tick: i64,
    pub max_dur_tick: i64,
    pub expected: HistoryPin,
}

pub struct BoundaryHit {
    pub x: f32,
    pub y: f32,
    pub note_id: String,
    pub index: u64,
    pub fixed_abs_tick: f64,
    pub drag_left_edge: bool,
    pub duration_tick: i64,
    pub min_dur_tick: i64,
    pub max_dur_tick: i64,
}

pub struct CurveStroke {
    pub track_id: String,
    pub note_id: String,
    pub points: Vec<LocalPoint>,
    pub expected: HistoryPin,
    pub from_lane: bool,
}

pub struct InlineLyric {
    pub track_id: String,
    pub note_id: String,
    pub text: String,
    pub opened_pin: HistoryPin,
    pub focus_set: bool,
}

#[derive(Clone, Debug)]
pub struct LastRepatchSummary {
    pub applied_count: u64,
    pub cursor_after: HistoryPin,
    pub degraded_left: usize,
}

pub struct LastDegradedRun {
    pub checked_count: usize,
    pub history_pin_before: HistoryPin,
    pub history_pin_after: HistoryPin,
    pub node_count_before: usize,
    pub node_count_after: usize,
}

pub struct ExplainAnim {
    pub item_index: usize,
    pub started_at: f64,
}

pub const EXPLAIN_ANIM_SEC: f64 = 1.2;

/// 解释动画统一生命周期：0..0.65s 缓动移动，0.65..0.90s 落点停留，0.90..1.20s 全部元素同步渐隐。
/// 纯函数只读 elapsed，绘制期间绝不清理状态（清理由 `Editor::update` 在 UI 画完后执行）。
pub fn explain_phase(elapsed: f64) -> (f32, f32) {
    if elapsed < 0.0 {
        return (0.0, 0.0);
    }
    if elapsed < 0.65 {
        let x = (elapsed / 0.65).clamp(0.0, 1.0) as f32;
        let p = x * x * (3.0 - 2.0 * x);
        (p, 1.0)
    } else if elapsed < 0.9 {
        (1.0, 1.0)
    } else if elapsed < EXPLAIN_ANIM_SEC {
        let x = ((elapsed - 0.9) / 0.3).clamp(0.0, 1.0) as f32;
        let a = 1.0 - (x * x * (3.0 - 2.0 * x));
        (1.0, a)
    } else {
        (1.0, 0.0)
    }
}

/// 顶部前景 HUD 叠层（只用于成片导览与可选交互提示，不影响任何面板几何）。
#[derive(Clone, Debug, Default)]
pub struct OverlayHud {
    /// `(键帽文字如 "Ctrl+Z", 按下开始模拟秒)`
    pub keycaps: Option<(String, f64)>,
    /// `(胶囊文案, 是否 B 面, 出现时间)`：A/B 紧挨对比标记。
    pub ab_pill: Option<(String, bool, f64)>,
    /// `(眉题, 章节主标题, alpha 0..1)`：章节过渡压暗叠化。
    pub chapter_card: Option<(String, String, f32)>,
    /// 品牌收尾落版 alpha 0..1。
    pub end_card: Option<f32>,
}

/// 冲突未解决时保存的试听参照（用于痊愈后真正的 A/B：A 听暂停态，B 听恢复态）。
#[derive(Clone)]
pub struct ConflictReference {
    pub jobs: Vec<(String, RenderJob)>,
    pub captured_at_pin: u64,
    pub label: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AuditionMode {
    CurrentPins,
    CurrentProjectNow,
    BaseOnly,
    ConflictReference,
}

#[derive(Clone, Copy, Debug)]
pub struct TimelineGeom {
    pub left: f32,
    pub right: f32,
    pub view_start_tick: f64,
    pub px_per_tick: f32,
}

impl TimelineGeom {
    pub fn new(left: f32, right: f32, view_start_tick: f64, px_per_beat: f32) -> Self {
        Self {
            left,
            right,
            view_start_tick,
            px_per_tick: (px_per_beat / TPQN_DEFAULT as f32).max(0.01),
        }
    }

    pub fn tick_to_x(&self, tick: f64) -> f32 {
        self.left + (tick - self.view_start_tick) as f32 * self.px_per_tick
    }

    pub fn x_to_tick(&self, x: f32) -> f64 {
        self.view_start_tick + ((x - self.left) / self.px_per_tick) as f64
    }
}

pub fn app_error_zh(error: &AppError) -> String {
    match error {
        AppError::StaleHistory { .. } => {
            "面板不是最新状态：期间发生了新的编辑或撤销。你的输入已保留，本次未提交。".to_owned()
        }
        AppError::TrackNotFound { .. } => "目标轨道已不存在（可能已被撤销）。".to_owned(),
        AppError::NoteNotFound { .. } => "目标音符已不存在（可能已被删除或合并）。".to_owned(),
        AppError::NothingToUndo => "已经在最早记录，没有可撤销的内容".to_owned(),
        AppError::NothingToRedo => "没有可重做的内容".to_owned(),
        AppError::Rejected(reason) if !reason.is_ascii() => reason.clone(),
        AppError::Rejected(_) => "内核拒绝了这次编辑，工程与历史均未改动".to_owned(),
        AppError::Gesture(error) => {
            let debug = format!("{error:?}");
            if debug.starts_with("InvalidSplitPoint") {
                return "切分点必须严格位于音符内部（不能落在音符首尾）".to_owned();
            }
            if debug.starts_with("IdsNotAdjacent") {
                return "合并只接受身份空间中相邻的音符；请点选相邻音符后再合并".to_owned();
            }
            if debug.starts_with("NoteOverlap") {
                return "目标时间区间与已有音符重叠，本次未写入".to_owned();
            }
            if debug.starts_with("DuplicateId") {
                return "新音符 ID 与历史记录冲突（请用系统建议的新 ID）".to_owned();
            }
            if debug.starts_with("EmptySelection") {
                return "请先选择至少一个音符".to_owned();
            }
            "手势不满足内核规则，工程未改动".to_owned()
        }
        AppError::Pin(error) => {
            let debug = format!("{error:?}");
            if debug.starts_with("PitchOffsetOutOfRange") {
                return "手调点超出了当前音符的长度（未截断、未删除）".to_owned();
            }
            if debug.starts_with("SegmentRefMismatch") {
                return "手调引用的成员归属与当前字组对应不上".to_owned();
            }
            if debug.starts_with("PatchNotAlive") {
                return "目标手调已被移除（旧 ID 不可复用）".to_owned();
            }
            if debug.starts_with("MissingPhonologyDigest") {
                return "缺少音系信息，无法建立字音对应".to_owned();
            }
            if debug.contains("StalePin") {
                return "乐谱状态已更新：请基于最新乐谱重试（本次未提交）".to_owned();
            }
            "手调操作被内核拒绝，工程与历史均未改动".to_owned()
        }
        AppError::InvariantViolation(_) => "内部状态校验未通过，操作已取消".to_owned(),
    }
}

pub type MemberPhonemeLabels = (String, String, String);

pub struct EditorApp {
    panels: PanelState,
    receipt: ReceiptState,
    feedback: Feedback,
    cache: ProjectionCache,
    playback: Playback,
    files: ProjectFiles,
    custom_curve_specs: Vec<parhelion::pin_lifecycle::SvsCurveSpec>,
    editing: EditingState,
    controller: controller::SessionController,
    pub displayed_pin: HistoryPin,

    pub preview_node: Option<(HistoryPin, SessionSnapshot)>,

    pub scene: DemoScene,
    pub frame_time: f64,

    pub host_mint: &'static (dyn Fn(u64, u64) -> String + 'static),
    seam_ports: &'static SeamHostPorts,

    // 纯界面瞬态（位于 ui/state.rs），后续拆双 crate 时可直接外提到 GUI 壳层。
    guide: GuideState,
    drags: DragState,
    view: Viewport,
    pub ui_hit_rects: HashMap<String, egui::Rect>,

    #[cfg(feature = "demo-harness")]
    recorder: Recorder,
}

/// 过渡别名：桌面壳层与旧调用点逐步迁移到 `EditorApp`。
pub type Editor = EditorApp;

fn static_mint_port() -> &'static (dyn Fn(u64, u64) -> String + 'static) {
    let minter =
        WorkspaceScopedMinter::new("parhelion-studio-demo").expect("non-empty workspace id");
    // 每个进程一次进程级只读宿主端口；场景切换复用同一引用，不重复分配。
    Box::leak(Box::new(move |seq: u64, idx: u64| minter.mint(seq, idx)))
}

struct SeamPortSnapshot {
    graphs: project::TrackGraphs,
    source_digests: std::collections::BTreeMap<String, String>,
    default_phonemes: parhelion_app::TrackPhonemeProbeFn<'static>,
}

type SeamSchemaBoxFn = Box<
    dyn Fn(&str, Option<parhelion_app::GenerationGraphRef>) -> Option<parhelion::seam::SeamSchema>
        + Send
        + Sync,
>;
type SourcePhBoxFn = Box<dyn Fn(&str) -> Option<Option<String>> + Send + Sync>;
type SourceProbeBoxFn = Box<
    dyn Fn(&str, &str, &[parhelion_app::NoteView]) -> parhelion_app::TrackPhonemeProbe
        + Send
        + Sync,
>;

struct SeamHostPorts {
    snapshot: std::sync::Arc<std::sync::Mutex<SeamPortSnapshot>>,
    schema_for: SeamSchemaBoxFn,
    source_ph: SourcePhBoxFn,
    source_probe: SourceProbeBoxFn,
}

fn seam_source_digests(
    graphs: &project::TrackGraphs,
) -> std::collections::BTreeMap<String, String> {
    let mut digests = std::collections::BTreeMap::new();
    for archive in graphs.values() {
        let graph_id = archive.reference().graph_id;
        let mut revision = 0_u64;
        loop {
            let Ok(instance) =
                archive.resolve(parhelion_app::GenerationGraphRef { graph_id, revision })
            else {
                break;
            };
            for node in &instance.spec().stages {
                if node.kind != "chimera.phonemize" {
                    continue;
                }
                if let Some(dependency) = &node.dependency {
                    // 只用来源节点声明的词表/算法资源哈希与来源槽名做窄化，不含 exe 哈希。
                    let mut payload = format!("{}\0{}", dependency.version, node.id);
                    for (key, value) in &dependency.resources {
                        if key != "builtin-executable" {
                            payload.push_str(&format!("\0{key}={value}"));
                        }
                    }
                    digests.insert(
                        node.id.clone(),
                        parhelion_host::tagged_sha256(
                            "parhelion.seam-source-phonology.v1",
                            payload.as_bytes(),
                        ),
                    );
                }
            }
            revision += 1;
        }
    }
    digests
}

impl SeamHostPorts {
    fn new() -> &'static Self {
        let snapshot = std::sync::Arc::new(std::sync::Mutex::new(SeamPortSnapshot {
            graphs: project::TrackGraphs::new(),
            source_digests: std::collections::BTreeMap::new(),
            default_phonemes: std::sync::Arc::new(|_, _| {
                parhelion_app::TrackPhonemeProbe::unsupported("接缝来源 probe 尚未初始化")
            }),
        }));
        let schema_snapshot = snapshot.clone();
        let ph_snapshot = snapshot.clone();
        let probe_snapshot = snapshot.clone();
        Box::leak(Box::new(Self {
            snapshot,
            schema_for: Box::new(move |track_id, reference| {
                let snapshot = schema_snapshot.lock().expect("seam port mutex");
                controller::resolve_seam_schema_in(&snapshot.graphs, track_id, reference)
            }),
            source_ph: Box::new(move |source| {
                ph_snapshot
                    .lock()
                    .expect("seam port mutex")
                    .source_digests
                    .get(source)
                    .map(|digest| Some(digest.clone()))
            }),
            source_probe: Box::new(move |track_id, source, notes| {
                let default_phonemes = {
                    let snapshot = probe_snapshot.lock().expect("seam port mutex");
                    if !snapshot.source_digests.contains_key(source) {
                        None
                    } else {
                        Some(snapshot.default_phonemes.clone())
                    }
                };
                match default_phonemes {
                    Some(probe) => probe(track_id, notes),
                    None => parhelion_app::TrackPhonemeProbe::unsupported(format!(
                        "未配置接缝来源槽 {source} 的音素 probe"
                    )),
                }
            }),
        }))
    }

    fn refresh(
        &self,
        graphs: &project::TrackGraphs,
        default_phonemes: parhelion_app::TrackPhonemeProbeFn<'static>,
    ) {
        let mut snapshot = self.snapshot.lock().expect("seam port mutex");
        snapshot.source_digests = seam_source_digests(graphs);
        snapshot.graphs = graphs.clone();
        snapshot.default_phonemes = default_phonemes;
    }
}

impl Editor {
    pub fn is_sequence_capture(&self) -> bool {
        #[cfg(feature = "demo-harness")]
        {
            self.recorder.is_sequence()
        }
        #[cfg(not(feature = "demo-harness"))]
        {
            false
        }
    }

    fn new(
        cc: &eframe::CreationContext<'_>,
        #[cfg(feature = "demo-harness")] recorder: Recorder,
        initial_scene: Option<DemoScene>,
    ) -> Self {
        theme::configure(&cc.egui_ctx);
        #[cfg(feature = "demo-harness")]
        let capture_mode = recorder.is_capturing();
        #[cfg(not(feature = "demo-harness"))]
        let capture_mode = false;
        let mut editor = Self::with_audio_mode(capture_mode);
        #[cfg(feature = "demo-harness")]
        {
            editor.recorder = recorder;
        }
        if let Some(scene) = initial_scene {
            editor.load_scene(scene);
            editor.feedback.toast = None;
        }
        if capture_mode {
            editor.set_status("确定性离线渲染模式", StatusKind::Info);
        }
        editor
    }

    fn with_audio_mode(offline: bool) -> Self {
        let host_mint = static_mint_port();
        let seam_ports = SeamHostPorts::new();
        let session = SvsSession::new("parhelion-studio", "lead", TPQN_DEFAULT)
            .expect("default empty project is valid");
        let initial_pin = session.history_pin();
        let ui = UiState::new(offline);
        let mut editor = Self {
            panels: PanelState::new(),
            receipt: ReceiptState::new(),
            feedback: Feedback::new(),
            cache: ProjectionCache::new(),
            playback: Playback::new(offline),
            files: ProjectFiles::new(initial_pin),
            custom_curve_specs: Vec::new(),
            editing: EditingState::new(),
            controller: controller::SessionController::new(session)
                .expect("built-in Chimera adapter DAG must be valid"),
            displayed_pin: initial_pin,
            preview_node: None,
            scene: DemoScene::Studio,
            frame_time: 0.0,
            host_mint,
            seam_ports,
            guide: ui.guide,
            drags: ui.drags,
            view: ui.view,
            ui_hit_rects: ui.hit_rects,
            #[cfg(feature = "demo-harness")]
            recorder: Recorder::default(),
        };
        editor.select_first_note_or_clear();
        editor
    }

    pub fn pin_host(&self) -> PinHost<'static> {
        let snapshot = self.controller.session.snapshot();
        let mut graphs = std::collections::BTreeMap::new();
        let mut providers = std::collections::BTreeMap::new();
        for track in &snapshot.tracks {
            if let Ok(Some(graph)) = self.controller.graph_for(track) {
                graphs.insert(track.id.clone(), graph);
            }
            providers.insert(
                track.id.clone(),
                self.controller.track_provider_for(&track.id),
            );
        }
        let adapters = self.controller.adapters.clone();
        let phonemes: parhelion_app::TrackPhonemeProbeFn<'static> =
            std::sync::Arc::new(move |track_id, notes| {
                let provider = providers
                    .get(track_id)
                    .map(String::as_str)
                    .or_else(|| adapters.default_id())
                    .unwrap_or("chimera.physical");
                let Some(adapter) = adapters.get(provider) else {
                    return parhelion_app::TrackPhonemeProbe::unsupported(format!(
                        "未找到引擎 adapter：{provider}"
                    ));
                };
                if let Some(graph) = graphs.get(track_id) {
                    return adapter.probe_track_phonemes(track_id, notes, graph);
                }
                match adapter.dag_spec().instantiate() {
                    Ok(graph) => adapter.probe_track_phonemes(track_id, notes, &graph),
                    Err(error) => parhelion_app::TrackPhonemeProbe::unsupported(format!(
                        "引擎默认图实例化失败：{error}"
                    )),
                }
            });
        self.seam_ports
            .refresh(&self.controller.track_graphs, phonemes.clone());
        PinHost {
            digest: &parhelion_host::pin_base_digest,
            voicebank_digest: adapter::dependencies::voicebank_digest(),
            phonology_digest: adapter::dependencies::phonology_digest(),
            phonemes,
            seam_schema_for: Some(&*self.seam_ports.schema_for),
            source_phonology: Some(&*self.seam_ports.source_ph),
            source_phonemes: Some(&*self.seam_ports.source_probe),
            mint_id: self.host_mint,
        }
    }

    pub fn now_seconds(&self) -> f64 {
        self.guide.sim_time_override.unwrap_or(self.frame_time)
    }

    pub fn set_status(&mut self, message: impl Into<String>, kind: StatusKind) {
        self.feedback.status = message.into();
        self.feedback.status_kind = kind;
    }

    pub fn flash(&mut self, message: impl Into<String>, kind: StatusKind) {
        let msg = message.into();
        let now = self.now_seconds();
        self.set_status(msg.clone(), kind);
        self.feedback.toast = Some((msg, kind, now));
    }

    pub fn top_pitch_f(&self) -> f32 {
        self.view.top_pitch as f32 + self.view.top_pitch_frac
    }

    pub fn display_snapshot(&self) -> SessionSnapshot {
        self.preview_node
            .as_ref()
            .map(|(_, snap)| snap.clone())
            .unwrap_or_else(|| self.controller.session.snapshot())
    }
}

pub fn track_display_name(snapshot: &SessionSnapshot, id: &str) -> String {
    if let Some(name) = snapshot.track(id).and_then(|track| track.name.as_ref()) {
        return name.clone();
    }
    match id {
        "lead" => "主旋律".to_owned(),
        "harmony" => "和声伴唱".to_owned(),
        other => other.to_owned(),
    }
}

/// 按轨道在工程中的顺序取强调色；未知轨道退回主色。
pub fn track_accent_for(snap: &SessionSnapshot, track_id: &str) -> Color32 {
    snap.tracks
        .iter()
        .position(|t| t.id == track_id)
        .map(track_accent)
        .unwrap_or(SKY)
}

fn main() -> eframe::Result {
    #[cfg(feature = "demo-harness")]
    let (initial_scene, recorder, is_capture) = {
        let args: Vec<String> = std::env::args().collect();
        let (scene, recorder) = Recorder::from_args(&args);
        let is_capture = recorder.is_capturing();
        (scene, recorder, is_capture)
    };
    #[cfg(not(feature = "demo-harness"))]
    let (initial_scene, is_capture): (Option<DemoScene>, bool) = (None, false);
    // 125% DPI 下 1536×864 逻辑点 = 1920×1080 物理像素；无边框避免标题栏挤占工作区。
    let initial_size = if is_capture {
        Vec2::new(1536.0, 864.0)
    } else {
        Vec2::new(1440.0, 840.0)
    };
    let position = if is_capture {
        egui::pos2(0.0, 0.0)
    } else {
        egui::pos2(24.0, 24.0)
    };
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Parhelion Studio · 幻日调声台")
        .with_inner_size(initial_size)
        .with_min_inner_size([1120.0, 700.0])
        .with_position(position);
    if is_capture {
        viewport = viewport.with_decorations(false);
    }
    eframe::run_native(
        "Parhelion Studio · 幻日调声台",
        eframe::NativeOptions {
            viewport,
            // 演示与截图程序不使用历史窗口几何持久化，确保每次启动尺寸精确可复现。
            persist_window: false,
            ..Default::default()
        },
        Box::new(move |cc| {
            #[cfg(feature = "demo-harness")]
            let app = Editor::new(cc, recorder, initial_scene);
            #[cfg(not(feature = "demo-harness"))]
            let app = Editor::new(cc, initial_scene);
            Ok(Box::new(app))
        }),
    )
}

impl eframe::App for Editor {
    fn persist_egui_memory(&self) -> bool {
        false
    }

    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let frame_t0 = std::time::Instant::now();
        self.frame_time = ctx.input(|i| i.time);
        // 跨帧跟踪 IME 组合态，与 egui-winit 的 Enabled/Commit/Disabled 生命周期一致：
        // 防止 Preedit 在上一帧、Enter 在下一帧到达时绕过单帧 Ime 事件检查提前提交歌词。
        for ev in ctx.input(|i| i.events.clone()) {
            if let egui::Event::Ime(ime) = ev {
                match ime {
                    egui::ImeEvent::Enabled => self.editing.ime_composing = true,
                    egui::ImeEvent::Commit(_) | egui::ImeEvent::Disabled => {
                        self.editing.ime_composing = false
                    }
                    egui::ImeEvent::Preedit(_) => {}
                }
            }
        }
        // 截图回读与确定性脚本推进放在最前，保证每个逻辑帧只推进一次模拟时间。
        #[cfg(feature = "demo-harness")]
        Recorder::before_ui(self, ctx);

        self.synchronize_render_context();
        self.poll_playback();

        self.displayed_pin = self.controller.session.history_pin();
        let is_seq_cap = self.is_sequence_capture();
        #[cfg(feature = "demo-harness")]
        let cap_drives = self.recorder.drives_simulation();
        #[cfg(not(feature = "demo-harness"))]
        let cap_drives = false;
        if !cap_drives || is_seq_cap {
            // 序列模式同样运行真实快捷键处理，使注入的 Ctrl+Z / Esc / V 等事件走真实处理路径。
            self.handle_shortcuts(ctx);
            if !cap_drives
                && (!matches!(self.playback.player.state(), PlaybackState::Idle)
                    || self.receipt.explain_anim.is_some()
                    || self.receipt.highlight_note.is_some()
                    || self.feedback.toast.is_some())
            {
                ctx.request_repaint_after(Duration::from_millis(16));
            }
        }

        let cache_t0 = std::time::Instant::now();
        self.refresh_caches();
        let cache_ms = cache_t0.elapsed().as_secs_f64() * 1000.0;
        self.ui_hit_rects.clear();
        let snap_t0 = std::time::Instant::now();
        let snapshot = self.controller.session.snapshot();
        let snap_ms = snap_t0.elapsed().as_secs_f64() * 1000.0;
        let mut chrome_ms = 0.0;
        let mut inspector_ms = 0.0;
        let mut roll_ms = 0.0;

        // 固定桌面骨架：同一根 Ui 按精确矩形切分并独立裁剪，杜绝面板互相撑开错位。
        egui::CentralPanel::default()
            .frame(frame_fill(CHROME_BG, 0, 0))
            .show(ctx, |root| {
                let screen = root.max_rect();
                let is_seq_capture = self.is_sequence_capture();
                let chrome = crate::ui::chrome::compute_chrome_layout(screen, is_seq_capture);
                let top_rect = chrome.top;
                let status_rect = chrome.status;
                let left_rect = chrome.left;
                let right_rect = chrome.right;
                let center_rect = chrome.center;

                let t_chrome = std::time::Instant::now();
                self.draw_top_bar(root, top_rect, ctx, &snapshot);
                if !is_seq_capture {
                    self.draw_status_bar(root, status_rect, ctx, &snapshot);
                }
                self.draw_left_panel(root, left_rect, ctx, &snapshot);
                chrome_ms = t_chrome.elapsed().as_secs_f64() * 1000.0;

                root.painter().rect_filled(right_rect, 0.0, PANEL_BG);
                root.painter().line_segment(
                    [right_rect.left_top(), right_rect.left_bottom()],
                    Stroke::new(1.0, BORDER_SUBTLE),
                );
                let mut right_ui = root.new_child(
                    egui::UiBuilder::new()
                        .max_rect(right_rect)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                right_ui.set_clip_rect(right_rect);
                let t_inspector = std::time::Instant::now();
                self.draw_inspector_panel(&mut right_ui, ctx);
                inspector_ms = t_inspector.elapsed().as_secs_f64() * 1000.0;

                let mut center_ui = root.new_child(
                    egui::UiBuilder::new()
                        .max_rect(center_rect)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                center_ui.set_clip_rect(center_rect);
                let t_roll = std::time::Instant::now();
                self.draw_center_workspace(&mut center_ui, ctx);
                roll_ms = t_roll.elapsed().as_secs_f64() * 1000.0;
            });

        let t_modals = std::time::Instant::now();
        self.draw_modals(ctx);
        self.draw_track_dialog(ctx);
        self.draw_timeline_editor(ctx);
        self.synchronize_render_context();
        self.draw_toast(ctx);
        self.draw_screen_overlays(ctx);
        let modals_ms = t_modals.elapsed().as_secs_f64() * 1000.0;

        // 动画状态在全部 UI 画完之后统一按模拟时间清理，杜绝右栏先画先清导致卷帘跳没。
        let now = self.now_seconds();
        if self
            .receipt
            .explain_anim
            .as_ref()
            .is_some_and(|a| now - a.started_at >= EXPLAIN_ANIM_SEC)
        {
            self.receipt.explain_anim = None;
        }
        if self
            .receipt
            .highlight_note
            .as_ref()
            .is_some_and(|(_, at)| now - *at >= EXPLAIN_ANIM_SEC)
        {
            self.receipt.highlight_note = None;
        }
        self.guide
            .card_spotlight
            .retain(|(_, at)| now - *at < EXPLAIN_ANIM_SEC);

        #[cfg(feature = "demo-harness")]
        Recorder::after_ui(self, ctx);

        let total_ms = frame_t0.elapsed().as_secs_f64() * 1000.0;
        if total_ms >= 8.0 && std::env::var_os("PARHELION_PERF").is_some() {
            let note_count: usize = snapshot.tracks.iter().map(|t| t.notes.len()).sum();
            if let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open("parhelion-perf.log")
            {
                use std::io::Write as _;
                let _ = writeln!(
                    file,
                    "[perf] total={total_ms:.1}ms | cache={cache_ms:.1} snap={snap_ms:.1} chrome={chrome_ms:.1} inspector={inspector_ms:.1} roll={roll_ms:.1} modals={modals_ms:.1} | tracks={} notes={note_count}",
                    snapshot.tracks.len()
                );
            }
        }
    }

    #[cfg(feature = "demo-harness")]
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        self.recorder.raw_input(ctx, raw_input);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_startup_is_empty_lead_project_and_scene_load_is_explicit() {
        let mut editor = Editor::with_audio_mode(true);
        let pin = editor.controller.session.history_pin();
        let snap = editor.controller.session.snapshot();
        assert_eq!(snap.tracks.len(), 1);
        assert_eq!(snap.tracks[0].id, "lead");
        assert!(snap.tracks[0].notes.is_empty());
        assert_eq!(snap.timeline.tpqn, TPQN_DEFAULT);
        assert!(snap.timeline.tempo_events.is_empty());
        assert!(!snap.can_undo && !snap.can_redo);
        assert_eq!(editor.editing.track, "lead");
        assert!(editor.editing.selected.is_empty());
        assert!(editor.editing.draft.is_none());
        assert_eq!(editor.displayed_pin, pin);
        assert_eq!(editor.files.saved_history_pin, Some(pin));
        assert_eq!(
            editor.feedback.status,
            "空工程 · 双击空白插入音符或打开/导入工程"
        );
        let check = editor
            .controller
            .session
            .inspect_pins("lead", &editor.pin_host())
            .unwrap();
        assert!(check.pins.is_empty());

        editor.load_scene(DemoScene::Studio);
        let loaded = editor.controller.session.snapshot();
        assert_eq!(loaded.tracks.len(), 2);
        assert_eq!(loaded.track("lead").unwrap().notes.len(), 7);
        assert_eq!(loaded.track("harmony").unwrap().notes.len(), 2);
        assert_eq!(
            editor
                .controller
                .session
                .inspect_pins("lead", &editor.pin_host())
                .unwrap()
                .pins
                .len(),
            2
        );
    }
}
