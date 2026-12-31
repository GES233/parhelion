//! 纯桌面界面瞬态状态（视口缩放、拖拽手势、导览高亮与虚拟光标）。

use std::collections::HashMap;

use crate::*;

pub(crate) struct UiState {
    pub guide: GuideState,
    pub drags: DragState,
    pub view: Viewport,
    pub hit_rects: HashMap<String, egui::Rect>,
}

impl UiState {
    pub(crate) fn new(offline: bool) -> Self {
        let mut view = Viewport::new();
        if offline {
            view.px_per_beat = 108.0;
            view.lane_height = 190.0;
            view.top_pitch = 78;
            view.top_pitch_frac = 0.0;
        }
        Self {
            guide: GuideState::new(),
            drags: DragState::new(),
            view,
            hit_rects: HashMap::new(),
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
            guide_panel_visible: false,
            hud: OverlayHud::default(),
            sim_time_override: None,
            virtual_playhead_tick: None,
            virtual_cursor: None,
            capture_caption: None,
        }
    }
}
