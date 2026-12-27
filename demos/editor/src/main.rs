#![forbid(unsafe_code)]

mod adapter;
mod audio;
#[cfg(feature = "demo-harness")]
mod automation;
mod controller;
mod curve;
#[cfg(feature = "demo-harness")]
mod hero;
mod icons;
mod inspector;
mod midi;
mod phonetics;
mod pipeline;
mod project;
mod roll;
mod synth;
mod theme;

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::time::Duration;

use eframe::egui::{self, Align2, Color32, CornerRadius, Pos2, Rect, Stroke, StrokeKind, Vec2};
use parhelion_app::{
    AppError, EditOutcome, HistoryPin, InitialTrack, LocalPoint, NewNote, NoteContent, NoteRetime,
    PinDraft, PinHost, PinStatus, PinUpsert, RepatchPreview, SessionSnapshot, SvsSession,
};
use parhelion_host::WorkspaceScopedMinter;

use curve::DisplayCurves;
use icons::Icon;
use phonetics::{PhonemeToken, note_tokens};
use pipeline::{PitchEngineKind, RenderJob};
use synth::{AudioPlayer, PlaybackState, VoiceBody};
use theme::*;

const GOOD_GREEN_LEFT: Color32 = Color32::from_rgb(108, 204, 158);
const TPQN_DEFAULT: u64 = 480;
const DEFAULT_BPM_MILLI: u64 = 112_000;
const DEFAULT_PROJECT_PATH: &str = "parhelion-studio-project.json";
const DEFAULT_WAV_PATH: &str = "parhelion-preview.wav";
const VOICEBANK_DIGEST: &str = "chimera.physical-model.preview.v1";
const PHONOLOGY_DIGEST: &str = "parhelion.mandarin.phonology.v1";
pub const KEY_GUTTER: f32 = 56.0;
pub const RULER_H: f32 = 34.0;
pub const LOW_PITCH: i64 = 36;
pub const HIGH_PITCH: i64 = 88;
pub const VISIBLE_PITCH_ROWS: i64 = 19;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ToolMode {
    Select,
    DrawPitch,
    Split,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BottomLane {
    PitchOffset,
    Duration,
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
    pub pitch: i64,
    pub initial_pitch: i64,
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
            pitch: self.pitch,
            lyric: if self.lyric.trim().is_empty() {
                None
            } else {
                Some(self.lyric.trim().to_owned())
            },
            explicit_phonemes: if self.explicit_text.trim().is_empty() {
                None
            } else {
                Some(
                    self.explicit_text
                        .split_whitespace()
                        .map(|code| ("zh".to_owned(), code.to_owned()))
                        .collect(),
                )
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

pub struct NoteDragState {
    pub track_id: String,
    pub note_id: String,
    pub kind: NoteDragKind,
    pub origin_mouse: Pos2,
    pub origin_start: u64,
    pub origin_end: u64,
    pub origin_pitch: i64,
    pub expected: HistoryPin,
    pub preview_start: u64,
    pub preview_end: u64,
    pub preview_pitch: i64,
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

pub struct Editor {
    pub session: SvsSession,
    pub displayed_pin: HistoryPin,
    pub saved_history_pin: HistoryPin,
    pub track: String,
    pub selected: Vec<String>,
    pub draft: Option<NoteDraft>,
    pub draft_error: Option<String>,
    pub inline_lyric: Option<InlineLyric>,
    pub ime_composing: bool,
    pub last_roll_click: Option<(Pos2, f64, Option<String>)>,
    pub last_lane_click: Option<(Pos2, f64)>,

    pub tool: ToolMode,
    pub bottom_lane: BottomLane,
    pub inspector_tab: InspectorTab,
    pub inspector_scroll_offset: Option<f32>,
    pub snap: u64,
    pub view_start_tick: f64,
    pub px_per_beat: f32,
    pub top_pitch: i64,
    /// 运镜平滑纵向行偏移（0..1 行小数部分），避免 top_pitch 整数取整造成整行跳变。
    pub top_pitch_frac: f32,
    pub lane_height: f32,
    pub show_base_curve: bool,
    pub show_final_curve: bool,
    pub show_other_tracks: bool,
    pub scale_highlight: bool,
    pub reduced_motion: bool,
    pub developer_mode: bool,
    pub phoneme_ipa_mode: bool,
    pub history_open: bool,
    pub preview_node: Option<(HistoryPin, SessionSnapshot)>,

    pub pending_gesture: Option<PendingGesture>,
    pub receipt_unchecked: BTreeSet<String>,
    pub last_repatch_done: Option<LastRepatchSummary>,
    pub last_degraded_run: Option<LastDegradedRun>,
    pub explain_anim: Option<ExplainAnim>,
    pub highlight_note: Option<(String, f64)>,

    pub scene: DemoScene,
    pub status: String,
    pub status_kind: StatusKind,
    pub toast: Option<(String, StatusKind, f64)>,
    pub project_path: String,
    pub wav_path: String,
    pub file_modal: Option<FileModalMode>,
    pub file_path_input: String,
    pub saved_flash_at: Option<f64>,

    pub player: AudioPlayer,
    pub voice_body: VoiceBody,
    pub pitch_engine: PitchEngineKind,
    pub preview_rate: f32,
    pub cursor_tick: u64,
    pub was_playing: bool,

    pub note_drag: Option<NoteDragState>,
    pub param_drag: Option<ParamPointDrag>,
    pub curve_stroke: Option<CurveStroke>,
    pub pan_drag: Option<(Pos2, f64, i64)>,
    pub duration_boundary_drag: Option<DurationBoundaryDrag>,

    // 缓存只在对应键变化时重算，避免逐帧音素规划造成抖动或卡顿。
    pub score_cache_key: Option<(HistoryPin, String)>,
    pub check_cache: Option<parhelion_app::PinCheckReport>,
    pub phoneme_cache: HashMap<String, Vec<PhonemeToken>>,
    pub curve_cache_key: Option<(HistoryPin, String, u64, PitchEngineKind, VoiceBody)>,
    pub curves: DisplayCurves,
    pub token_dur_map: HashMap<String, Vec<f64>>,
    pub token_timing_map: HashMap<String, Vec<crate::pipeline::TokenTiming>>,
    pub member_labels_before: HashMap<u64, (String, Vec<MemberPhonemeLabels>)>,
    pub conflict_reference: Option<ConflictReference>,
    pub card_spotlight: Vec<(usize, f64)>,
    pub guide_panel_visible: bool,
    pub hud: OverlayHud,
    pub ui_hit_rects: HashMap<String, egui::Rect>,
    pub receipt_key: Option<(HistoryPin, String, Vec<String>)>,
    pub receipt_plan: Option<RepatchPreview>,

    pub host_mint: &'static (dyn Fn(u64, u64) -> String + 'static),
    pub adapters: adapter::AdapterRegistry,
    #[cfg(feature = "demo-harness")]
    pub capture: Option<automation::CaptureRunner>,
    #[cfg(feature = "demo-harness")]
    pub play: Option<automation::PlayDriver>,
    pub sim_time_override: Option<f64>,
    pub virtual_playhead_tick: Option<f64>,
    pub virtual_cursor: Option<(Pos2, bool)>,
    pub capture_caption: Option<String>,
    pub auto_fit_view: bool,
}

fn static_mint_port() -> &'static (dyn Fn(u64, u64) -> String + 'static) {
    let minter =
        WorkspaceScopedMinter::new("parhelion-studio-demo").expect("non-empty workspace id");
    // 每个进程一次进程级只读宿主端口；场景切换复用同一引用，不重复分配。
    Box::leak(Box::new(move |seq: u64, idx: u64| minter.mint(seq, idx)))
}

fn base_tracks() -> Vec<InitialTrack> {
    let mk = |id: &str, lyric: &str, start: u64, end: u64, pitch: i64, melisma: bool| {
        let mut n = NewNote::new(id, start, end, pitch);
        n.content.lyric = Some(lyric.to_owned());
        n.content.melisma_flag = melisma;
        n
    };
    let lead = vec![
        mk("n_feng", "风", 0, 480, 62, false),
        mk("n_chui", "吹", 480, 960, 64, false),
        mk("n_guo", "过", 960, 1200, 66, false),
        mk("n_chuang", "窗", 1200, 1680, 69, false),
        // 1680..1920 是句中换气休止
        mk("n_bian", "边", 1920, 2400, 67, false),
        mk("n_de", "的", 2400, 2880, 64, false),
        mk("n_yun", "云", 2880, 3840, 62, false),
    ];
    let harmony = vec![
        mk("h_pad1", "啊", 0, 1680, 57, false),
        mk("h_pad2", "啊", 1920, 3840, 50, false),
    ];
    vec![
        InitialTrack {
            id: "lead".to_owned(),
            notes: lead,
        },
        InitialTrack {
            id: "harmony".to_owned(),
            notes: harmony,
        },
    ]
}

/// 切片②右半手调的 3 点平滑弯音曲线（局部偏移均在右半 240 tick 内，PCHIP 平滑穿过各点）。
pub fn demo_right_pitch_points() -> Vec<LocalPoint> {
    vec![
        LocalPoint {
            offset_tick: 24,
            value_milli: -150,
        },
        LocalPoint {
            offset_tick: 104,
            value_milli: 650,
        },
        LocalPoint {
            offset_tick: 188,
            value_milli: 1250,
        },
    ]
}

fn demo_yun_bend_points() -> Vec<LocalPoint> {
    vec![
        LocalPoint {
            offset_tick: 48,
            value_milli: -250,
        },
        LocalPoint {
            offset_tick: 240,
            value_milli: 150,
        },
        LocalPoint {
            offset_tick: 560,
            value_milli: 450,
        },
        LocalPoint {
            offset_tick: 840,
            value_milli: 1050,
        },
    ]
}

fn scene_initial_pins(scene: DemoScene) -> Vec<PinUpsert> {
    match scene {
        DemoScene::Studio => vec![
            PinUpsert::new(
                "lead",
                "n_yun",
                PinDraft::PitchOffset(demo_yun_bend_points()),
            ),
            PinUpsert::new(
                "lead",
                "n_chuang",
                PinDraft::Duration {
                    index: 0,
                    duration_tick: 108,
                },
            ),
        ],
        DemoScene::Follow => vec![
            PinUpsert::new(
                "lead",
                "n_yun",
                PinDraft::PitchOffset(vec![
                    LocalPoint {
                        offset_tick: 48,
                        value_milli: -350,
                    },
                    LocalPoint {
                        offset_tick: 320,
                        value_milli: 450,
                    },
                    LocalPoint {
                        offset_tick: 760,
                        value_milli: 1250,
                    },
                ]),
            ),
            PinUpsert::new(
                "lead",
                "n_chuang",
                PinDraft::Duration {
                    index: 0,
                    duration_tick: 108,
                },
            ),
        ],
        DemoScene::SplitMerge => Vec::new(),
        DemoScene::OutOfRange => vec![
            PinUpsert::new(
                "lead",
                "n_chuang",
                PinDraft::PitchOffset(vec![
                    LocalPoint {
                        offset_tick: 40,
                        value_milli: -500,
                    },
                    LocalPoint {
                        offset_tick: 180,
                        value_milli: 300,
                    },
                    LocalPoint {
                        offset_tick: 300,
                        value_milli: 1100,
                    },
                ]),
            ),
            PinUpsert::new(
                "lead",
                "n_yun",
                PinDraft::PitchOffset(demo_yun_bend_points()),
            ),
        ],
    }
}

fn scene_session(scene: DemoScene, host: &PinHost<'_>) -> SvsSession {
    SvsSession::from_score(
        "parhelion-studio-demo",
        base_tracks(),
        TPQN_DEFAULT,
        Some(DEFAULT_BPM_MILLI),
        scene_initial_pins(scene),
        host,
    )
    .expect("built-in scene score is valid")
}

impl Editor {
    pub fn is_sequence_capture(&self) -> bool {
        #[cfg(feature = "demo-harness")]
        {
            self.capture.as_ref().is_some_and(|c| c.is_sequence())
        }
        #[cfg(not(feature = "demo-harness"))]
        {
            false
        }
    }

    pub fn new(
        cc: &eframe::CreationContext<'_>,
        #[cfg(feature = "demo-harness")] capture: Option<automation::CaptureRunner>,
        initial_scene: Option<DemoScene>,
    ) -> Self {
        theme::configure(&cc.egui_ctx);
        #[cfg(feature = "demo-harness")]
        let capture_mode = capture.is_some();
        #[cfg(not(feature = "demo-harness"))]
        let capture_mode = false;
        let offline = capture_mode;
        let mut adapters = adapter::AdapterRegistry::new();
        adapters
            .register(std::sync::Arc::new(adapter::chimera::ChimeraAdapter::new()))
            .expect("built-in Chimera adapter DAG must be valid");
        let session = scene_session(
            DemoScene::Studio,
            &PinHost {
                digest: &parhelion_host::pin_base_digest,
                voicebank_digest: Some(VOICEBANK_DIGEST),
                phonology_digest: Some(PHONOLOGY_DIGEST),
                phonemes: &phonetics::kernel_phonemes,
                mint_id: static_mint_port(),
            },
        );
        let initial_pin = session.history_pin();
        let mut editor = Self {
            session,
            displayed_pin: initial_pin,
            saved_history_pin: initial_pin,
            track: "lead".to_owned(),
            selected: Vec::new(),
            draft: None,
            draft_error: None,
            inline_lyric: None,
            ime_composing: false,
            last_roll_click: None,
            last_lane_click: None,
            tool: ToolMode::Select,
            bottom_lane: BottomLane::PitchOffset,
            inspector_tab: InspectorTab::Props,
            inspector_scroll_offset: None,
            snap: 120,
            view_start_tick: 0.0,
            px_per_beat: 76.0,
            top_pitch: 74,
            top_pitch_frac: 0.0,
            lane_height: 168.0,
            show_base_curve: true,
            show_final_curve: true,
            show_other_tracks: true,
            scale_highlight: true,
            reduced_motion: false,
            developer_mode: false,
            phoneme_ipa_mode: false,
            history_open: false,
            preview_node: None,
            pending_gesture: None,
            receipt_unchecked: BTreeSet::new(),
            last_repatch_done: None,
            last_degraded_run: None,
            explain_anim: None,
            highlight_note: None,
            scene: DemoScene::Studio,
            status: "示例乐句「风吹过窗边的云」已载入 · 点空格试听，或画一道暖金手调".to_owned(),
            status_kind: StatusKind::Info,
            toast: None,
            project_path: DEFAULT_PROJECT_PATH.to_owned(),
            wav_path: DEFAULT_WAV_PATH.to_owned(),
            file_modal: None,
            file_path_input: DEFAULT_PROJECT_PATH.to_owned(),
            saved_flash_at: None,
            player: if offline {
                AudioPlayer::offline_only()
            } else {
                AudioPlayer::new()
            },
            voice_body: VoiceBody::Female,
            pitch_engine: PitchEngineKind::Portamento,
            preview_rate: 1.0,
            cursor_tick: 0,
            was_playing: false,
            note_drag: None,
            param_drag: None,
            curve_stroke: None,
            pan_drag: None,
            duration_boundary_drag: None,
            score_cache_key: None,
            check_cache: None,
            phoneme_cache: HashMap::new(),
            curve_cache_key: None,
            curves: DisplayCurves::default(),
            token_dur_map: HashMap::new(),
            token_timing_map: HashMap::new(),
            member_labels_before: HashMap::new(),
            conflict_reference: None,
            card_spotlight: Vec::new(),
            guide_panel_visible: true,
            hud: OverlayHud::default(),
            ui_hit_rects: HashMap::new(),
            receipt_key: None,
            receipt_plan: None,
            host_mint: static_mint_port(),
            adapters,
            #[cfg(feature = "demo-harness")]
            capture,
            #[cfg(feature = "demo-harness")]
            play: automation::PlayDriver::from_args(&std::env::args().collect::<Vec<_>>()),
            sim_time_override: None,
            virtual_playhead_tick: None,
            virtual_cursor: None,
            capture_caption: None,
            auto_fit_view: true,
        };
        if capture_mode {
            editor.px_per_beat = 108.0;
            editor.lane_height = 190.0;
            editor.top_pitch = 78;
            editor.top_pitch_frac = 0.0;
        }
        editor.select_single_on("lead", "n_yun");
        if let Some(scene) = initial_scene.filter(|s| *s != DemoScene::Studio) {
            editor.load_scene(scene, &cc.egui_ctx);
            editor.toast = None;
        }
        if capture_mode {
            editor.set_status("确定性离线渲染模式", StatusKind::Info);
        }
        editor
    }

    pub fn pin_host(&self) -> PinHost<'static> {
        PinHost {
            digest: &parhelion_host::pin_base_digest,
            voicebank_digest: Some(VOICEBANK_DIGEST),
            phonology_digest: Some(PHONOLOGY_DIGEST),
            phonemes: &phonetics::kernel_phonemes,
            mint_id: self.host_mint,
        }
    }

    pub fn now_seconds(&self, ctx: &egui::Context) -> f64 {
        self.sim_time_override
            .unwrap_or_else(|| ctx.input(|i| i.time))
    }

    pub fn set_status(&mut self, message: impl Into<String>, kind: StatusKind) {
        self.status = message.into();
        self.status_kind = kind;
    }

    pub fn flash(&mut self, message: impl Into<String>, kind: StatusKind, ctx: &egui::Context) {
        let msg = message.into();
        let now = self.now_seconds(ctx);
        self.set_status(msg.clone(), kind);
        self.toast = Some((msg, kind, now));
    }

    pub fn project_bpm_milli(&self) -> u64 {
        self.session
            .snapshot()
            .timeline
            .tempo_events
            .iter()
            .find(|event| event.tick == 0)
            .map(|event| event.milli_bpm)
            .unwrap_or(DEFAULT_BPM_MILLI)
    }

    pub fn project_bpm(&self) -> f64 {
        self.project_bpm_milli() as f64 / 1000.0
    }

    pub fn playback_bpm(&self) -> f64 {
        self.project_bpm() * f64::from(self.preview_rate)
    }

    pub fn check_current(&self) -> parhelion_app::PinCheckReport {
        if let Some(check) = &self.check_cache
            && self
                .score_cache_key
                .as_ref()
                .is_some_and(|(_, t)| t == &self.track)
        {
            return check.clone();
        }
        self.session
            .inspect_pins(&self.track, &self.pin_host())
            .unwrap_or_default()
    }

    pub fn note_pin_count(&self, note_id: &str) -> usize {
        self.check_cache
            .as_ref()
            .map(|check| check.pins_for_note(note_id).len())
            .unwrap_or(0)
    }

    pub fn note_has_effective_pitch(&self, note_id: &str) -> bool {
        self.check_cache.as_ref().is_some_and(|check| {
            check
                .lowered_pitch_offsets
                .iter()
                .any(|(id, _)| id == note_id)
                || check
                    .lowered_score_pitch
                    .iter()
                    .any(|(id, _)| id == note_id)
        })
    }

    pub fn make_draft(&self, track_id: &str, note_id: &str) -> Option<NoteDraft> {
        let snapshot = self.session.snapshot();
        let note = snapshot.note(track_id, note_id)?;
        let host = self.pin_host();
        let check = self.session.inspect_pins(track_id, &host).ok();
        let dur = check.as_ref().and_then(|check| {
            check
                .pins
                .iter()
                .find(|p| p.kind == parhelion_app::PinKind::Duration && p.note_id == note_id)
                .and_then(|p| p.durations.first().cloned())
        });
        let explicit_text = note
            .content
            .explicit_phonemes
            .as_ref()
            .map(|items| {
                items
                    .iter()
                    .map(|(_, code)| code.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        let dur_value = dur.as_ref().map_or(96, |s| s.duration_tick);
        let dur_index = dur.as_ref().map_or(0, |s| s.index);
        Some(NoteDraft {
            track_id: track_id.to_owned(),
            note_id: note_id.to_owned(),
            opened_pin: snapshot.history_pin,
            initial_lyric: note.content.lyric.clone().unwrap_or_default(),
            lyric: note.content.lyric.clone().unwrap_or_default(),
            initial_pitch: note.content.pitch,
            pitch: note.content.pitch,
            initial_melisma: note.content.melisma_flag,
            melisma: note.content.melisma_flag,
            initial_explicit_text: explicit_text.clone(),
            explicit_text,
            duration_index: dur_index,
            initial_duration_value: dur_value,
            duration_value: dur_value,
        })
    }

    pub fn select_single_on(&mut self, track_id: &str, note_id: &str) {
        self.track = track_id.to_owned();
        self.selected = vec![note_id.to_owned()];
        self.draft = self.make_draft(track_id, note_id);
        self.draft_error = None;
    }

    pub fn select_single(&mut self, note_id: &str) {
        let track = self.track.clone();
        self.select_single_on(&track, note_id);
    }

    pub fn toggle_select(&mut self, note_id: &str) {
        if let Some(pos) = self.selected.iter().position(|id| id == note_id) {
            self.selected.remove(pos);
        } else {
            self.selected.push(note_id.to_owned());
        }
        self.sort_selected_by_time();
        self.draft = self
            .selected
            .first()
            .and_then(|id| self.make_draft(&self.track.clone(), id));
        self.draft_error = None;
    }

    pub fn sort_selected_by_time(&mut self) {
        let snapshot = self.session.snapshot();
        let track_id = self.track.clone();
        self.selected.sort_by_key(|id| {
            snapshot
                .note(&track_id, id)
                .map_or((u64::MAX, id.clone()), |n| (n.start_tick, n.id.clone()))
        });
    }

    pub fn sync_after_history_change(&mut self) {
        self.displayed_pin = self.session.history_pin();
        // 游标移动后让对账勾选状态按新位置的默认规则（跨角色不勾）重算，避免沿用旧游标的缓存键。
        self.receipt_key = None;
        let snapshot = self.session.snapshot();
        if snapshot.track(&self.track).is_none()
            && let Some(first) = snapshot.tracks.first()
        {
            self.track = first.id.clone();
        }
        let track_id = self.track.clone();
        self.selected
            .retain(|id| snapshot.note(&track_id, id).is_some());
        self.pending_gesture = None;
        self.preview_node = None;
        let keep_dirty_draft = self
            .draft
            .as_ref()
            .is_some_and(|d| d.note_dirty() && d.opened_pin != snapshot.history_pin);
        if !keep_dirty_draft {
            self.draft = self
                .selected
                .first()
                .and_then(|id| self.make_draft(&track_id, id));
        }
        // 当新的手调冲突出现时自动亮出对账单，不让用户错过「手调去哪了」。
        let host = self.pin_host();
        if let Ok(check) = self.session.inspect_pins(&track_id, &host)
            && !check.track_passed
            && check
                .pins
                .iter()
                .any(|p| matches!(p.status, PinStatus::NeedsReview | PinStatus::Inapplicable))
        {
            self.inspector_tab = InspectorTab::Receipt;
        }
    }

    pub fn refresh_caches(&mut self) {
        let snapshot = self.session.snapshot();
        let score_key = (snapshot.history_pin, self.track.clone());
        if self.score_cache_key.as_ref() != Some(&score_key) {
            let host = self.pin_host();
            self.check_cache = self.session.inspect_pins(&self.track, &host).ok();
            self.phoneme_cache.clear();
            if let Some(track) = snapshot.track(&self.track) {
                for note in &track.notes {
                    self.phoneme_cache
                        .insert(note.id.clone(), note_tokens(note));
                }
            }
            self.score_cache_key = Some(score_key);
        }

        let bpm_milli = self.project_bpm_milli();
        let curve_key = (
            snapshot.history_pin,
            self.track.clone(),
            bpm_milli,
            self.pitch_engine,
            self.voice_body,
        );
        if self.curve_cache_key.as_ref() != Some(&curve_key) {
            if let (Some(track), Some(check)) = (snapshot.track(&self.track), &self.check_cache) {
                self.curves = curve::sample_display_curves(
                    &track.notes,
                    snapshot.timeline.tpqn,
                    self.project_bpm(),
                    self.pitch_engine,
                    check,
                );
                let dur_overrides: Vec<(String, u64, i64)> = check
                    .lowered_durations
                    .iter()
                    .flat_map(|(nid, vals)| vals.iter().map(|(idx, d)| (nid.clone(), *idx, *d)))
                    .collect();
                self.token_dur_map = crate::pipeline::planned_token_durations(
                    &track.notes,
                    snapshot.timeline.tpqn,
                    self.project_bpm(),
                    self.voice_body,
                    &dur_overrides,
                )
                .unwrap_or_default()
                .into_iter()
                .collect();
                self.token_timing_map = crate::pipeline::planned_token_timings(
                    &track.notes,
                    snapshot.timeline.tpqn,
                    self.project_bpm(),
                    self.voice_body,
                    &dur_overrides,
                )
                .unwrap_or_default()
                .into_iter()
                .collect();
            }
            self.curve_cache_key = Some(curve_key);
        }

        if let Some(check) = &self.check_cache {
            let non_effective: Vec<String> = check
                .pins
                .iter()
                .filter(|p| matches!(p.status, PinStatus::NeedsReview | PinStatus::Inapplicable))
                .map(|p| p.id.clone())
                .collect();
            let rkey = (
                snapshot.history_pin,
                self.track.clone(),
                non_effective.clone(),
            );
            if self.receipt_key.as_ref() != Some(&rkey) {
                self.receipt_plan = if non_effective.is_empty() {
                    None
                } else {
                    self.session
                        .preview_repatch(
                            snapshot.history_pin,
                            &self.track,
                            &non_effective,
                            &self.pin_host(),
                        )
                        .ok()
                };
                // 跨音素角色的时长改挂（如韵母→声母）默认不勾选：对账单不替用户做主。
                let default_unchecked: Vec<String> = self
                    .receipt_plan
                    .as_ref()
                    .map(|p| {
                        p.items
                            .iter()
                            .filter(|it| self.redirect_cross_role(it))
                            .map(|it| it.old_patch_id.clone())
                            .collect()
                    })
                    .unwrap_or_default();
                self.receipt_unchecked.clear();
                self.receipt_unchecked.extend(default_unchecked);
                self.receipt_key = Some(rkey);
            }
        }

        self.ensure_conflict_reference();
    }

    /// 若当前轨有未生效手调但还没捕获调整前试听参照，则按当前快照构建多轨参照任务。
    pub fn ensure_conflict_reference(&mut self) {
        let need_conflict_ref = self.conflict_reference.is_none()
            && self.check_cache.as_ref().is_some_and(|c| {
                !c.track_passed
                    && c.pins.iter().any(|p| {
                        matches!(p.status, PinStatus::NeedsReview | PinStatus::Inapplicable)
                    })
            });
        if need_conflict_ref {
            let snap_now = self.session.snapshot();
            let jobs = self.build_track_jobs(&snap_now, None, false, 0);
            if !jobs.is_empty() {
                let cap_pin = snap_now.history_pin.value();
                self.conflict_reference = Some(ConflictReference {
                    captured_at_pin: cap_pin,
                    jobs,
                    label: "手调暂停参照".to_owned(),
                });
            }
        }
    }

    /// 时长改挂前后音素角色是否不同（如右半韵母 index 0 → 整字声母 index 0）。
    pub fn redirect_cross_role(&self, item: &parhelion_app::RepatchItemView) -> bool {
        if item.action != parhelion_app::RepatchAction::Redirect {
            return false;
        }
        let (Some(b), Some(a)) = (&item.duration_before, &item.duration_after) else {
            return false;
        };
        let role_name = |r| match r {
            phonetics::SegmentRole::Onset => "声母",
            phonetics::SegmentRole::Nucleus => "韵母",
            phonetics::SegmentRole::Coda => "韵尾",
        };
        let after_role = self
            .phoneme_cache
            .get(&item.note_id)
            .and_then(|ts| ts.get(a.index as usize))
            .map(|t| role_name(t.role));
        let before_role = self
            .member_labels_before
            .get(&b.member)
            .and_then(|(_, toks)| toks.get(b.index as usize))
            .map(|(_, _, r)| r.as_str());
        match (before_role, after_role) {
            (Some(br), Some(ar)) => br != ar,
            _ => true,
        }
    }

    pub fn load_scene(&mut self, scene: DemoScene, ctx: &egui::Context) {
        self.player.stop();
        let host = self.pin_host();
        self.session = scene_session(scene, &host);
        self.scene = scene;
        self.track = "lead".to_owned();
        self.preview_node = None;
        self.pending_gesture = None;
        self.conflict_reference = None;
        self.member_labels_before.clear();
        self.card_spotlight.clear();
        self.hud = OverlayHud::default();
        self.note_drag = None;
        self.param_drag = None;
        self.curve_stroke = None;
        self.inline_lyric = None;
        self.last_repatch_done = None;
        self.last_degraded_run = None;
        self.explain_anim = None;
        self.receipt_unchecked.clear();
        self.saved_history_pin = self.session.history_pin();
        self.displayed_pin = self.saved_history_pin;
        self.view_start_tick = 0.0;
        self.cursor_tick = 0;
        self.auto_fit_view = true;
        self.top_pitch = 74;
        self.top_pitch_frac = 0.0;
        self.score_cache_key = None;
        self.curve_cache_key = None;
        self.receipt_key = None;
        self.tool = ToolMode::Select;
        self.inspector_tab = InspectorTab::Props;

        let initial_select = match scene {
            DemoScene::Studio | DemoScene::Follow => "n_yun",
            DemoScene::SplitMerge | DemoScene::OutOfRange => "n_chuang",
        };
        self.select_single_on("lead", initial_select);
        let msg = match scene {
            DemoScene::Studio => {
                "已载入完整示例 · 「云」上有尾音手调，「窗」有声母时长手调".to_owned()
            }
            DemoScene::Follow => {
                "切片①：试试左侧「横移」与「改词」，观察弯音跟走、时长待确认".to_owned()
            }
            DemoScene::SplitMerge => {
                "切片②：从拆分「窗」开始，逐步体验手调在合字后的去向".to_owned()
            }
            DemoScene::OutOfRange => {
                "切片③：「窗」上已有偏移 300 tick 的手调，点左侧按钮在中点拆分它".to_owned()
            }
        };
        self.flash(msg, StatusKind::Info, ctx);
    }

    pub fn report_edit(
        &mut self,
        result: Result<EditOutcome, AppError>,
        ok_msg: impl Into<String>,
        ctx: &egui::Context,
    ) {
        match result {
            Ok(outcome) if outcome.changed => {
                self.sync_after_history_change();
                self.flash(ok_msg, StatusKind::Good, ctx);
            }
            Ok(_) => {
                self.flash("内容未变化 · 没有新增历史记录", StatusKind::Info, ctx);
            }
            Err(error) => {
                let msg = app_error_zh(&error);
                self.draft_error = Some(msg.clone());
                self.flash(msg, StatusKind::Error, ctx);
            }
        }
    }

    pub fn undo(&mut self, ctx: &egui::Context) {
        if self.preview_node.is_some() {
            self.preview_node = None;
            return;
        }
        let expected = self.displayed_pin;
        let result = self.session.undo(expected);
        match result {
            Ok(outcome) => {
                let label = self
                    .session
                    .history_nodes()
                    .into_iter()
                    .find(|n| n.pin == outcome.history_pin)
                    .map(|n| history_label_zh(n.label.as_deref()));
                self.sync_after_history_change();
                self.last_repatch_done = None;
                self.last_degraded_run = None;
                self.flash(
                    format!("已撤销 · 回到「{}」", label.unwrap_or("较早状态")),
                    StatusKind::Info,
                    ctx,
                );
            }
            Err(error) => self.flash(app_error_zh(&error), StatusKind::Warn, ctx),
        }
    }

    pub fn redo(&mut self, ctx: &egui::Context) {
        if self.preview_node.is_some() {
            self.preview_node = None;
            return;
        }
        let expected = self.displayed_pin;
        match self.session.redo(expected) {
            Ok(_) => {
                self.sync_after_history_change();
                self.flash("已重做", StatusKind::Info, ctx);
            }
            Err(error) => self.flash(app_error_zh(&error), StatusKind::Warn, ctx),
        }
    }

    pub fn apply_note_draft(&mut self, use_latest_pin: bool, ctx: &egui::Context) {
        if self.preview_node.is_some() {
            return;
        }
        let Some(draft) = self.draft.clone() else {
            return;
        };
        let expected = if use_latest_pin {
            self.displayed_pin
        } else {
            draft.opened_pin
        };
        let id = draft.note_id.clone();
        let track_id = draft.track_id.clone();
        let result = self
            .session
            .update_note(expected, &track_id, &id, draft.content());
        if result.is_ok() {
            self.draft_error = None;
        }
        self.report_edit(result, "已应用歌词 / 音高修改（1 步记录）", ctx);
        if self.session.snapshot().note(&track_id, &id).is_some() {
            self.draft = self.make_draft(&track_id, &id);
        }
    }

    pub fn apply_duration_draft(&mut self, ctx: &egui::Context) {
        if self.preview_node.is_some() {
            let _ = ctx;
            return;
        }
        let Some(draft) = self.draft.clone() else {
            return;
        };
        let duration_tick = draft.duration_value.clamp(12, 720);
        let draft_pin = draft.opened_pin;
        let result = self.session.upsert_pin(
            draft_pin,
            &draft.track_id,
            &draft.note_id,
            PinDraft::Duration {
                index: draft.duration_index,
                duration_tick,
            },
            &self.pin_host(),
        );
        self.report_edit(
            result,
            format!(
                "音素时长已更新为 {:.0} ms",
                duration_tick as f64 * 60_000.0 / (self.project_bpm() * 480.0)
            ),
            ctx,
        );
        if let Some(fresh) = self.make_draft(&draft.track_id, &draft.note_id) {
            self.draft = Some(fresh);
        }
    }

    /// 合并前缓存各字组成员（member_index）的音素符号与角色，供对账卡如实显示改挂前后音素。
    pub fn remember_merge_members(&mut self, track_id: &str, note_ids: &[String]) {
        self.member_labels_before.clear();
        if let Some(tr) = self.session.snapshot().track(track_id) {
            for nid in note_ids {
                if let Some(n) = tr.note(nid) {
                    let member = parhelion_app::note_member_index(&tr.notes, nid).unwrap_or(0);
                    let desc = if n.content.melisma_flag {
                        "右半".to_owned()
                    } else if n.id == "n_chuang" {
                        format!("左半「{}」", n.content.lyric.as_deref().unwrap_or("字"))
                    } else {
                        format!("「{}」", n.content.lyric.as_deref().unwrap_or("字"))
                    };
                    let toks: Vec<MemberPhonemeLabels> = phonetics::note_tokens(n)
                        .into_iter()
                        .map(|t| {
                            let role = match t.role {
                                phonetics::SegmentRole::Onset => "声母",
                                phonetics::SegmentRole::Nucleus => "韵母",
                                phonetics::SegmentRole::Coda => "韵尾",
                            };
                            (t.ipa_label(), t.pinyin_label(), role.to_owned())
                        })
                        .collect();
                    self.member_labels_before.insert(member, (desc, toks));
                }
            }
        }
    }

    pub fn request_gesture(
        &mut self,
        request: parhelion_app::GestureRequest,
        title: String,
        ctx: &egui::Context,
    ) {
        if self.preview_node.is_some() {
            self.flash(
                "正在只读预览历史版本；请先点「退出预览，回到现在」或按 Esc",
                StatusKind::Warn,
                ctx,
            );
            return;
        }
        if let parhelion_app::GestureRequest::Merge { track_id, note_ids } = &request {
            self.remember_merge_members(track_id, note_ids);
        }
        let host = self.pin_host();
        match self.session.preview_gesture(&request, &host) {
            Ok(preview) => {
                let has_pins = preview.pins_before > 0 || preview.moved_pin_count > 0;
                let risky = preview.non_effective_pins_after > 0;
                if has_pins || risky {
                    self.pending_gesture = Some(PendingGesture {
                        request,
                        preview,
                        expected: self.displayed_pin,
                        title,
                    });
                    self.flash("已生成操作前预检（尚未改动工程）", StatusKind::Info, ctx);
                } else {
                    self.execute_gesture_request(&request, self.displayed_pin, &title, ctx);
                }
            }
            Err(error) => self.flash(app_error_zh(&error), StatusKind::Error, ctx),
        }
    }

    pub fn confirm_pending_gesture(&mut self, ctx: &egui::Context) {
        let Some(pending) = self.pending_gesture.take() else {
            return;
        };
        self.execute_gesture_request(&pending.request, pending.expected, &pending.title, ctx);
    }

    pub fn execute_gesture_request(
        &mut self,
        request: &parhelion_app::GestureRequest,
        expected: HistoryPin,
        title: &str,
        ctx: &egui::Context,
    ) {
        let result = match request {
            parhelion_app::GestureRequest::Split {
                track_id,
                note_id,
                new_id,
                at_tick,
            } => {
                let r = self
                    .session
                    .split_note(expected, track_id, note_id, new_id, *at_tick);
                if r.is_ok() {
                    self.track = track_id.clone();
                }
                r
            }
            parhelion_app::GestureRequest::Merge { track_id, note_ids } => {
                let r = self
                    .session
                    .merge_notes(expected, track_id, note_ids.clone());
                if r.is_ok() {
                    self.track = track_id.clone();
                    self.selected = note_ids.first().cloned().into_iter().collect();
                }
                r
            }
            other => self.session.drag_note_across(expected, other),
        };
        match &result {
            Ok(outcome) if outcome.changed => {
                // 冲突是否自动亮出对账单由 sync_after_history_change 统一决定，
                // 不能在这里无条件覆盖回 Props（否则合并冲突后用户看不到「手调去哪了」）。
                self.sync_after_history_change();
                self.flash(format!("已{title} · 记入 1 步历史"), StatusKind::Good, ctx);
            }
            Ok(_) => self.flash("内容未变化", StatusKind::Info, ctx),
            Err(error) => {
                let msg = app_error_zh(error);
                self.flash(msg, StatusKind::Error, ctx);
            }
        }
    }

    pub fn split_selected_midpoint(&mut self, ctx: &egui::Context) {
        let Some(note_id) = self.selected.first().cloned() else {
            self.flash("请先点选一个音符再拆分", StatusKind::Warn, ctx);
            return;
        };
        let snapshot = self.session.snapshot();
        let Some(note) = snapshot.note(&self.track.clone(), &note_id) else {
            return;
        };
        let raw_mid = (note.start_tick + note.end_tick) / 2;
        let mut at_tick = (raw_mid / self.snap) * self.snap;
        if at_tick <= note.start_tick || at_tick >= note.end_tick {
            at_tick = raw_mid;
        }
        if at_tick <= note.start_tick || at_tick >= note.end_tick {
            self.flash("音符太短，无法在当前位置拆分", StatusKind::Warn, ctx);
            return;
        }
        let new_id = match self
            .session
            .next_available_note_id(&self.track.clone(), &note_id)
        {
            Ok(id) => id,
            Err(error) => {
                self.flash(app_error_zh(&error), StatusKind::Error, ctx);
                return;
            }
        };
        let track_id = self.track.clone();
        self.request_gesture(
            parhelion_app::GestureRequest::Split {
                track_id,
                note_id,
                new_id,
                at_tick,
            },
            "拆分音符".to_owned(),
            ctx,
        );
    }

    pub fn merge_selection_or_next(&mut self, ctx: &egui::Context) {
        let snapshot = self.session.snapshot();
        let track_id = self.track.clone();
        let Some(track) = snapshot.track(&track_id) else {
            return;
        };
        let mut sorted = track.notes.clone();
        sorted.sort_by_key(|n| (n.start_tick, n.id.clone()));

        let ids: Vec<String> = if self.selected.len() >= 2 {
            self.selected.clone()
        } else if let Some(first) = self.selected.first() {
            let pos = sorted.iter().position(|n| &n.id == first);
            match pos {
                Some(i) if i + 1 < sorted.len() => {
                    vec![sorted[i].id.clone(), sorted[i + 1].id.clone()]
                }
                _ => Vec::new(),
            }
        } else {
            Vec::new()
        };
        if ids.is_empty() {
            self.flash(
                "请先选择一个音符（将合并下一相邻音）或点选多个相邻音符",
                StatusKind::Warn,
                ctx,
            );
            return;
        }
        self.request_gesture(
            parhelion_app::GestureRequest::Merge {
                track_id,
                note_ids: ids,
            },
            "合并音符".to_owned(),
            ctx,
        );
    }

    pub fn delete_selected(&mut self, ctx: &egui::Context) {
        if self.selected.is_empty() || self.preview_node.is_some() {
            return;
        }
        let addresses = self
            .selected
            .iter()
            .map(|id| parhelion_app::NoteAddress::new(self.track.clone(), id))
            .collect();
        let result = self.session.delete_notes(self.displayed_pin, addresses);
        self.selected.clear();
        self.draft = None;
        self.report_edit(result, "已删除所选音符（连同其手调一并记入一步撤销）", ctx);
    }

    pub fn nudge_selected(&mut self, dtick: i64, dpitch: i64, ctx: &egui::Context) {
        if self.selected.is_empty() || self.preview_node.is_some() {
            return;
        }
        let snapshot = self.session.snapshot();
        let track_id = self.track.clone();
        let mut edits = Vec::new();
        for id in &self.selected {
            if let Some(note) = snapshot.note(&track_id, id) {
                let span = note.end_tick - note.start_tick;
                let new_start = (note.start_tick as i64 + dtick).max(0) as u64;
                edits.push(NoteRetime::new(
                    &track_id,
                    id,
                    new_start,
                    new_start + span,
                    (note.content.pitch + dpitch).clamp(LOW_PITCH, HIGH_PITCH),
                ));
            }
        }
        let result = self.session.retime_notes(self.displayed_pin, edits);
        self.report_edit(result, "已调整音符位置 / 音高（1 步记录）", ctx);
        if let Some(first) = self.selected.first() {
            self.draft = self.make_draft(&track_id, first);
        }
    }

    pub fn apply_pitch_preset(&mut self, kind: &str, ctx: &egui::Context) {
        let Some(note_id) = self.selected.first().cloned() else {
            self.flash("先选中一个音符", StatusKind::Warn, ctx);
            return;
        };
        let snapshot = self.session.snapshot();
        let Some(note) = snapshot.note(&self.track.clone(), &note_id) else {
            return;
        };
        let span = note.end_tick - note.start_tick;
        if span < 40 {
            self.flash("音符过短，放不下曲线控制点", StatusKind::Warn, ctx);
            return;
        }
        let points = match kind {
            "scoop" => vec![
                LocalPoint {
                    offset_tick: (span as f64 * 0.06).round() as i64,
                    value_milli: -1500,
                },
                LocalPoint {
                    offset_tick: (span as f64 * 0.42).round() as i64,
                    value_milli: -200,
                },
                LocalPoint {
                    offset_tick: (span as f64 * 0.92).round() as i64,
                    value_milli: 0,
                },
            ],
            "lift" => vec![
                LocalPoint {
                    offset_tick: (span as f64 * 0.15).round() as i64,
                    value_milli: 0,
                },
                LocalPoint {
                    offset_tick: (span as f64 * 0.55).round() as i64,
                    value_milli: 350,
                },
                LocalPoint {
                    offset_tick: (span as f64 * 0.85).round() as i64,
                    value_milli: 900,
                },
            ],
            "straight" => vec![
                LocalPoint {
                    offset_tick: (span as f64 * 0.08).round() as i64,
                    value_milli: -1800,
                },
                LocalPoint {
                    offset_tick: (span as f64 * 0.85).round() as i64,
                    value_milli: -150,
                },
            ],
            _ => Vec::new(),
        };
        let result = self.session.upsert_pin(
            self.displayed_pin,
            &self.track.clone(),
            &note_id,
            PinDraft::PitchOffset(points),
            &self.pin_host(),
        );
        self.report_edit(
            result,
            "已写入手调曲线（1 步记录，可在下方拖动控制点）",
            ctx,
        );
    }

    pub fn clear_note_pins(&mut self, note_id: &str, ctx: &egui::Context) {
        let Some(check) = &self.check_cache else {
            return;
        };
        let ids: Vec<String> = check
            .pins
            .iter()
            .filter(|p| p.note_id == note_id)
            .map(|p| p.id.clone())
            .collect();
        let result =
            self.session
                .discard_pins(self.displayed_pin, &self.track.clone(), &ids, "discard_pin");
        self.report_edit(result, "已移除该音符的手调（可撤销恢复）", ctx);
        self.draft = self.make_draft(&self.track.clone(), note_id);
    }

    pub fn apply_pronunciation(&mut self, pinyin: &str, ctx: &egui::Context) {
        let Some(note_id) = self.selected.first().cloned() else {
            return;
        };
        let snapshot = self.session.snapshot();
        let Some(note) = snapshot.note(&self.track.clone(), &note_id) else {
            return;
        };
        let mut content = note.content();
        content.lyric = Some("长".to_owned());
        content.explicit_phonemes = phonetics::explicit_codes_for_pinyin(pinyin);
        let result =
            self.session
                .update_note(self.displayed_pin, &self.track.clone(), &note_id, content);
        self.report_edit(
            result,
            format!("已切换读音为 {pinyin} · 观察弯音与时长 pin 的不同裁决"),
            ctx,
        );
        self.draft = self.make_draft(&self.track.clone(), &note_id);
    }

    pub fn follow_slice_move(&mut self, ctx: &egui::Context) {
        if self.track != "lead" {
            self.track = "lead".to_owned();
        }
        if !self.selected.iter().any(|id| id == "n_yun") {
            self.select_single("n_yun");
        }
        // 「云」后面是空白尾奏，+1 拍不撞邻音；弯音 pin 绑在音符身份上应原样跟随。
        self.nudge_selected(480, 0, ctx);
    }

    pub fn follow_slice_change_lyric(&mut self, ctx: &egui::Context) {
        if self.track != "lead" {
            self.track = "lead".to_owned();
        }
        let target = if self.session.snapshot().note("lead", "n_chuang").is_some() {
            "n_chuang"
        } else {
            "n_bian"
        };
        let snapshot = self.session.snapshot();
        let Some(mut note) = snapshot.note("lead", target).cloned() else {
            return;
        };
        let next_lyric = if note.content.lyric.as_deref() == Some("窗") {
            "长"
        } else {
            "窗"
        };
        note.content.lyric = Some(next_lyric.to_owned());
        // 改「窗」字同时把显式音素清掉，让新字用词典/拼音读音进入底料。
        note.content.explicit_phonemes = None;
        let result = self
            .session
            .update_note(self.displayed_pin, "lead", target, note.content);
        self.report_edit(
            result,
            format!(
                "歌词改为「{next_lyric}」：「云」的弯音照常生效，「{next_lyric}」的声母时长待确认"
            ),
            ctx,
        );
        self.select_single(target);
        self.bottom_lane = BottomLane::Duration;
        self.draft = self.make_draft("lead", target);
    }

    pub fn split_merge_scene_action(&mut self, step: u32, ctx: &egui::Context) {
        self.track = "lead".to_owned();
        match step {
            1 => {
                self.select_single("n_chuang");
                self.split_selected_midpoint(ctx);
            }
            2 => {
                // 统一 fixture：两笔手调都挂在右半延续音符上（左半弯音+时长演示与画廊/导览同源）。
                let snap = self.session.snapshot();
                let Some(right) = snap
                    .track("lead")
                    .and_then(|t| {
                        t.notes
                            .iter()
                            .find(|n| n.start_tick == 1440 && n.end_tick == 1680)
                    })
                    .cloned()
                else {
                    self.flash("请先执行第 1 步：拆分「窗」", StatusKind::Warn, ctx);
                    return;
                };
                self.select_single(&right.id);
                let result = self.session.upsert_pins(
                    self.displayed_pin,
                    vec![
                        PinUpsert::new(
                            "lead",
                            &right.id,
                            PinDraft::PitchOffset(demo_right_pitch_points()),
                        ),
                        PinUpsert::new(
                            "lead",
                            &right.id,
                            PinDraft::Duration {
                                index: 0,
                                duration_tick: 96,
                            },
                        ),
                    ],
                    &self.pin_host(),
                );
                self.report_edit(
                    result,
                    "已一次提交右半两笔手调：弯音曲线 + 韵母时长 96 tick（约 107 ms）",
                    ctx,
                );
            }
            3 => {
                let ids = vec!["n_chuang".to_owned(), self.find_right_chuang_id()];
                if ids[1].is_empty() {
                    self.flash("当前没有可合回的右半音符", StatusKind::Warn, ctx);
                    return;
                }
                self.request_gesture(
                    parhelion_app::GestureRequest::Merge {
                        track_id: "lead".to_owned(),
                        note_ids: ids,
                    },
                    "合并回「窗」".to_owned(),
                    ctx,
                );
            }
            4 => {
                self.inspector_tab = InspectorTab::Receipt;
            }
            _ => {}
        }
    }

    fn find_right_chuang_id(&self) -> String {
        let snap = self.session.snapshot();
        snap.track("lead")
            .and_then(|t| {
                t.notes
                    .iter()
                    .find(|n| n.start_tick == 1440 && n.end_tick == 1680)
            })
            .map(|n| n.id.clone())
            .unwrap_or_default()
    }

    pub fn out_of_range_split(&mut self, ctx: &egui::Context) {
        self.track = "lead".to_owned();
        self.request_gesture(
            parhelion_app::GestureRequest::Split {
                track_id: "lead".to_owned(),
                note_id: "n_chuang".to_owned(),
                new_id: "n_chuang_short_right".to_owned(),
                at_tick: 1440,
            },
            "在 1440 tick 拆分「窗」".to_owned(),
            ctx,
        );
    }

    pub fn apply_repatch_checked(&mut self, ctx: &egui::Context) {
        if self.preview_node.is_some() {
            return;
        }
        self.refresh_caches();
        self.ensure_conflict_reference();
        let Some(plan) = &self.receipt_plan else {
            return;
        };
        let selected: Vec<String> = plan
            .items
            .iter()
            .filter(|item| {
                item.action != parhelion_app::RepatchAction::Degrade
                    && !self.receipt_unchecked.contains(&item.old_patch_id)
            })
            .map(|item| item.old_patch_id.clone())
            .collect();
        if selected.is_empty() {
            self.flash(
                "请至少勾选一项「原样保留」或「改挂位置」的手调",
                StatusKind::Warn,
                ctx,
            );
            return;
        }
        let count = selected.len();
        match self.session.apply_repatch(
            self.displayed_pin,
            &self.track.clone(),
            &selected,
            &self.pin_host(),
        ) {
            Ok(outcome) => {
                let after_pin = outcome.edit.history_pin;
                self.displayed_pin = after_pin;
                self.sync_after_history_change();
                self.last_repatch_done = Some(LastRepatchSummary {
                    applied_count: count as u64,
                    cursor_after: after_pin,
                    degraded_left: outcome.preview.degraded_count,
                });
                self.last_degraded_run = None;
                let msg = format!("已应用 {count} 处调整并记入 1 步历史 · 按一次 Ctrl+Z 整组退回");
                self.flash(msg, StatusKind::Good, ctx);
            }
            Err(error) => self.flash(app_error_zh(&error), StatusKind::Error, ctx),
        }
    }

    pub fn run_all_degraded_to_prove_zero_edge(&mut self, ctx: &egui::Context) {
        let Some(plan) = &self.receipt_plan else {
            return;
        };
        let ids: Vec<String> = plan
            .items
            .iter()
            .filter(|i| i.action == parhelion_app::RepatchAction::Degrade)
            .map(|i| i.old_patch_id.clone())
            .collect();
        if ids.is_empty() {
            return;
        }
        let before_nodes = self.session.history_nodes().len();
        let before_pin = self.displayed_pin;
        match self
            .session
            .apply_repatch(before_pin, &self.track.clone(), &ids, &self.pin_host())
        {
            Ok(outcome) => {
                let after_nodes = self.session.history_nodes().len();
                let after_pin = outcome.edit.history_pin;
                self.last_degraded_run = Some(LastDegradedRun {
                    checked_count: ids.len(),
                    history_pin_before: before_pin,
                    history_pin_after: after_pin,
                    node_count_before: before_nodes,
                    node_count_after: after_nodes,
                });
                self.last_repatch_done = None;
                self.displayed_pin = after_pin;
                self.flash(
                    format!(
                        "已验证：乐谱与手调原数据均未改动（修改记录仍为 {} 条）",
                        after_nodes
                    ),
                    StatusKind::Good,
                    ctx,
                );
            }
            Err(error) => self.flash(app_error_zh(&error), StatusKind::Error, ctx),
        }
    }

    pub fn rescale_all_degraded(&mut self, ctx: &egui::Context) {
        let ids: Vec<String> = self
            .check_cache
            .as_ref()
            .map(|check| {
                check
                    .pins
                    .iter()
                    .filter(|p| p.status == PinStatus::Inapplicable)
                    .map(|p| p.id.clone())
                    .collect()
            })
            .unwrap_or_default();
        if ids.is_empty() {
            return;
        }
        let result = self.session.rescale_pitch_pins_into_notes(
            self.session.history_pin(),
            &self.track.clone(),
            &ids,
            &self.pin_host(),
        );
        if result.is_ok() {
            self.last_degraded_run = None;
        }
        self.report_edit(
            result,
            "已按比例收进音符时长并恢复手调（新增 1 条修改记录，可整组撤销）",
            ctx,
        );
        self.draft = self
            .selected
            .first()
            .and_then(|id| self.make_draft(&self.track.clone(), id));
    }

    pub fn build_track_jobs(
        &self,
        snap: &SessionSnapshot,
        pin_for_pins: Option<HistoryPin>,
        base_only: bool,
        start_tick: u64,
    ) -> Vec<(String, RenderJob)> {
        let tpqn = snap.timeline.tpqn;
        let bpm = self.playback_bpm();
        let mut track_ids: Vec<String> = snap
            .tracks
            .iter()
            .filter(|t| !t.notes.is_empty())
            .map(|t| t.id.clone())
            .collect();
        track_ids.sort();
        track_ids.sort_by_key(|id| if id == "lead" { 0 } else { 1 });
        let host = self.pin_host();
        let mut jobs = Vec::new();
        for tid in &track_ids {
            let Some(tr) = snap.track(tid) else { continue };
            if base_only {
                jobs.push((
                    tid.clone(),
                    RenderJob {
                        notes: tr.notes.clone(),
                        tpqn,
                        bpm,
                        body: self.voice_body,
                        pitch_engine: self.pitch_engine,
                        pitch_offsets: Vec::new(),
                        score_pitches: Vec::new(),
                        duration_overrides: Vec::new(),
                        start_tick,
                    },
                ));
            } else {
                let check = if let Some(pin) = pin_for_pins {
                    self.session.inspect_pins_at(pin, tid, &host).ok()
                } else {
                    self.session.inspect_pins(tid, &host).ok()
                }
                .unwrap_or_default();
                jobs.push((
                    tid.clone(),
                    crate::audio::job_for_track(
                        &tr.notes,
                        &check,
                        tpqn,
                        bpm,
                        self.voice_body,
                        self.pitch_engine,
                        start_tick,
                    ),
                ));
            }
        }
        jobs
    }

    pub fn start_audition_tracks(
        &mut self,
        jobs: Vec<(String, RenderJob)>,
        start_tick: u64,
        ctx: &egui::Context,
    ) {
        if jobs.is_empty() || jobs.iter().all(|(_, j)| j.notes.is_empty()) {
            self.flash("当前没有可播放的音符", StatusKind::Warn, ctx);
            return;
        }
        if let Err(error) = self.player.start_render_tracks(jobs) {
            self.flash(error, StatusKind::Error, ctx);
            return;
        }
        self.cursor_tick = start_tick;
        self.was_playing = true;
        self.flash("Chimera 物理建模合成中（后台线程）…", StatusKind::Info, ctx);
    }

    pub fn audition_mode_at(&mut self, mode: AuditionMode, start_tick: u64, ctx: &egui::Context) {
        match mode {
            AuditionMode::ConflictReference => {
                if let Some(reference) = self.conflict_reference.clone() {
                    let mut jobs = reference.jobs;
                    for (_, j) in &mut jobs {
                        j.start_tick = start_tick;
                    }
                    self.start_audition_tracks(jobs, start_tick, ctx);
                    return;
                }
                let snap = self.session.snapshot();
                let jobs = self.build_track_jobs(&snap, None, false, start_tick);
                self.start_audition_tracks(jobs, start_tick, ctx);
            }
            AuditionMode::CurrentProjectNow => {
                let snap = self.session.snapshot();
                let jobs = self.build_track_jobs(&snap, None, false, start_tick);
                self.start_audition_tracks(jobs, start_tick, ctx);
            }
            AuditionMode::CurrentPins => {
                let (snap, pin) = if let Some((p, s)) = &self.preview_node {
                    (s.clone(), Some(*p))
                } else {
                    (self.session.snapshot(), None)
                };
                let jobs = self.build_track_jobs(&snap, pin, false, start_tick);
                self.start_audition_tracks(jobs, start_tick, ctx);
            }
            AuditionMode::BaseOnly => {
                let (snap, _) = if let Some((_, s)) = &self.preview_node {
                    (s.clone(), ())
                } else {
                    (self.session.snapshot(), ())
                };
                let jobs = self.build_track_jobs(&snap, None, true, start_tick);
                self.start_audition_tracks(jobs, start_tick, ctx);
            }
        }
    }

    pub fn toggle_playback(&mut self, ctx: &egui::Context) {
        match self.player.state() {
            PlaybackState::Idle => {
                let (snap, preview_pin) = if let Some((pin, snap)) = &self.preview_node {
                    (snap.clone(), Some(*pin))
                } else {
                    (self.session.snapshot(), None)
                };
                let max_end = snap
                    .tracks
                    .iter()
                    .flat_map(|t| t.notes.iter().map(|n| n.end_tick))
                    .max()
                    .unwrap_or(0);
                let start_tick = if self.cursor_tick >= max_end {
                    self.cursor_tick = 0;
                    0
                } else {
                    self.cursor_tick
                };
                let jobs = self.build_track_jobs(&snap, preview_pin, false, start_tick);
                self.start_audition_tracks(jobs, start_tick, ctx);
            }
            PlaybackState::Rendering => {
                self.player.stop();
                self.was_playing = false;
                self.flash("已取消本次合成，工程未改动", StatusKind::Info, ctx);
            }
            PlaybackState::Playing => {
                if let Some(secs) = self.player.playback_seconds() {
                    let song_sec = (secs - pipeline::LEAD_IN_SEC).max(0.0);
                    let tick = self.player.last_start_tick() as f64
                        + song_sec * self.playback_bpm() / 60.0 * TPQN_DEFAULT as f64;
                    self.cursor_tick = tick.max(0.0) as u64;
                }
                self.player.stop();
                self.was_playing = false;
                self.flash("已暂停试听 · 空格从当前播放位置继续", StatusKind::Info, ctx);
            }
        }
    }

    pub fn playhead_tick(&self) -> Option<f64> {
        if let Some(tick) = self.virtual_playhead_tick {
            return Some(tick);
        }
        if let Some(secs) = self.player.playback_seconds() {
            let song_sec = (secs - pipeline::LEAD_IN_SEC).max(0.0);
            let tick = self.player.last_start_tick() as f64
                + song_sec * self.playback_bpm() / 60.0 * TPQN_DEFAULT as f64;
            return Some(tick.max(0.0));
        }
        None
    }

    pub fn save_project_now(&mut self, ctx: &egui::Context) {
        let path = PathBuf::from(self.project_path.trim());
        if self.project_path.trim().is_empty() {
            self.flash("请填写工程文件路径", StatusKind::Warn, ctx);
            return;
        }
        let is_midi = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("mid") || e.eq_ignore_ascii_case("midi"));
        if is_midi {
            let snap = self.session.snapshot();
            match midi::export_midi(&snap).and_then(|bytes| {
                std::fs::write(&path, bytes).map_err(|e| format!("写入 MIDI 失败：{e}"))
            }) {
                Ok(()) => {
                    self.file_modal = None;
                    self.flash(
                        format!(
                            "已导出标准 MIDI 至 {}（{} 轨）",
                            path.display(),
                            snap.tracks.len()
                        ),
                        StatusKind::Good,
                        ctx,
                    );
                }
                Err(error) => self.flash(error, StatusKind::Error, ctx),
            }
            return;
        }
        match project::save_project(
            &path,
            &self.session,
            self.voice_body,
            self.pitch_engine,
            &self.pin_host(),
        ) {
            Ok(()) => {
                self.saved_history_pin = self.session.history_pin();
                self.saved_flash_at = Some(self.now_seconds(ctx));
                self.file_modal = None;
                self.flash(
                    format!("已保存工程至 {}（含手调与未解决状态）", path.display()),
                    StatusKind::Good,
                    ctx,
                );
            }
            Err(error) => self.flash(error, StatusKind::Error, ctx),
        }
    }

    pub fn load_project_now(&mut self, ctx: &egui::Context) {
        let path = PathBuf::from(self.file_path_input.trim());
        let is_midi = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("mid") || e.eq_ignore_ascii_case("midi"));
        if is_midi {
            let result = std::fs::read(&path)
                .map_err(|e| format!("读取 MIDI 失败：{e}"))
                .and_then(|bytes| midi::import_midi(&bytes))
                .and_then(|imported| {
                    let track_count = imported.tracks.len();
                    let first_track = imported
                        .tracks
                        .first()
                        .map(|t| t.id.clone())
                        .unwrap_or_else(|| "lead".to_owned());
                    let tempo = imported.tempo_milli_bpm;
                    SvsSession::from_score(
                        "parhelion-midi",
                        imported.tracks,
                        midi::TARGET_TPQN,
                        Some(u64::from(tempo)),
                        Vec::new(),
                        &self.pin_host(),
                    )
                    .map(|session| (session, first_track, track_count, tempo))
                    .map_err(|e| format!("构建会话失败：{e:?}"))
                });
            match result {
                Ok((session, first_track, track_count, tempo)) => {
                    self.player.stop();
                    self.session = session;
                    self.track = first_track;
                    self.selected.clear();
                    self.draft = None;
                    self.preview_node = None;
                    self.pending_gesture = None;
                    self.file_modal = None;
                    self.project_path = self.file_path_input.trim().to_owned();
                    self.displayed_pin = self.session.history_pin();
                    self.saved_history_pin = self.displayed_pin;
                    self.score_cache_key = None;
                    self.curve_cache_key = None;
                    self.receipt_key = None;
                    self.scene = DemoScene::Studio;
                    self.select_first_note_or_clear();
                    self.refresh_caches();
                    self.flash(
                        format!(
                            "已导入 MIDI {} · {} 轨 · {:.1} BPM",
                            path.display(),
                            track_count,
                            tempo as f64 / 1000.0
                        ),
                        StatusKind::Good,
                        ctx,
                    );
                }
                Err(error) => self.flash(error, StatusKind::Error, ctx),
            }
            return;
        }
        match project::load_project(&path, &self.pin_host()) {
            Ok(loaded) => {
                self.player.stop();
                self.session = loaded.session;
                self.voice_body = loaded.voice_body;
                self.pitch_engine = loaded.pitch_engine;
                self.track = loaded.initial_track;
                self.selected.clear();
                self.draft = None;
                self.preview_node = None;
                self.pending_gesture = None;
                self.file_modal = None;
                self.project_path = self.file_path_input.trim().to_owned();
                self.displayed_pin = self.session.history_pin();
                self.saved_history_pin = self.displayed_pin;
                self.score_cache_key = None;
                self.curve_cache_key = None;
                self.receipt_key = None;
                self.scene = DemoScene::Studio;
                self.select_first_note_or_clear();
                self.refresh_caches();
                let extra = if loaded.non_effective_pins > 0 {
                    format!(
                        " · {} 处手调保持原冲突状态待处理",
                        loaded.non_effective_pins
                    )
                } else {
                    String::new()
                };
                self.flash(
                    format!(
                        "已打开 {} · 工程速度 {:.1} BPM · 撤销栈干净起步{extra}",
                        path.display(),
                        loaded.project_tempo_milli_bpm as f64 / 1000.0
                    ),
                    StatusKind::Good,
                    ctx,
                );
            }
            Err(error) => self.flash(error, StatusKind::Error, ctx),
        }
    }

    fn select_first_note_or_clear(&mut self) {
        let snap = self.session.snapshot();
        let first_note = snap.track(&self.track).and_then(|t| {
            t.notes
                .iter()
                .min_by_key(|n| n.start_tick)
                .map(|n| n.id.clone())
        });
        if let Some(id) = first_note {
            self.select_single(&id);
        } else {
            self.draft = None;
        }
    }

    pub fn export_wav_now(&mut self, ctx: &egui::Context) {
        let path = PathBuf::from(self.wav_path.trim());
        match self.player.export_last_wav(&path) {
            Ok(secs) => self.flash(
                format!("已导出 {secs:.2}s 48kHz 立体声 WAV 至 {}", path.display()),
                StatusKind::Good,
                ctx,
            ),
            Err(error) => self.flash(error, StatusKind::Warn, ctx),
        }
    }

    pub fn top_pitch_f(&self) -> f32 {
        self.top_pitch as f32 + self.top_pitch_frac
    }

    pub fn display_snapshot(&self) -> SessionSnapshot {
        self.preview_node
            .as_ref()
            .map(|(_, snap)| snap.clone())
            .unwrap_or_else(|| self.session.snapshot())
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if self.file_modal.is_some() {
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                self.file_modal = None;
            }
            return;
        }
        if ctx.wants_keyboard_input() || self.inline_lyric.is_some() || self.ime_composing {
            return;
        }
        let cmd = ctx.input(|i| i.modifiers.command);
        let shift = ctx.input(|i| i.modifiers.shift);
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Z)) {
            if shift {
                self.redo(ctx);
            } else {
                self.undo(ctx);
            }
            return;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Y)) {
            self.redo(ctx);
            return;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::S)) {
            self.save_project_now(ctx);
            return;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Space)) {
            self.toggle_playback(ctx);
            return;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            if self.preview_node.is_some() {
                self.preview_node = None;
            } else if self.pending_gesture.is_some() {
                self.pending_gesture = None;
            } else {
                self.tool = ToolMode::Select;
            }
            return;
        }
        if cmd {
            return;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::V)) {
            self.tool = ToolMode::Select;
        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::B)) {
            self.tool = ToolMode::DrawPitch;
            if self.bottom_lane == BottomLane::Hidden {
                self.bottom_lane = BottomLane::PitchOffset;
            }
        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::S)) {
            self.tool = ToolMode::Split;
        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::M)) {
            self.merge_selection_or_next(ctx);
        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Delete))
            || ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Backspace))
        {
            self.delete_selected(ctx);
        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft)) {
            self.nudge_selected(-(self.snap as i64), 0, ctx);
        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight)) {
            self.nudge_selected(self.snap as i64, 0, ctx);
        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)) {
            self.nudge_selected(0, 1, ctx);
        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)) {
            self.nudge_selected(0, -1, ctx);
        }
    }

    /// 供后台交互回放 ack 使用的只读 UI 几何与状态投影（不进入生产语义路径）。
    pub fn debug_ui_state(&self, ctx: &egui::Context) -> serde_json::Value {
        let screen = ctx.screen_rect();
        let is_seq = self.is_sequence_capture();
        let status_h = if is_seq { 62.0 } else { 26.0 };
        let area = Rect::from_min_max(
            Pos2::new(214.0, 56.0),
            Pos2::new(screen.right() - 340.0, screen.bottom() - status_h),
        );
        let layout =
            crate::roll::compute_workspace_layout(area, self.bottom_lane, self.lane_height);
        let top = layout.roll_rect.top();
        let roll_bottom = layout.roll_rect.bottom();
        let row_h = layout.row_h;
        let geom_left = layout.roll_rect.left() + KEY_GUTTER;
        let geom_right = layout.roll_rect.right();
        let geom = TimelineGeom::new(
            geom_left,
            geom_right,
            self.view_start_tick,
            self.px_per_beat,
        );

        let snap = self.display_snapshot();
        let notes: Vec<serde_json::Value> = snap
            .track(&self.track)
            .map(|t| {
                t.notes
                    .iter()
                    .map(|n| {
                        let r = crate::roll::note_rect(n, &geom, top, self.top_pitch_f(), row_h);
                        serde_json::json!({
                            "id": n.id,
                            "rect": [r.min.x, r.min.y, r.max.x, r.max.y],
                            "start_tick": n.start_tick,
                            "end_tick": n.end_tick,
                            "pitch": n.content.pitch,
                            "lyric": n.content.lyric,
                            "melisma": n.content.melisma_flag,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        let check = self.check_cache.clone().unwrap_or_default();
        serde_json::json!({
            "pointer_pos": ctx.input(|i| i.pointer.interact_pos().or_else(|| i.pointer.hover_pos())).map(|p| [p.x, p.y]),
            "pointer_down": ctx.input(|i| i.pointer.primary_down()),
            "logical_w": screen.width(),
            "logical_h": screen.height(),
            "geom_left": geom_left,
            "geom_right": geom_right,
            "roll_top": top,
            "roll_bottom": roll_bottom,
            "roll_rect": [layout.roll_rect.min.x, layout.roll_rect.min.y, layout.roll_rect.max.x, layout.roll_rect.max.y],
            "row_h": row_h,
            "view_start_tick": geom.view_start_tick,
            "px_per_tick": geom.px_per_tick,
            "top_pitch_f": self.top_pitch_f(),
            "token_timings": self.token_timing_map,
            "bottom_lane": format!("{:?}", self.bottom_lane),
            "phoneme_ipa_mode": self.phoneme_ipa_mode,
            "ui_rects": self.ui_hit_rects.iter().map(|(k, r)| (k.clone(), [r.min.x, r.min.y, r.max.x, r.max.y])).collect::<std::collections::BTreeMap<_, _>>(),
            "notes": notes,
            "selected": self.selected,
            "tool": format!("{:?}", self.tool),
            "inspector_tab": format!("{:?}", self.inspector_tab),
            "history_open": self.history_open,
            "displayed_pin": self.displayed_pin.value(),
            "preview_active": self.preview_node.is_some(),
            "pending_gesture": self.pending_gesture.is_some(),
            "inline_open": self.inline_lyric.is_some(),
            "ime_composing": self.ime_composing,
            "modal_open": self.file_modal.is_some(),
            "track_passed": check.track_passed,
            "pins_effective": check.effective_count(),
            "pins_total": check.pins.len(),
            "kernel_probe_issues": check.kernel_probe_issues,
            "status": self.status,
            "can_undo": self.session.snapshot().can_undo,
            "can_redo": self.session.snapshot().can_redo,
            "player_state": format!("{:?}", self.player.state()),
            "has_rendered_audio": self.player.has_rendered_audio(),
        })
    }

    fn draw_top_bar(
        &mut self,
        parent: &mut egui::Ui,
        rect: Rect,
        ctx: &egui::Context,
        snapshot: &SessionSnapshot,
    ) {
        parent.painter().rect_filled(rect, 0.0, CHROME_BG);
        let mut ui = parent.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        ui.set_clip_rect(rect);
        let ui = &mut ui;
        let narrow = rect.width() < 1300.0;
        {
            ui.painter().line_segment(
                [
                    Pos2::new(ui.max_rect().left(), ui.max_rect().bottom() - 0.5),
                    Pos2::new(ui.max_rect().right(), ui.max_rect().bottom() - 0.5),
                ],
                Stroke::new(1.0, BORDER_SUBTLE),
            );
            ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    // 品牌符号与标题
                    let (logo_rect, _) = ui.allocate_exact_size(Vec2::new(30.0, 30.0), egui::Sense::hover());
                    draw_logo(ui.painter(), logo_rect);
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.add_space(5.0);
                        ui.label(rich_semi("Parhelion", 16.0, TEXT_PRIMARY));
                    });
                    if !narrow {
                        ui.label(rich("· 幻日调声台", 12.0, TEXT_SECONDARY));
                    }
                    ui.add_space(8.0);
                    ui.separator();

                    // 撤销 / 重做（带人类可读下一步说明）
                    let nodes = self.session.history_nodes();
                    let cursor_val = self.session.history_pin().value();
                    let undo_tip = nodes
                        .iter()
                        .find(|n| n.pin.value() == cursor_val.saturating_sub(1))
                        .map(|n| format!("撤销回「{}」（Ctrl+Z）", history_label_zh(n.label.as_deref())))
                        .unwrap_or_else(|| "撤销（Ctrl+Z）".to_owned());
                    let cur_node_label = nodes
                        .iter()
                        .find(|n| n.pin.value() == cursor_val)
                        .and_then(|n| n.label.as_deref());
                    let redo_tip = if snapshot.can_redo {
                        let next_label = nodes
                            .iter()
                            .find(|n| n.pin.value() == cursor_val + 1)
                            .map(|n| history_label_zh(n.label.as_deref()));
                        format!("重做「{}」（Ctrl+Y）", next_label.unwrap_or("下一步"))
                    } else {
                        "没有可重做的记录".to_owned()
                    };
                    let _ = cur_node_label;
                    if icons::icon_button(ui, Icon::Undo, &undo_tip, snapshot.can_undo && self.preview_node.is_none(), false)
                        .clicked()
                    {
                        self.undo(ctx);
                    }
                    if icons::icon_button(ui, Icon::Redo, &redo_tip, snapshot.can_redo && self.preview_node.is_none(), false)
                        .clicked()
                    {
                        self.redo(ctx);
                    }

                    ui.separator();
                    // 走带：回到开头、播放/暂停、停止、时间码、工程速度
                    if icons::icon_button(ui, Icon::Reset, "回到乐句开头（播放起点归零）", true, false).clicked() {
                        self.player.stop();
                        self.cursor_tick = 0;
                        self.was_playing = false;
                    }
                    let playing = self.player.state() == PlaybackState::Playing;
                    let rendering = self.player.state() == PlaybackState::Rendering;
                    let play_rect_size = Vec2::new(72.0, 32.0);
                    let (play_rect, play_resp) = ui.allocate_exact_size(play_rect_size, egui::Sense::click());
                    let fill = if playing {
                        Color32::from_rgb(62, 52, 32)
                    } else {
                        Color32::from_rgb(38, 46, 62)
                    };
                    let stroke = if playing {
                        Stroke::new(1.0, HUMAN_GOLD)
                    } else if play_resp.hovered() {
                        Stroke::new(1.0, HUMAN_GOLD_DIM)
                    } else {
                        Stroke::new(1.0, BORDER_CONTROL)
                    };
                    ui.painter().rect_filled(play_rect, CornerRadius::same(4), fill);
                    ui.painter().rect_stroke(play_rect, CornerRadius::same(4), stroke, StrokeKind::Inside);
                    let icon = if playing { Icon::Pause } else { Icon::Play };
                    icons::draw_icon(
                        ui.painter(),
                        Rect::from_center_size(Pos2::new(play_rect.left() + 16.0, play_rect.center().y), Vec2::splat(15.0)),
                        icon,
                        HUMAN_GOLD,
                    );
                    let label = if playing {
                        "暂停"
                    } else if rendering {
                        "取消"
                    } else {
                        "试听"
                    };
                    ui.painter().text(
                        Pos2::new(play_rect.left() + 30.0, play_rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        label,
                        semi_font(12.5),
                        if rendering { TEXT_SECONDARY } else { TEXT_PRIMARY },
                    );
                    if rendering {
                        // 1.4s 低对比斜纹细进度条：状态化区域指示，不弹模态遮罩。
                        let t = self.now_seconds(ctx);
                        let phase = ((t * 2.5) % 1.0) as f32;
                        let bar_w = play_rect.width() - 8.0;
                        let sx = play_rect.left() + 4.0 + phase * bar_w * 0.6;
                        ui.painter().line_segment(
                            [
                                Pos2::new(sx, play_rect.bottom() - 3.0),
                                Pos2::new((sx + 18.0).min(play_rect.right() - 4.0), play_rect.bottom() - 3.0),
                            ],
                            Stroke::new(2.0, HUMAN_GOLD_DIM),
                        );
                    }
                    self.ui_hit_rects.insert("play".to_owned(), play_rect);
                    if play_resp
                        .on_hover_text("试听 / 暂停（Space）· 播放起点为标尺处的象牙白播放线")
                        .clicked()
                    {
                        self.toggle_playback(ctx);
                    }
                    if icons::icon_button(ui, Icon::Stop, "停止并保留当前播放位置", playing || rendering, false).clicked() {
                        self.toggle_playback(ctx);
                    }

                    let playhead_ticks = self
                        .playhead_tick()
                        .unwrap_or(self.cursor_tick as f64);
                    let beats_total = playhead_ticks / TPQN_DEFAULT as f64;
                    let bar_no = (beats_total / 4.0).floor() as u64 + 1;
                    let beat_in_bar = (beats_total % 4.0).floor() as u64 + 1;
                    let sub_beats = ((beats_total % 1.0) * 100.0).floor() as u64;
                    let timecode = format!("{bar_no:02}.{beat_in_bar:02}.{sub_beats:02}");
                    let (tc_rect, _) = ui.allocate_exact_size(Vec2::new(86.0, 30.0), egui::Sense::hover());
                    ui.painter().rect_filled(tc_rect, CornerRadius::same(4), WELL_BG);
                    ui.painter().rect_stroke(tc_rect, CornerRadius::same(4), Stroke::new(1.0, BORDER_SUBTLE), StrokeKind::Inside);
                    text_center(ui.painter(), tc_rect, &timecode, mono_font(14.0), TEXT_PRIMARY);

                    ui.add_space(6.0);
                    ui.label(rich("BPM", 11.0, TEXT_MUTED));
                    let mut bpm_val = self.project_bpm();
                    let bpm_resp = ui.add(
                        egui::DragValue::new(&mut bpm_val)
                            .range(40.0..=220.0)
                            .speed(0.5)
                            .max_decimals(1)
                            .min_decimals(0),
                    );
                    if bpm_resp.changed() && self.preview_node.is_none() {
                        let milli = (bpm_val * 1000.0).round().max(1.0) as u64;
                        let result = self.session.set_tempo_milli_bpm(self.displayed_pin, milli);
                        self.report_edit(result, format!("工程速度已设为 {bpm_val:.1} BPM（同一 History）"), ctx);
                    }
                    bpm_resp.on_hover_text("工程全局速度（写入内核 tempo 轨，可撤销）；与右侧试听倍率分开");
                    ui.label(rich("4/4", 12.0, TEXT_SECONDARY)).on_hover_text("默认拍号读数（应用层尚未开放拍号编辑）");

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(10.0);
                        // 最右侧：保存 / 打开 / 导出 WAV
                        let export_r = ui.add_enabled(
                            self.player.has_rendered_audio(),
                            egui::Button::new(rich("导出 WAV", 12.0, TEXT_SECONDARY)),
                        );
                        let export_rect = export_r.rect;
                        if export_r
                            .on_hover_text("导出最近一次试听渲染的 48kHz 立体声 PCM WAV")
                            .clicked()
                        {
                            self.export_wav_now(ctx);
                        }
                        let open_r = ui.button(rich("打开", 12.0, TEXT_SECONDARY));
                        let open_rect = open_r.rect;
                        if open_r.clicked() {
                            self.file_path_input = self.project_path.clone();
                            self.file_modal = Some(FileModalMode::Open);
                        }
                        let save_r = ui
                            .button(rich("保存", 12.0, TEXT_SECONDARY))
                            .on_hover_text(format!("保存工程 JSON（含手调与冲突状态）· {}", self.project_path));
                        let save_rect = save_r.rect;
                        if save_r.clicked() {
                            self.save_project_now(ctx);
                        }
                        self.ui_hit_rects.insert("open_btn".to_owned(), open_rect);
                        self.ui_hit_rects.insert("save_btn".to_owned(), save_rect);
                        self.ui_hit_rects.insert("export_wav_btn".to_owned(), export_rect);
                        if icons::icon_button(ui, Icon::Save, "另存工程路径…", true, false).clicked() {
                            self.file_path_input = self.project_path.clone();
                            self.file_modal = Some(FileModalMode::SaveAs);
                        }

                        ui.separator();
                        // 音色与基底唱法
                        combo_box(ui, "top_voice_body", self.voice_body.label(), 58.0, |ui| {
                            for body in VoiceBody::ALL {
                                ui.selectable_value(&mut self.voice_body, body, body.label());
                            }
                        });
                        combo_box(ui, "top_pitch_engine", self.pitch_engine.label(), 108.0, |ui| {
                            for kind in PitchEngineKind::ALL {
                                ui.selectable_value(&mut self.pitch_engine, kind, kind.label());
                            }
                        });
                        if !narrow {
                            // 外层已是 right_to_left，这里显式建 LTR 子 Ui，保证视觉顺序为 [物理建模预览] [试听倍率] [100%]。
                            let (r_box, _) =
                                ui.allocate_exact_size(Vec2::new(180.0, 30.0), egui::Sense::hover());
                            let mut cui = ui.new_child(
                                egui::UiBuilder::new()
                                    .max_rect(r_box)
                                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
                            );
                            cui.spacing_mut().item_spacing.x = 6.0;
                            cui.label(rich("物理建模预览", 11.0, SKY)).on_hover_text(
                                "即时试听来自 Chimera 物理建模声道。\n生效的音高与音素时长手调会真实进入发声。",
                            );
                            cui.label(rich("试听倍率", 11.0, TEXT_MUTED));
                            let mut rate_pct = (self.preview_rate * 100.0).round() as i32;
                            if cui
                                .add(egui::DragValue::new(&mut rate_pct).range(50..=150).suffix("%"))
                                .on_hover_text("试听倍率（仅改变即时试听速率，不改写工程速度轨）")
                                .changed()
                            {
                                self.preview_rate = (rate_pct as f32 / 100.0).clamp(0.5, 1.5);
                            }
                        }
                    });
                });
        }
    }

    fn draw_left_panel(
        &mut self,
        parent: &mut egui::Ui,
        rect: Rect,
        ctx: &egui::Context,
        _snapshot: &SessionSnapshot,
    ) {
        parent.painter().rect_filled(rect, 0.0, PANEL_BG);
        let mut ui = parent.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        ui.set_clip_rect(rect);
        let ui = &mut ui;
        {
            ui.painter().line_segment(
                [
                    Pos2::new(ui.max_rect().right() - 0.5, ui.max_rect().top()),
                    Pos2::new(ui.max_rect().right() - 0.5, ui.max_rect().bottom()),
                ],
                Stroke::new(1.0, BORDER_SUBTLE),
            );
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                ui.label(rich_semi("声乐轨", 13.0, TEXT_PRIMARY));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(10.0);
                    if self.preview_node.is_some() {
                        ui.label(rich("预览中", 11.0, SKY));
                    } else if icons::icon_button(
                        ui,
                        Icon::Plus,
                        "添加一条声乐轨（同一 History，可撤销）",
                        true,
                        false,
                    )
                    .clicked()
                        && self.preview_node.is_none()
                    {
                        let id = self.session.next_available_track_id("vocal");
                        let result = self.session.add_vocal_track(self.displayed_pin, &id);
                        if result.is_ok() {
                            self.track = id;
                            self.selected.clear();
                            self.draft = None;
                            self.sync_after_history_change();
                        }
                        self.report_edit(result, "已添加声乐轨", ctx);
                    }
                });
            });
            ui.add_space(6.0);

            let track_colors = [
                SKY,
                HARMONY_ACCENT,
                HUMAN_GOLD,
                Color32::from_rgb(116, 224, 198),
            ];
            let display_snap = self.display_snapshot();
            for (idx, track) in display_snap.tracks.iter().enumerate() {
                let is_active = track.id == self.track;
                let color = track_colors[idx % track_colors.len()];
                let (rect, resp) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), 45.0),
                    egui::Sense::click(),
                );
                ui.painter().rect_filled(
                    rect,
                    CornerRadius::ZERO,
                    if is_active {
                        Color32::from_rgb(24, 31, 46)
                    } else {
                        PANEL_BG
                    },
                );
                ui.painter().rect_filled(
                    Rect::from_min_size(
                        rect.min,
                        Vec2::new(if is_active { 3.5 } else { 2.0 }, rect.height()),
                    ),
                    0.0,
                    if is_active {
                        color
                    } else {
                        color.gamma_multiply(0.38)
                    },
                );
                ui.painter().text(
                    rect.left_top() + Vec2::new(12.0, 10.0),
                    egui::Align2::LEFT_TOP,
                    track_display_name(&track.id),
                    semi_font(12.5),
                    if is_active {
                        TEXT_PRIMARY
                    } else {
                        TEXT_SECONDARY
                    },
                );
                ui.painter().text(
                    rect.left_top() + Vec2::new(12.0, 26.0),
                    egui::Align2::LEFT_TOP,
                    format!(
                        "{} 个音符 · {}",
                        track.notes.len(),
                        if track.id == "lead" {
                            "主唱声部"
                        } else {
                            "和声声部"
                        }
                    ),
                    sans_font(11.0),
                    TEXT_MUTED,
                );
                // 轨道迷你音高轮廓 sparkline（真实音高数据）
                if !track.notes.is_empty() {
                    let min_p = track
                        .notes
                        .iter()
                        .map(|n| n.content.pitch)
                        .min()
                        .unwrap_or(60) as f32;
                    let max_p = track
                        .notes
                        .iter()
                        .map(|n| n.content.pitch)
                        .max()
                        .unwrap_or(67) as f32;
                    let min_t = track.notes.iter().map(|n| n.start_tick).min().unwrap_or(0) as f32;
                    let max_t = track.notes.iter().map(|n| n.end_tick).max().unwrap_or(480) as f32;
                    let mut pts = Vec::new();
                    for n in &track.notes {
                        let x = rect.right() - 66.0
                            + (n.start_tick as f32 - min_t) / (max_t - min_t).max(1.0) * 54.0;
                        let y = rect.top() + 29.0
                            - ((n.content.pitch as f32 - min_p) / (max_p - min_p).max(1.0)) * 14.0;
                        pts.push(Pos2::new(x, y));
                    }
                    if pts.len() > 1 {
                        draw_glow_polyline(
                            ui.painter(),
                            &pts,
                            color.gamma_multiply(if is_active { 1.0 } else { 0.55 }),
                            1.5,
                            if is_active { 56 } else { 22 },
                        );
                    }
                }
                if resp.clicked() && self.preview_node.is_none() {
                    self.track = track.id.clone();
                    self.selected.clear();
                    self.draft = None;
                    self.preview_node = None;
                    self.score_cache_key = None;
                    self.curve_cache_key = None;
                    self.receipt_key = None;
                    self.select_first_note_or_clear();
                }
            }

            ui.add_space(6.0);
            ui.painter().line_segment(
                [
                    Pos2::new(ui.max_rect().left() + 12.0, ui.cursor().top()),
                    Pos2::new(ui.max_rect().right() - 12.0, ui.cursor().top()),
                ],
                Stroke::new(1.0, BORDER_SUBTLE),
            );
            ui.add_space(6.0);

            // 手调状态概览：预览时读预览快照的手调检查；图标统一用 draw_glyph 矢量绘制。
            let check = if let Some((pin, _)) = &self.preview_node {
                self.session
                    .inspect_pins_at(*pin, &self.track, &self.pin_host())
                    .unwrap_or_default()
            } else {
                self.check_cache.clone().unwrap_or_default()
            };
            let eff = check
                .pins
                .iter()
                .filter(|p| p.status == PinStatus::Effective)
                .count();
            let review = check
                .pins
                .iter()
                .filter(|p| p.status == PinStatus::NeedsReview)
                .count();
            let inapp = check
                .pins
                .iter()
                .filter(|p| p.status != PinStatus::Effective && p.status != PinStatus::NeedsReview)
                .count();
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                ui.label(rich_semi("本轨手调", 12.5, TEXT_PRIMARY));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(10.0);
                    if check.pins.is_empty() {
                        pill_label(ui, "暂无手调", TEXT_MUTED, false);
                    } else if eff == check.pins.len() {
                        pill_label(ui, "全部生效", GOOD_GREEN_LEFT, true);
                    } else if inapp > 0 {
                        pill_label(ui, "含超范围项", CORAL, false);
                    } else if eff == 0 {
                        pill_label(ui, "全部待确认", SAND, false);
                    } else {
                        pill_label(ui, "部分生效", SAND, false);
                    }
                });
            });
            ui.add_space(6.0);
            for (glyph, col, label, count) in [
                (Glyph::Keep, GOOD_GREEN_LEFT, "生效中 · 参与试听", eff),
                (Glyph::Pending, SAND, "待确认 · 暂停发声", review),
                (Glyph::Degrade, CORAL, "超范围 · 暂停发声", inapp),
            ] {
                ui.horizontal(|ui| {
                    ui.add_space(14.0);
                    let (r, _) =
                        ui.allocate_exact_size(Vec2::new(20.0, 18.0), egui::Sense::hover());
                    draw_glyph(ui.painter(), r.center(), 3.6, glyph, col);
                    ui.label(rich(
                        label,
                        11.5,
                        if count > 0 { TEXT_PRIMARY } else { TEXT_MUTED },
                    ));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(16.0);
                        ui.label(rich(
                            count.to_string(),
                            11.5,
                            if count > 0 { col } else { TEXT_MUTED },
                        ));
                    });
                });
            }
            if !check.track_passed && !check.pins.is_empty() {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    if small_button(ui, "查看手调对账单 →", true).clicked() {
                        self.inspector_tab = InspectorTab::Receipt;
                    }
                });
            }

            ui.add_space(6.0);
            ui.painter().line_segment(
                [
                    Pos2::new(ui.max_rect().left() + 12.0, ui.cursor().top()),
                    Pos2::new(ui.max_rect().right() - 12.0, ui.cursor().top()),
                ],
                Stroke::new(1.0, BORDER_SUBTLE),
            );
            ui.add_space(6.0);

            if self.guide_panel_visible {
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    ui.label(rich_semi("示范切片", 12.5, TEXT_PRIMARY));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(10.0);
                        ui.label(rich("真实内核调用", 10.5, TEXT_MUTED));
                    });
                });
                ui.add_space(6.0);

                egui::ScrollArea::vertical()
                    .id_salt("scene_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for (scene_idx, scene) in DemoScene::ALL.into_iter().enumerate() {
                            let active = self.scene == scene;
                            let (rect, resp) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width(), 39.0),
                                egui::Sense::click(),
                            );
                            let bg = if active {
                                Color32::from_rgb(38, 46, 62)
                            } else if resp.hovered() {
                                Color32::from_rgb(33, 39, 53)
                            } else {
                                PANEL_BG
                            };
                            ui.painter().rect_filled(rect, CornerRadius::same(4), bg);
                            if active {
                                ui.painter().rect_filled(
                                    Rect::from_min_size(
                                        rect.left_top(),
                                        Vec2::new(2.5, rect.height()),
                                    ),
                                    0.0,
                                    HUMAN_GOLD,
                                );
                            }
                            ui.painter().text(
                                rect.left_top() + Vec2::new(12.0, 3.0),
                                egui::Align2::LEFT_TOP,
                                scene.title(),
                                semi_font(12.0),
                                if active { HUMAN_GOLD } else { TEXT_PRIMARY },
                            );
                            ui.painter().text(
                                rect.left_top() + Vec2::new(12.0, 21.0),
                                egui::Align2::LEFT_TOP,
                                scene.subtitle(),
                                sans_font(10.0),
                                TEXT_MUTED,
                            );
                            self.ui_hit_rects
                                .insert(format!("scene_card_{scene_idx}"), rect);
                            if resp.clicked() {
                                self.load_scene(scene, ctx);
                            }
                        }

                        ui.add_space(6.0);
                        self.draw_scene_actions(ui, ctx);
                    });
            } else {
                // 成片导览态：左栏保持干净产品面板，显示符号图例与核心价值说明，不出现脚本测试说明书。
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    ui.label(rich_semi("符号图例", 12.5, TEXT_PRIMARY));
                });
                ui.add_space(6.0);
                for (glyph, col, text) in [
                    (Glyph::Keep, SKY, "保留局部参数"),
                    (Glyph::Redirect, AMBER_ORANGE, "重新挂到目标位置"),
                    (Glyph::Pending, SAND, "待确认 · 暂停发声"),
                    (Glyph::Degrade, CORAL, "暂不生效，原样保留"),
                ] {
                    ui.horizontal(|ui| {
                        ui.add_space(14.0);
                        let (r, _) =
                            ui.allocate_exact_size(Vec2::new(18.0, 24.0), egui::Sense::hover());
                        draw_glyph(ui.painter(), r.center(), 3.8, glyph, col);
                        ui.label(rich(text, 11.0, TEXT_SECONDARY));
                    });
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    let frame_w = (ui.available_width() - 12.0).max(140.0);
                    egui::Frame::new()
                        .fill(WELL_BG)
                        .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                        .corner_radius(CornerRadius::same(5))
                        .inner_margin(egui::Margin::symmetric(10, 9))
                        .show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.set_width((frame_w - 22.0).max(120.0));
                                ui.label(rich("对账单不替你做主", 12.0, HUMAN_GOLD));
                                ui.add_space(3.0);
                                ui.add(egui::Label::new(rich(
                                    "每一笔手调挂在哪、改了什么、为什么暂停，都摆在明面上；只有你点确认，改动才落进乐谱。",
                                    11.0,
                                    TEXT_SECONDARY,
                                )).wrap());
                            });
                        });
                });
            }
        }
    }

    fn draw_scene_actions(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            ui.label(rich_semi("分步演示", 12.0, TEXT_SECONDARY));
        });
        ui.add_space(4.0);
        match self.scene {
            DemoScene::Studio => {
                scene_tip(
                    ui,
                    "双击空白加音符；双击歌词原位改词；B 手绘音高；Delete 删除。",
                );
                self.action_row(
                    ui,
                    "试听当前乐句（Space）",
                    true,
                    |s, ctx| s.toggle_playback(ctx),
                    ctx,
                );
                self.action_row(
                    ui,
                    "选中音符「尾音上挑」",
                    self.selected.len() == 1,
                    |s, ctx| s.apply_pitch_preset("lift", ctx),
                    ctx,
                );
                self.action_row(
                    ui,
                    "拆分选中音符",
                    self.selected.len() == 1,
                    |s, ctx| s.split_selected_midpoint(ctx),
                    ctx,
                );
                self.action_row(
                    ui,
                    "合并相邻音符（M）",
                    !self.selected.is_empty(),
                    |s, ctx| s.merge_selection_or_next(ctx),
                    ctx,
                );
            }
            DemoScene::Follow => {
                scene_tip(
                    ui,
                    "弯音只认音符身份，横移跟走；声母时长看字音，改词后先待确认。",
                );
                self.action_row(
                    ui,
                    "「云」横移 +1 拍",
                    true,
                    |s, ctx| s.follow_slice_move(ctx),
                    ctx,
                );
                let cur_n_chuang_lyric = self
                    .session
                    .snapshot()
                    .note("lead", "n_chuang")
                    .and_then(|n| n.content.lyric.clone())
                    .unwrap_or_default();
                let change_btn_label = if cur_n_chuang_lyric == "长" {
                    "把「长」改回「窗」"
                } else {
                    "「窗」改词为「长」"
                };
                self.action_row(
                    ui,
                    change_btn_label,
                    true,
                    |s, ctx| s.follow_slice_change_lyric(ctx),
                    ctx,
                );
                let note_long = self.session.snapshot().note("lead", "n_chuang").is_some();
                self.action_row(
                    ui,
                    "「长」读 cháng（长短）",
                    note_long,
                    |s, ctx| {
                        s.select_single("n_chuang");
                        s.apply_pronunciation("chang2", ctx);
                    },
                    ctx,
                );
                self.action_row(
                    ui,
                    "「长」读 zhǎng（生长）",
                    note_long,
                    |s, ctx| {
                        s.select_single("n_chuang");
                        s.apply_pronunciation("zhang3", ctx);
                    },
                    ctx,
                );
            }
            DemoScene::SplitMerge => {
                let snap = self.session.snapshot();
                let has_split = self.find_right_chuang_id() != "";
                let merged = !has_split
                    && snap
                        .track("lead")
                        .and_then(|t| t.notes.iter().find(|n| n.id == "n_chuang"))
                        .is_some_and(|n| n.end_tick == 1680);
                let check_ok = self.check_cache.as_ref().is_some_and(|c| c.track_passed);
                let pin_count = self.check_cache.as_ref().map_or(0, |c| c.pins.len());
                let right_id = self.find_right_chuang_id();
                let right_pins = if right_id.is_empty() {
                    0
                } else {
                    self.check_cache
                        .as_ref()
                        .map_or(0, |c| c.pins_for_note(&right_id).len())
                };
                let healed = merged && check_ok && pin_count >= 2;

                let steps = [
                    ("拆分「窗」为两半", !has_split, has_split || merged),
                    (
                        "画右半弯音与韵母时长",
                        has_split,
                        (has_split && right_pins >= 2) || (merged && pin_count >= 2),
                    ),
                    (
                        "合回「窗」（先看预检）",
                        has_split && right_pins >= 2,
                        merged,
                    ),
                    ("对账单确认恢复手调", merged && !check_ok, healed),
                ];
                for (idx, (label, enabled, done)) in steps.into_iter().enumerate() {
                    let num = (idx + 1) as u32;
                    self.step_action_row(ui, label, done, enabled, num, ctx);
                }
            }
            DemoScene::OutOfRange => {
                scene_tip(ui, "超范围的手调不截断、不删除，原始数据完整保留。");
                let shortened = self
                    .session
                    .snapshot()
                    .note("lead", "n_chuang")
                    .is_some_and(|n| n.end_tick == 1440);
                let track_ok = self.check_cache.as_ref().is_some_and(|c| c.track_passed);
                let verified = self.last_degraded_run.is_some();
                let all_degraded = self
                    .receipt_plan
                    .as_ref()
                    .is_some_and(|p| p.applicable_count == 0 && p.degraded_count > 0);
                self.step_action_row(
                    ui,
                    "在中点拆分「窗」，看超出的点",
                    shortened,
                    !shortened,
                    101,
                    ctx,
                );
                self.step_action_row(
                    ui,
                    "验证不缩放（不改数据）",
                    verified,
                    all_degraded,
                    102,
                    ctx,
                );
                self.step_action_row(
                    ui,
                    "按比例收进音符时长",
                    shortened && track_ok,
                    shortened && !track_ok,
                    103,
                    ctx,
                );
            }
        }
    }

    fn action_row(
        &mut self,
        ui: &mut egui::Ui,
        label: &str,
        enabled: bool,
        action: impl FnOnce(&mut Self, &egui::Context),
        ctx: &egui::Context,
    ) {
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            let w = (ui.available_width() - 24.0).max(120.0);
            let (rect, resp) = ui.allocate_exact_size(
                Vec2::new(w, 28.0),
                if enabled {
                    egui::Sense::click()
                } else {
                    egui::Sense::hover()
                },
            );
            let (fill, stroke, txt_col) = if !enabled {
                (
                    Color32::from_rgb(25, 30, 40),
                    Color32::from_rgb(46, 54, 70),
                    Color32::from_rgb(124, 135, 156),
                )
            } else if resp.hovered() {
                (Color32::from_rgb(40, 48, 64), BORDER_CONTROL, TEXT_PRIMARY)
            } else {
                (Color32::from_rgb(30, 37, 51), BORDER_SUBTLE, TEXT_PRIMARY)
            };
            ui.painter().rect_filled(rect, CornerRadius::same(4), fill);
            ui.painter().rect_stroke(
                rect,
                CornerRadius::same(4),
                Stroke::new(1.0, stroke),
                StrokeKind::Inside,
            );
            ui.painter()
                .with_clip_rect(rect.shrink2(Vec2::new(8.0, 0.0)))
                .text(
                    Pos2::new(rect.left() + 10.0, rect.center().y),
                    Align2::LEFT_CENTER,
                    label,
                    sans_font(11.5),
                    txt_col,
                );
            if enabled && resp.clicked() {
                action(self, ctx);
            }
        });
        ui.add_space(4.0);
    }

    fn step_action_row(
        &mut self,
        ui: &mut egui::Ui,
        label: &str,
        done: bool,
        enabled: bool,
        step_id: u32,
        ctx: &egui::Context,
    ) {
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            let w = (ui.available_width() - 12.0).max(120.0);
            let (rect, resp) = ui.allocate_exact_size(
                Vec2::new(w, 27.0),
                if enabled && !done {
                    egui::Sense::click()
                } else {
                    egui::Sense::hover()
                },
            );
            self.ui_hit_rects.insert(format!("step_{step_id}"), rect);
            // 三态严格区分：✓ 已完成（低亮灰金）/ ▸ 当前可做（亮金细边）/ ○ 未解锁（灰边灰字）
            let (fill, stroke, txt_col, icon_col) = if done {
                (
                    Color32::from_rgb(32, 36, 44),
                    Color32::from_rgb(78, 72, 50),
                    Color32::from_rgb(182, 174, 148),
                    HUMAN_GOLD.gamma_multiply(0.8),
                )
            } else if enabled {
                (
                    Color32::from_rgb(40, 42, 44),
                    HUMAN_GOLD_DIM,
                    TEXT_PRIMARY,
                    HUMAN_GOLD,
                )
            } else {
                (
                    Color32::from_rgb(24, 29, 39),
                    Color32::from_rgb(46, 54, 70),
                    Color32::from_rgb(128, 139, 160),
                    Color32::from_rgb(110, 121, 142),
                )
            };
            ui.painter().rect_filled(rect, CornerRadius::same(5), fill);
            ui.painter().rect_stroke(
                rect,
                CornerRadius::same(5),
                Stroke::new(if !done && enabled { 1.3 } else { 1.0 }, stroke),
                StrokeKind::Inside,
            );
            let ic = Pos2::new(rect.left() + 14.0, rect.center().y);
            if done {
                ui.painter().add(egui::Shape::line(
                    vec![
                        Pos2::new(ic.x - 4.5, ic.y + 0.5),
                        Pos2::new(ic.x - 1.2, ic.y + 3.8),
                        Pos2::new(ic.x + 5.0, ic.y - 3.5),
                    ],
                    Stroke::new(1.8, icon_col),
                ));
            } else if enabled {
                ui.painter().add(egui::Shape::convex_polygon(
                    vec![
                        Pos2::new(ic.x - 2.5, ic.y - 4.5),
                        Pos2::new(ic.x + 3.5, ic.y),
                        Pos2::new(ic.x - 2.5, ic.y + 4.5),
                    ],
                    icon_col,
                    Stroke::NONE,
                ));
            } else {
                ui.painter()
                    .circle_stroke(ic, 3.6, Stroke::new(1.2, icon_col));
            }
            let text_x = rect.left() + 27.0;
            ui.painter()
                .with_clip_rect(Rect::from_min_max(
                    Pos2::new(text_x, rect.top()),
                    Pos2::new(rect.right() - 4.0, rect.bottom()),
                ))
                .text(
                    Pos2::new(text_x, rect.center().y),
                    Align2::LEFT_CENTER,
                    label,
                    sans_font(11.5),
                    txt_col,
                );
            if enabled && !done && resp.clicked() {
                match (self.scene, step_id) {
                    (DemoScene::SplitMerge, 1..=4) => self.split_merge_scene_action(step_id, ctx),
                    (DemoScene::OutOfRange, 101) => self.out_of_range_split(ctx),
                    (DemoScene::OutOfRange, 102) => self.run_all_degraded_to_prove_zero_edge(ctx),
                    (DemoScene::OutOfRange, 103) => self.rescale_all_degraded(ctx),
                    _ => {}
                }
            }
        });
        ui.add_space(4.0);
    }

    fn draw_status_bar(
        &mut self,
        parent: &mut egui::Ui,
        rect: Rect,
        ctx: &egui::Context,
        snapshot: &SessionSnapshot,
    ) {
        parent.painter().rect_filled(rect, 0.0, CHROME_BG);
        parent.painter().line_segment(
            [rect.left_top(), rect.right_top()],
            Stroke::new(1.0, BORDER_SUBTLE),
        );
        let mut ui = parent.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        ui.set_clip_rect(rect);
        let ui = &mut ui;
        ui.horizontal(|ui| {
            ui.add_space(10.0);
            let dot_c = Pos2::new(ui.cursor().left() + 3.0, ui.cursor().top() + 13.0);
            let is_preview = self.preview_node.is_some();
            ui.painter().circle_filled(
                dot_c,
                3.0,
                if is_preview {
                    SKY
                } else {
                    self.status_kind.color()
                },
            );
            ui.add_space(10.0);
            if is_preview {
                ui.label(rich(
                    "只读预览历史版本 · 当前工程未改动（Esc 退出预览）",
                    11.5,
                    SKY,
                ));
            } else {
                ui.label(rich(&self.status, 11.5, TEXT_SECONDARY));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(10.0);
                let dirty = if snapshot.history_pin == self.saved_history_pin {
                    "已保存到本次打开状态"
                } else {
                    "有未存盘改动"
                };
                if let Some(adapter) = self
                    .adapters
                    .ids()
                    .first()
                    .and_then(|id| self.adapters.get(id))
                {
                    let dag = adapter.dag_spec();
                    ui.label(rich_mono(
                        format!(
                            "DAG: {} ({} 阶段)",
                            adapter.display_name(),
                            dag.stages.len()
                        ),
                        11.0,
                        SKY,
                    ));
                    ui.label(rich("·", 11.0, TEXT_MUTED));
                }
                ui.label(rich(dirty, 11.0, TEXT_MUTED));
                ui.separator();
                let hint = if ctx.wants_keyboard_input() {
                    "正在文本输入（快捷键已隔离，支持中文输入法候选）"
                } else {
                    match self.tool {
                        ToolMode::Select => {
                            "V 选择 · B 手绘音高 · S 拆分 · M 合并 · 拖动边缘改时值 · 空格试听"
                        }
                        ToolMode::DrawPitch => {
                            "手绘音高：在音符上或下方偏移轨拖动绘制，松手一次提交"
                        }
                        ToolMode::Split => "拆分工具：移动到音符上查看切点与手调影响，点击切分",
                    }
                };
                ui.label(rich(hint, 11.0, TEXT_MUTED));
            });
        });
    }

    fn draw_modals(&mut self, ctx: &egui::Context) {
        if let Some(mode) = self.file_modal {
            let mut open = true;
            egui::Window::new(match mode {
                FileModalMode::Open => "打开工程 JSON / 导入 MIDI",
                FileModalMode::SaveAs => "另存工程 JSON / 导出 MIDI",
            })
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .frame(
                egui::Frame::new()
                    .fill(PANEL_BG)
                    .stroke(Stroke::new(1.0, ELEVATED_BORDER))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::symmetric(16, 14)),
            )
            .show(ctx, |ui| {
                ui.set_width(420.0);
                ui.label(rich("文件路径（相对路径相对于程序工作目录）", 12.0, TEXT_SECONDARY));
                ui.add_space(6.0);
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.file_path_input)
                        .font(sans_font(13.0))
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(6.0);
                ui.label(rich(
                    "支持 .json 工程（含全部手调与冲突状态）及标准 .mid MIDI 导入导出；重新打开后撤销栈从干净初始版本开始。",
                    11.0,
                    TEXT_MUTED,
                ));
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let label = match mode {
                            FileModalMode::Open => "打开",
                            FileModalMode::SaveAs => "保存",
                        };
                        if button_styled(ui, label, true, true, true).clicked()
                            || (resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                        {
                            match mode {
                                FileModalMode::Open => self.load_project_now(ctx),
                                FileModalMode::SaveAs => {
                                    self.project_path = self.file_path_input.clone();
                                    self.save_project_now(ctx);
                                }
                            }
                        }
                        if small_button(ui, "取消", true).clicked() {
                            self.file_modal = None;
                        }
                    });
                });
            });
            if !open {
                self.file_modal = None;
            }
        }
    }

    fn draw_toast(&self, ctx: &egui::Context) {
        let Some((msg, kind, born)) = &self.toast else {
            return;
        };
        let now = self.now_seconds(ctx);
        let age = (now - born).max(0.0);
        if age > 4.2 {
            return;
        }
        // 0ms 出现，最后 500ms 轻微淡出；从不抖动，也不挤动布局。
        let alpha = (if age > 3.7 {
            ((4.2 - age) / 0.5).clamp(0.0, 1.0)
        } else {
            1.0
        }) as f32;
        let font = sans_font(12.0);
        let tw = ctx.fonts(|f| {
            f.layout(msg.clone(), font.clone(), Color32::WHITE, f32::INFINITY)
                .size()
                .x
        });
        let outer_w = (tw + 30.0).clamp(90.0, 580.0);
        let toast_y = if self.pending_gesture.is_some() {
            136.0
        } else {
            62.0
        };
        egui::Area::new(egui::Id::new("nonmodal_toast"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_TOP, Vec2::new(-63.0, toast_y))
            .interactable(false)
            .show(ctx, |ui| {
                let frame = egui::Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(
                        35,
                        42,
                        56,
                        (242.0 * alpha) as u8,
                    ))
                    .stroke(Stroke::new(1.0, kind.color().gamma_multiply(alpha)))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(egui::Margin::symmetric(14, 7));
                frame.show(ui, |ui| {
                    ui.set_width(outer_w - 28.0);
                    ui.add(
                        egui::Label::new(rich(msg, 12.0, TEXT_PRIMARY.gamma_multiply(alpha)))
                            .wrap(),
                    );
                });
            });
    }
}

fn scene_tip(ui: &mut egui::Ui, text: &str) {
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        let w = (ui.available_width() - 14.0).max(110.0);
        ui.vertical(|ui| {
            ui.set_width(w);
            ui.add(egui::Label::new(rich(text, 11.0, TEXT_MUTED)).wrap());
        });
    });
    ui.add_space(6.0);
}

fn pill_label(ui: &mut egui::Ui, text: &str, color: Color32, solid: bool) {
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(text.chars().count() as f32 * 11.0 + 18.0, 20.0),
        egui::Sense::hover(),
    );
    let bg = if solid {
        Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 28)
    } else {
        WELL_BG
    };
    ui.painter().rect_filled(rect, CornerRadius::same(10), bg);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(10),
        Stroke::new(1.0, color.gamma_multiply(0.7)),
        StrokeKind::Inside,
    );
    text_center(ui.painter(), rect, text, sans_font(10.5), color);
}

pub fn track_display_name(id: &str) -> String {
    match id {
        "lead" => "主旋律".to_owned(),
        "harmony" => "和声伴唱".to_owned(),
        other => other.to_owned(),
    }
}

fn main() -> eframe::Result {
    #[cfg(feature = "demo-harness")]
    let (initial_scene, capture, is_capture) = {
        let args: Vec<String> = std::env::args().collect();
        let initial_scene = automation::initial_scene_from_args(&args);
        let capture = automation::CaptureRunner::from_args(&args);
        let is_capture = capture.is_some();
        (initial_scene, capture, is_capture)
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
            let app = Editor::new(cc, capture, initial_scene);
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
        // 跨帧跟踪 IME 组合态，与 egui-winit 的 Enabled/Commit/Disabled 生命周期一致：
        // 防止 Preedit 在上一帧、Enter 在下一帧到达时绕过单帧 Ime 事件检查提前提交歌词。
        for ev in ctx.input(|i| i.events.clone()) {
            if let egui::Event::Ime(ime) = ev {
                match ime {
                    egui::ImeEvent::Enabled => self.ime_composing = true,
                    egui::ImeEvent::Commit(_) | egui::ImeEvent::Disabled => {
                        self.ime_composing = false
                    }
                    egui::ImeEvent::Preedit(_) => {}
                }
            }
        }
        // 截图回读与确定性脚本推进放在最前，保证每个逻辑帧只推进一次模拟时间。
        #[cfg(feature = "demo-harness")]
        if self.capture.is_some() {
            let mut cap = self.capture.take().expect("capture checked above");
            cap.process_before_ui(ctx, self);
            self.capture = Some(cap);
        }

        if let Some(result) = self.player.poll() {
            match result {
                Ok(msg) => self.set_status(msg, StatusKind::Good),
                Err(msg) => self.set_status(msg, StatusKind::Error),
            }
        }
        if self.was_playing && self.player.state() == PlaybackState::Idle {
            self.was_playing = false;
            self.set_status("试听结束 · 点空格再次对比听感", StatusKind::Info);
        }

        self.displayed_pin = self.session.history_pin();
        let is_seq_cap = self.is_sequence_capture();
        #[cfg(feature = "demo-harness")]
        let cap_drives = self.capture.as_ref().is_some_and(|c| c.drives_simulation());
        #[cfg(not(feature = "demo-harness"))]
        let cap_drives = false;
        if !cap_drives || is_seq_cap {
            // 序列模式同样运行真实快捷键处理，使注入的 Ctrl+Z / Esc / V 等事件走真实处理路径。
            self.handle_shortcuts(ctx);
            if !cap_drives
                && (!matches!(self.player.state(), PlaybackState::Idle)
                    || self.explain_anim.is_some()
                    || self.highlight_note.is_some()
                    || self.toast.is_some())
            {
                ctx.request_repaint_after(Duration::from_millis(16));
            }
        }

        self.refresh_caches();
        self.ui_hit_rects.clear();
        let snapshot = self.session.snapshot();

        // 固定桌面骨架：同一根 Ui 按精确矩形切分并独立裁剪，杜绝面板互相撑开错位。
        egui::CentralPanel::default()
            .frame(frame_fill(CHROME_BG, 0, 0))
            .show(ctx, |root| {
                let screen = root.max_rect();
                let top_h = 56.0;
                let is_seq_capture = self.is_sequence_capture();
                let status_h = if is_seq_capture { 62.0 } else { 26.0 };
                let left_w = 214.0;
                let right_w = 340.0;
                let body_top = top_h;
                let body_bottom = screen.bottom() - status_h;

                let top_rect =
                    Rect::from_min_max(screen.left_top(), Pos2::new(screen.right(), top_h));
                let status_rect = Rect::from_min_max(
                    Pos2::new(screen.left(), body_bottom),
                    screen.right_bottom(),
                );
                let left_rect = Rect::from_min_max(
                    Pos2::new(screen.left(), body_top),
                    Pos2::new(screen.left() + left_w, body_bottom),
                );
                let right_rect = Rect::from_min_max(
                    Pos2::new(screen.right() - right_w, body_top),
                    Pos2::new(screen.right(), body_bottom),
                );
                let center_rect = Rect::from_min_max(
                    Pos2::new(left_rect.right(), body_top),
                    Pos2::new(right_rect.left(), body_bottom),
                );

                self.draw_top_bar(root, top_rect, ctx, &snapshot);
                if !is_seq_capture {
                    self.draw_status_bar(root, status_rect, ctx, &snapshot);
                }
                self.draw_left_panel(root, left_rect, ctx, &snapshot);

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
                self.draw_inspector_panel(&mut right_ui, ctx);

                let mut center_ui = root.new_child(
                    egui::UiBuilder::new()
                        .max_rect(center_rect)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                center_ui.set_clip_rect(center_rect);
                self.draw_center_workspace(&mut center_ui, ctx);
            });

        self.draw_modals(ctx);
        self.draw_toast(ctx);
        self.draw_screen_overlays(ctx);

        // 动画状态在全部 UI 画完之后统一按模拟时间清理，杜绝右栏先画先清导致卷帘跳没。
        let now = self.now_seconds(ctx);
        if self
            .explain_anim
            .as_ref()
            .is_some_and(|a| now - a.started_at >= EXPLAIN_ANIM_SEC)
        {
            self.explain_anim = None;
        }
        if self
            .highlight_note
            .as_ref()
            .is_some_and(|(_, at)| now - *at >= EXPLAIN_ANIM_SEC)
        {
            self.highlight_note = None;
        }
        self.card_spotlight
            .retain(|(_, at)| now - *at < EXPLAIN_ANIM_SEC);

        #[cfg(feature = "demo-harness")]
        if self.play.is_some() {
            let mut play = self.play.take().expect("play checked above");
            let ui_state = self.debug_ui_state(ctx);
            play.process_update(ctx, ui_state);
            self.play = Some(play);
        }

        #[cfg(feature = "demo-harness")]
        if self.capture.is_some() {
            let mut cap = self.capture.take().expect("capture checked above");
            cap.after_ui_rendered(ctx);
            self.capture = Some(cap);
        }
    }

    #[cfg(feature = "demo-harness")]
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if let Some(play) = self.play.as_mut() {
            play.raw_input_hook(ctx, raw_input);
        } else if let Some(cap) = self.capture.as_mut() {
            cap.inject_hero_input(ctx, raw_input);
        }
    }
}
