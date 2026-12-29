use super::*;

impl Editor {
    pub fn load_scene(&mut self, scene: DemoScene, ctx: &egui::Context) {
        self.playback.player.clear_project();
        self.files.generated = project::generated::GeneratedArchive::default();
        self.files.generated_dirty = false;
        let host = self.pin_host();
        self.controller.session = scene_session(scene, &host);
        self.controller.track_graphs.clear();
        self.scene = scene;
        self.editing.track = "lead".to_owned();
        self.preview_node = None;
        self.editing.pending_gesture = None;
        self.receipt.conflict_reference = None;
        self.receipt.member_labels_before.clear();
        self.guide.card_spotlight.clear();
        self.guide.hud = OverlayHud::default();
        self.drags.note_drag = None;
        self.drags.param_drag = None;
        self.drags.curve_stroke = None;
        self.editing.inline_lyric = None;
        self.receipt.last_repatch_done = None;
        self.receipt.last_degraded_run = None;
        self.receipt.explain_anim = None;
        self.receipt.receipt_unchecked.clear();
        self.displayed_pin = self.controller.session.history_pin();
        self.files.saved_history_pin = Some(self.displayed_pin);
        self.view.view_start_tick = 0.0;
        self.playback.cursor_tick = 0;
        self.view.auto_fit_view = true;
        self.view.top_pitch = 74;
        self.view.top_pitch_frac = 0.0;
        self.cache.score_cache_key = None;
        self.cache.curve_cache_key = None;
        self.cache.receipt_key = None;
        self.panels.tool = ToolMode::Select;
        self.panels.inspector_tab = InspectorTab::Props;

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

    pub fn follow_slice_move(&mut self, ctx: &egui::Context) {
        if self.editing.track != "lead" {
            self.editing.track = "lead".to_owned();
        }
        if !self.editing.selected.iter().any(|id| id == "n_yun") {
            self.select_single("n_yun");
        }
        // 「云」后面是空白尾奏，+1 拍不撞邻音；弯音 pin 绑在音符身份上应原样跟随。
        self.nudge_selected(480, 0, ctx);
    }

    pub fn follow_slice_change_lyric(&mut self, ctx: &egui::Context) {
        if self.editing.track != "lead" {
            self.editing.track = "lead".to_owned();
        }
        let target = if self
            .controller
            .session
            .snapshot()
            .note("lead", "n_chuang")
            .is_some()
        {
            "n_chuang"
        } else {
            "n_bian"
        };
        let snapshot = self.controller.session.snapshot();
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
        let result =
            self.controller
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
        self.panels.bottom_lane = BottomLane::Duration;
        self.editing.draft = self.make_draft("lead", target);
    }

    pub fn split_merge_scene_action(&mut self, step: u32, ctx: &egui::Context) {
        self.editing.track = "lead".to_owned();
        match step {
            1 => {
                self.select_single("n_chuang");
                self.split_selected_midpoint(ctx);
            }
            2 => {
                // 统一 fixture：两笔手调都挂在右半延续音符上（左半弯音+时长演示与画廊/导览同源）。
                let snap = self.controller.session.snapshot();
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
                let result = self.controller.session.upsert_pins(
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
                self.panels.inspector_tab = InspectorTab::Receipt;
            }
            _ => {}
        }
    }

    pub(super) fn find_right_chuang_id(&self) -> String {
        let snap = self.controller.session.snapshot();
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
        self.editing.track = "lead".to_owned();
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

pub(super) fn scene_session(scene: DemoScene, host: &PinHost<'_>) -> SvsSession {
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
