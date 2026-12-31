use super::*;

mod blocks;
mod draw;
mod interact;

struct LaneBlock {
    note_id: String,
    index: usize,
    role: SegmentRole,
    ipa_text: String,
    py_text: String,
    s_tick: f64,
    e_tick: f64,
    note_start_tick: i64,
    min_dur_tick: i64,
    max_dur_tick: i64,
    in_pre_row: bool,
    pinned_eff: bool,
    pin_pending: bool,
    is_inapplicable: bool,
    pin_dur_tick: Option<i64>,
}

impl Editor {
    pub fn duration_row_layout(body: Rect) -> (Rect, Rect, Rect) {
        let lyric = Rect::from_min_max(
            Pos2::new(body.left(), body.top() + 1.0),
            Pos2::new(body.right(), body.top() + 21.0),
        );
        // 前发声行分上下两带：上方横条（中心 body.top()+33，条高 11px），下方独立标签带（中心 body.top()+50.5）。
        let pre = Rect::from_min_max(
            Pos2::new(body.left(), body.top() + 23.0),
            Pos2::new(body.right(), body.top() + 60.0),
        );
        let main_blocks = Rect::from_min_max(
            Pos2::new(body.left(), body.top() + 64.0),
            Pos2::new(body.right(), body.bottom() - 32.0),
        );
        (lyric, pre, main_blocks)
    }

    pub(super) fn draw_duration_lane(
        &mut self,
        ui: &mut egui::Ui,
        body: Rect,
        geom: &TimelineGeom,
        ctx: &egui::Context,
        notes: &[NoteView],
        check: &parhelion_app::PinCheckReport,
    ) {
        self.ui_hit_rects
            .insert("duration_lane_body".to_owned(), body);
        let painter = ui.painter().clone();
        let dp = painter.with_clip_rect(Rect::from_min_max(
            Pos2::new(geom.left, body.top()),
            Pos2::new(geom.right, body.bottom()),
        ));
        let (lyric_row, pre_row, main_row) = Self::duration_row_layout(body);

        let gutter = Rect::from_min_max(
            Pos2::new(body.left(), body.top()),
            Pos2::new(geom.left, body.bottom()),
        );
        painter.rect_filled(gutter, 0.0, WELL_BG);
        for (lbl, cy) in [
            ("歌词", lyric_row.center().y),
            ("前发声", body.top() + 33.0),
            ("音素", main_row.center().y),
        ] {
            painter.text(
                Pos2::new(geom.left - 6.0, cy),
                Align2::RIGHT_CENTER,
                lbl,
                sans_font(10.0),
                if lbl == "前发声" { SKY } else { TEXT_MUTED },
            );
        }

        crate::roll::draw_beat_grid_lines(&dp, body, geom);

        let (blocks, note_beat_xs) = self.build_duration_blocks(notes, check, geom);
        self.draw_duration_lyric_rows(&dp, notes, check, geom, lyric_row);

        let mut boundary_hits: Vec<BoundaryHit> = Vec::new();
        let tick_ms = 60_000.0 / (self.project_bpm() * 480.0);
        let ipa_mode = self.panels.phoneme_ipa_mode;

        self.draw_duration_beat_ticks(&dp, &note_beat_xs, pre_row, main_row);
        let pre_vis = self.draw_duration_pre_bars(&dp, body, geom, &blocks, &mut boundary_hits);
        self.draw_duration_pre_labels(&dp, body, geom, &blocks, &pre_vis, tick_ms, ipa_mode);

        let mut all_callouts: Vec<(f32, String, Color32)> = Vec::new();
        self.draw_duration_main_blocks(
            &dp,
            geom,
            main_row,
            &blocks,
            tick_ms,
            ipa_mode,
            &mut boundary_hits,
            &mut all_callouts,
        );
        Self::draw_duration_callouts(&dp, geom, main_row, &mut all_callouts);

        self.handle_duration_drag(ui, body, geom, notes, &boundary_hits, ctx);
    }
}
