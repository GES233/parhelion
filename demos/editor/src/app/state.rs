use crate::app::curve_channels::ScalarCurveMeta;
use crate::*;
use parhelion::temporal::coord::Coord;

pub(crate) struct TrackDialog {
    pub(crate) pin: HistoryPin,
    pub(crate) id: String,
    pub(crate) original: String,
    pub(crate) name: String,
    pub(crate) note_count: usize,
    pub(crate) can_delete: bool,
    pub(crate) deleting: bool,
    pub(crate) focus: bool,
}

pub(crate) struct EditingState {
    pub track_dialog: Option<TrackDialog>,
    pub track: String,
    pub selected: Vec<String>,
    pub draft: Option<NoteDraft>,
    pub draft_error: Option<String>,
    pub inline_lyric: Option<InlineLyric>,
    pub ime_composing: bool,
    pub pending_gesture: Option<PendingGesture>,
}

impl EditingState {
    pub(crate) fn new() -> Self {
        Self {
            track: "lead".to_owned(),
            track_dialog: None,
            selected: Vec::new(),
            draft: None,
            draft_error: None,
            inline_lyric: None,
            ime_composing: false,
            pending_gesture: None,
        }
    }
}

pub(crate) struct Viewport {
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
    pub auto_fit_view: bool,
}

impl Viewport {
    pub(crate) fn new() -> Self {
        Self {
            snap: 120,
            view_start_tick: 0.0,
            px_per_beat: PX_PER_BEAT_DEFAULT,
            top_pitch: 74,
            top_pitch_frac: 0.0,
            lane_height: 168.0,
            show_base_curve: true,
            show_final_curve: true,
            show_other_tracks: true,
            auto_fit_view: true,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ScalarCurveDrag {
    pub track_id: String,
    pub channel: String,
    pub note_id: String,
    /// 工作副本点列：`(字内偏移 tick, 精确 Coord 值)`，仅松手时提交一次。
    pub points: Vec<(i64, Coord)>,
    pub dragging_index: Option<usize>,
    pub expected: HistoryPin,
}

pub(crate) struct DragState {
    pub last_roll_click: Option<(Pos2, f64, Option<String>)>,
    pub last_lane_click: Option<(Pos2, f64)>,
    pub note_drag: Option<NoteDragState>,
    pub param_drag: Option<ParamPointDrag>,
    pub scalar_curve_drag: Option<ScalarCurveDrag>,
    pub curve_stroke: Option<CurveStroke>,
    pub pan_drag: Option<(Pos2, f64, i64)>,
    pub marquee: Option<MarqueeState>,
    pub duration_boundary_drag: Option<DurationBoundaryDrag>,
}

impl DragState {
    pub(crate) fn new() -> Self {
        Self {
            last_roll_click: None,
            last_lane_click: None,
            note_drag: None,
            param_drag: None,
            scalar_curve_drag: None,
            curve_stroke: None,
            pan_drag: None,
            marquee: None,
            duration_boundary_drag: None,
        }
    }
}

pub(crate) struct ProjectFiles {
    pub generated: project::generated::GeneratedArchive,
    pub generated_dirty: bool,
    pub saved_history_pin: Option<HistoryPin>,
    pub midi_preview: Option<midi::ImportedMidi>,
    pub project_path: String,
    pub wav_path: String,
    pub file_modal: Option<FileModalMode>,
    pub file_path_input: String,
    pub saved_flash_at: Option<f64>,
}

impl ProjectFiles {
    pub(crate) fn new(initial_pin: HistoryPin) -> Self {
        Self {
            generated: project::generated::GeneratedArchive::default(),
            generated_dirty: false,
            saved_history_pin: Some(initial_pin),
            midi_preview: None,
            project_path: DEFAULT_PROJECT_PATH.to_owned(),
            wav_path: DEFAULT_WAV_PATH.to_owned(),
            file_modal: None,
            file_path_input: DEFAULT_PROJECT_PATH.to_owned(),
            saved_flash_at: None,
        }
    }
}

pub(crate) struct Playback {
    pub player: AudioPlayer,
    pub voice_body: VoiceBody,
    pub pitch_engine: PitchEngineKind,
    pub preview_rate: f32,
    pub cursor_tick: u64,
    pub was_playing: bool,
    /// 试听独奏集合：非空时只合成这些轨道；属于宿主试听状态，不写入工程或 History。
    pub solo_tracks: BTreeSet<String>,
    /// 正在拖动或编辑的全局 BPM 临时值，松手或确认时才写入一次 History。
    pub bpm_draft: Option<f64>,
    /// 当前/最近一次试听渲染任务使用的分段速度映射（含试听倍率），用于播放游标秒→tick 换算。
    pub audition_tempo: Option<RenderTempoMap>,
}

impl Playback {
    pub(crate) fn new(offline: bool) -> Self {
        Self {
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
            solo_tracks: BTreeSet::new(),
            bpm_draft: None,
            audition_tempo: None,
        }
    }
}

pub(crate) struct ProjectionCache {
    pub history: roll::HistoryTree,
    pub score_cache_key: Option<(HistoryPin, String)>,
    pub check_cache: Option<parhelion_app::PinCheckReport>,
    pub phoneme_cache: HashMap<String, Vec<PhonemeToken>>,
    pub curve_cache_key: Option<(
        HistoryPin,
        String,
        parhelion_app::TimelineSnapshot,
        PitchEngineKind,
        VoiceBody,
    )>,
    pub curves: DisplayCurves,
    pub token_dur_map: HashMap<String, Vec<f64>>,
    pub token_timing_map: HashMap<String, Vec<crate::pipeline::TokenTiming>>,
    pub receipt_key: Option<(HistoryPin, String, Vec<String>)>,
    pub receipt_plan: Option<RepatchPreview>,
    pub preview_check: Option<(
        HistoryPin,
        HistoryPin,
        String,
        parhelion_app::PinCheckReport,
    )>,
}

impl ProjectionCache {
    pub(crate) fn new() -> Self {
        Self {
            history: roll::HistoryTree::default(),
            score_cache_key: None,
            check_cache: None,
            phoneme_cache: HashMap::new(),
            curve_cache_key: None,
            curves: DisplayCurves::default(),
            token_dur_map: HashMap::new(),
            token_timing_map: HashMap::new(),
            receipt_key: None,
            receipt_plan: None,
            preview_check: None,
        }
    }
}

pub(crate) struct Feedback {
    pub status: String,
    pub status_kind: StatusKind,
    pub toast: Option<(String, StatusKind, f64)>,
}

impl Feedback {
    pub(crate) fn new() -> Self {
        Self {
            status: "空工程 · 双击空白插入音符或打开/导入工程".to_owned(),
            status_kind: StatusKind::Info,
            toast: None,
        }
    }
}

pub(crate) struct GuideState {
    pub card_spotlight: Vec<(usize, f64)>,
    #[cfg(feature = "demo-harness")]
    pub guide_panel_visible: bool,
    pub hud: OverlayHud,
    pub sim_time_override: Option<f64>,
    pub virtual_playhead_tick: Option<f64>,
    pub virtual_cursor: Option<(Pos2, bool)>,
    pub capture_caption: Option<String>,
}

impl GuideState {
    pub(crate) fn new() -> Self {
        Self {
            card_spotlight: Vec::new(),
            #[cfg(feature = "demo-harness")]
            guide_panel_visible: true,
            hud: OverlayHud::default(),
            sim_time_override: None,
            virtual_playhead_tick: None,
            virtual_cursor: None,
            capture_caption: None,
        }
    }
}

pub(crate) struct ReceiptState {
    pub receipt_unchecked: BTreeSet<String>,
    pub last_repatch_done: Option<LastRepatchSummary>,
    pub last_degraded_run: Option<LastDegradedRun>,
    pub explain_anim: Option<ExplainAnim>,
    pub highlight_note: Option<(String, f64)>,
    pub member_labels_before: HashMap<u64, (String, Vec<MemberPhonemeLabels>)>,
    pub conflict_reference: Option<ConflictReference>,
}

impl ReceiptState {
    pub(crate) fn new() -> Self {
        Self {
            receipt_unchecked: BTreeSet::new(),
            last_repatch_done: None,
            last_degraded_run: None,
            explain_anim: None,
            highlight_note: None,
            member_labels_before: HashMap::new(),
            conflict_reference: None,
        }
    }
}

pub(crate) struct TimelinePanelDraft {
    pub open: bool,
    pub sig_bar: u64,
    pub sig_num: u64,
    pub sig_den: u64,
    pub tempo_bar: u64,
    pub tempo_tick: u64,
    pub tempo_bpm: f64,
}

impl Default for TimelinePanelDraft {
    fn default() -> Self {
        Self {
            open: false,
            sig_bar: 1,
            sig_num: 4,
            sig_den: 4,
            tempo_bar: 1,
            tempo_tick: 0,
            tempo_bpm: 120.0,
        }
    }
}

pub(crate) struct PanelState {
    pub tool: ToolMode,
    pub bottom_lane: BottomLane,
    pub scalar_curve_metas: Vec<ScalarCurveMeta>,
    pub inspector_tab: InspectorTab,
    pub inspector_scroll_offset: Option<f32>,
    pub developer_mode: bool,
    pub phoneme_ipa_mode: bool,
    pub history_open: bool,
    pub timeline: TimelinePanelDraft,
}

impl PanelState {
    pub(crate) fn show_bottom(&self) -> bool {
        self.history_open || self.bottom_lane != BottomLane::Hidden
    }

    pub(crate) fn new() -> Self {
        Self {
            tool: ToolMode::Select,
            bottom_lane: BottomLane::PitchOffset,
            scalar_curve_metas: Vec::new(),
            inspector_tab: InspectorTab::Props,
            inspector_scroll_offset: None,
            developer_mode: false,
            phoneme_ipa_mode: false,
            history_open: false,
            timeline: TimelinePanelDraft::default(),
        }
    }
}
