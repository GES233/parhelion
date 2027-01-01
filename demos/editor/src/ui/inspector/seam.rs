use std::collections::BTreeMap;

use parhelion::seam::SeamIssue;
use parhelion_app::GenerationGraphRef;

use super::*;
use crate::adapter::{
    BoundaryBindingIssue, SeamChannelDelivery, check_track_boundary_binding, project_seam_delivery,
};
use crate::app::controller::graphs::resolve_seam_spec_in;
use crate::app::seam_form::seam_issue_zh;

fn graph_ref_text(reference: Option<GenerationGraphRef>) -> String {
    reference
        .map(|r| format!("#{} rev{}", r.graph_id, r.revision))
        .unwrap_or_else(|| "未绑定（默认/无）".to_owned())
}

fn delivery_style(status: &SeamChannelDelivery) -> (&'static str, Color32) {
    match status {
        SeamChannelDelivery::Delivered => ("已送入图节点", GOOD_GREEN),
        SeamChannelDelivery::NoDeliveryTarget => ("图槽未配置交付 · 手调保留", SAND),
        SeamChannelDelivery::Incompatible => ("接缝失配 · 未送入", CORAL),
    }
}

fn draft_issue_label_zh(issue: &BoundaryBindingIssue) -> String {
    match issue {
        BoundaryBindingIssue::Contract(c) => seam_issue_zh(c),
        other => crate::adapter::boundary_binding_issue_zh(other),
    }
}

fn draw_seam_button(
    editor: &mut Editor,
    ui: &mut egui::Ui,
    text: &str,
    enabled: bool,
    accent: bool,
    key: &str,
) -> bool {
    let resp = button_styled(ui, text, false, enabled, accent);
    editor.ui_hit_rects.insert(key.to_owned(), resp.rect);
    enabled && resp.clicked()
}

impl Editor {
    pub(super) fn draw_seam_content(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context) {
        self.ensure_seam_form();

        let preview_mode = self.preview_node.is_some();
        let current_pin = self.controller.session.history_pin();
        let draft = self.panels.seam.clone();
        let stale = draft.user_edited && draft.opened_pin != current_pin;
        let viewed = self.display_snapshot();
        let track = viewed.track(&self.editing.track).cloned();
        let committed_seam = track.as_ref().and_then(|t| t.seam.clone());
        let track_graph_ref = track.as_ref().and_then(|t| t.generation_graph);
        let graph_instance = track
            .as_ref()
            .and_then(|t| self.controller.graph_for(t).ok().flatten());
        let graph_seam_spec = graph_instance.as_ref().and_then(|g| g.spec().seam.clone());
        let graph_seam_text = graph_seam_spec
            .as_ref()
            .map(|s| format!("{}@v{}", s.id, s.version))
            .unwrap_or_else(|| "图未声明 seam".to_owned());

        let issues: Vec<SeamIssue> = match (&committed_seam, &graph_seam_spec) {
            (Some(ts), Some(spec)) => parhelion::seam::check_compatibility(ts, &spec.to_kernel()),
            _ => Vec::new(),
        };
        let check = self.view_check_report();
        let delivery_map: BTreeMap<String, SeamChannelDelivery> =
            match (&committed_seam, &graph_seam_spec) {
                (Some(ts), Some(spec)) => project_seam_delivery(ts, spec, &check).channels,
                _ => BTreeMap::new(),
            };
        let has_committed_seam = committed_seam.is_some();

        let target_spec = resolve_seam_spec_in(
            &self.controller.track_graphs,
            &draft.track_id,
            draft.target_graph,
        );
        let draft_binding_issues = check_track_boundary_binding(&draft.seam, target_spec);
        let target_label = match (&draft.target_graph, &target_spec) {
            (None, Some(spec)) => {
                format!("未绑定默认（解析 rev0：{}@v{}）", spec.id, spec.version)
            }
            (None, None) => "未绑定默认（无图 seam）".to_owned(),
            (Some(r), Some(spec)) => format!(
                "#{} rev{} · {}@v{}",
                r.graph_id, r.revision, spec.id, spec.version
            ),
            (Some(r), None) => format!("#{} rev{} · 无seam", r.graph_id, r.revision),
        };

        let mut channel_rows: Vec<(String, String)> = Vec::new();
        for decl in &draft.seam.channels {
            let target = draft
                .seam
                .routes
                .iter()
                .find(|(ch, _)| ch == &decl.id)
                .map(|(_, t)| t.clone())
                .unwrap_or_else(|| "未接线".to_owned());
            channel_rows.push((decl.id.clone(), target));
        }

        well_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if draw_seam_button(
                    self,
                    ui,
                    "装载接缝演示",
                    !preview_mode,
                    false,
                    "seam_load_demo",
                ) {
                    let _ = self.load_seam_demo();
                }
                ui.add_space(6.0);
                ui.add(
                    egui::Label::new(rich(
                        "临时演示入口 · 后续并入图模板/声库正式入口",
                        10.5,
                        TEXT_MUTED,
                    ))
                    .wrap(),
                );
            });
        });
        ui.add_space(6.0);

        if preview_mode {
            well_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(rich_semi("历史预览中 · 只读", 13.0, SKY));
                ui.label(rich(
                    "接缝页签仅展示当前查看版本状态，所有表单编辑与提交按钮已禁用。",
                    11.5,
                    TEXT_SECONDARY,
                ));
            });
            ui.add_space(6.0);
        }

        if stale {
            well_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(rich_semi("历史已变化 · 表单草稿已保留", 12.5, CORAL));
                ui.label(rich(
                    "期间发生了外部编辑或撤销；直接提交会被陈旧保护拒绝（0 条边）。",
                    11.0,
                    TEXT_SECONDARY,
                ));
                ui.add_space(4.0);
                if draw_seam_button(
                    self,
                    ui,
                    "从当前重载草稿",
                    !preview_mode,
                    false,
                    "seam_form_reset",
                ) {
                    self.reload_seam_form();
                }
            });
            ui.add_space(6.0);
        }

        // 提交动作放在最上方靠前位置，便于用户与自动化命中。
        well_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if draw_seam_button(self, ui, "原子绑定", !preview_mode, true, "seam_apply_bind")
                {
                    let _ = self.submit_seam_form_bind();
                }
                ui.add_space(4.0);
                if draw_seam_button(
                    self,
                    ui,
                    "仅换图",
                    !preview_mode,
                    false,
                    "seam_switch_graph",
                ) {
                    let _ = self.submit_seam_form_explore_switch();
                }
                ui.add_space(4.0);
                if draw_seam_button(
                    self,
                    ui,
                    "解绑接缝",
                    !preview_mode && has_committed_seam,
                    false,
                    "seam_unbind",
                ) {
                    let _ = self.submit_seam_form_unbind();
                }
            });
        });
        ui.add_space(6.0);

        well_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(rich_semi("接缝表单 · 本地草稿", 13.0, TEXT_PRIMARY));
            ui.add_space(4.0);
            if draw_seam_button(
                self,
                ui,
                &format!("目标图: {target_label}"),
                !preview_mode,
                false,
                "seam_target_graph_cycle",
            ) {
                self.cycle_seam_form_target_graph();
            }
            ui.add_space(3.0);
            if draw_seam_button(
                self,
                ui,
                "按目标图生成接线草稿",
                !preview_mode,
                false,
                "seam_form_from_target",
            ) {
                self.seam_form_reset_to_target();
            }
            ui.add_space(4.0);
            ui.label(rich(
                format!(
                    "草稿 schema: {}@v{}",
                    draft.seam.schema_id, draft.seam.schema_version
                ),
                11.0,
                TEXT_SECONDARY,
            ));
            if draft.user_edited {
                ui.label(rich(
                    "本地草稿未提交 · 点原子绑定落一条边",
                    11.0,
                    HUMAN_GOLD,
                ));
            }
            if draft_binding_issues.is_empty() {
                ui.add(
                    egui::Label::new(rich(
                        "草稿原子绑定预检：通过（与提交同一校验）",
                        10.5,
                        GOOD_GREEN,
                    ))
                    .wrap(),
                );
            } else {
                ui.add(
                    egui::Label::new(rich(
                        format!(
                            "草稿原子绑定预检未通过（{} 项）",
                            draft_binding_issues.len()
                        ),
                        10.5,
                        CORAL,
                    ))
                    .wrap(),
                );
                for issue in draft_binding_issues.iter().take(2) {
                    ui.add(egui::Label::new(rich(draft_issue_label_zh(issue), 10.0, CORAL)).wrap());
                }
            }
            ui.add_space(4.0);
            if channel_rows.is_empty() {
                ui.label(rich("草稿暂无渠道接线行", 11.5, TEXT_MUTED));
            }
            for (channel, target) in channel_rows {
                let text = format!("{channel} → {target}（点击循环槽位）");
                if draw_seam_button(
                    self,
                    ui,
                    &text,
                    !preview_mode,
                    false,
                    &format!("seam_route_cycle:{channel}"),
                ) {
                    self.cycle_seam_form_route(&channel);
                }
                ui.add_space(2.0);
            }
        });
        ui.add_space(6.0);

        well_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(rich_semi("已提交状态与图交付", 13.0, TEXT_PRIMARY));
            ui.add_space(4.0);
            ui.label(rich(
                format!(
                    "已提交图引用：{} · 草稿目标图：{}",
                    graph_ref_text(track_graph_ref),
                    graph_ref_text(draft.target_graph)
                ),
                11.0,
                TEXT_MUTED,
            ));
            match &committed_seam {
                Some(ts) => {
                    ui.label(rich_semi(
                        format!("已提交接缝：{}@v{}", ts.schema_id, ts.schema_version),
                        12.0,
                        SKY,
                    ));
                    ui.label(rich(
                        format!("当前图接缝契约：{graph_seam_text}"),
                        11.5,
                        TEXT_SECONDARY,
                    ));
                    ui.add_space(3.0);
                    if graph_seam_spec.is_none() {
                        ui.label(rich("图未声明 seam · 手调未送入图", 11.5, CORAL));
                    } else if issues.is_empty() {
                        ui.label(rich(
                            "check_compatibility：兼容（0 项问题）",
                            11.5,
                            GOOD_GREEN,
                        ));
                    } else {
                        ui.label(rich(
                            format!("check_compatibility：{} 项问题", issues.len()),
                            11.5,
                            CORAL,
                        ));
                        for issue in issues.iter().take(5) {
                            ui.add(
                                egui::Label::new(rich(seam_issue_zh(issue), 11.0, CORAL)).wrap(),
                            );
                        }
                    }
                    ui.add_space(4.0);
                    for decl in &ts.channels {
                        let target = ts
                            .routes
                            .iter()
                            .find(|(ch, _)| ch == &decl.id)
                            .map(|(_, t)| t.as_str())
                            .unwrap_or("未接线");
                        let (label, color) = delivery_map
                            .get(&decl.id)
                            .map(delivery_style)
                            .unwrap_or(("接缝失配 · 未送入", CORAL));
                        ui.add(
                            egui::Label::new(rich(
                                format!("{} → {} · {label}", decl.id, target),
                                11.5,
                                color,
                            ))
                            .wrap(),
                        );
                    }
                }
                None => {
                    ui.label(rich("未绑定接缝", 12.0, TEXT_SECONDARY));
                    ui.label(rich("未绑定接缝 · 走默认内置手调链路", 11.5, GOOD_GREEN));
                }
            }
            ui.add_space(4.0);
            ui.add(
                egui::Label::new(rich(
                    "Effective 只代表手调底料检查通过；是否送入图节点由槽位 delivery 决定。",
                    10.5,
                    TEXT_MUTED,
                ))
                .wrap(),
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(editor: &mut Editor, ctx: &egui::Context, events: Vec<egui::Event>) {
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1600.0, 1000.0))),
                events,
                ..Default::default()
            },
            |ctx| {
                editor.ui_hit_rects.clear();
                egui::SidePanel::right("seam_test_panel")
                    .exact_width(340.0)
                    .show(ctx, |ui| {
                        editor.draw_inspector_panel(ui, ctx);
                    });
            },
        );
    }

    fn click_key(editor: &mut Editor, ctx: &egui::Context, key: &str) {
        frame(editor, ctx, vec![]);
        let pos = editor
            .ui_hit_rects
            .get(key)
            .unwrap_or_else(|| panic!("缺少 hit rect key {key}"))
            .center();
        for pressed in [true, false] {
            frame(
                editor,
                ctx,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        frame(editor, ctx, vec![]);
    }

    #[test]
    fn inspector_seam_tab_pointer_draft_bind_failure_keep_and_preview_readonly() {
        let ctx = egui::Context::default();
        crate::theme::configure(&ctx);
        let mut f = crate::app::seam_form::test_seam_editor_fixture();
        let editor = &mut f.editor;
        editor.refresh_caches();

        editor.panels.inspector_tab = InspectorTab::Props;
        frame(editor, &ctx, vec![]);
        let r_props = editor.ui_hit_rects["inspector_tab_props"];
        let r_receipt = editor.ui_hit_rects["inspector_tab_receipt"];
        let r_seam = editor.ui_hit_rects["inspector_tab_seam"];
        assert!(r_props.right() <= r_receipt.left() + 0.01);
        assert!(r_receipt.right() <= r_seam.left() + 0.01);
        assert!(r_props.top() == r_seam.top() && r_props.height() == r_seam.height());
        let tab_span = r_seam.right() - r_props.left();
        assert!(
            (tab_span - 324.0).abs() < 2.0,
            "三页签覆盖整栏头部宽度：{tab_span}"
        );

        click_key(editor, &ctx, "inspector_tab_seam");
        assert_eq!(editor.panels.inspector_tab, InspectorTab::Seam);
        for key in [
            "seam_apply_bind",
            "seam_switch_graph",
            "seam_unbind",
            "seam_target_graph_cycle",
            "seam_form_from_target",
            "seam_route_cycle:pitch_offset",
            "seam_route_cycle:pitch",
            "seam_route_cycle:duration",
        ] {
            assert!(editor.ui_hit_rects.contains_key(key), "缺少 {key}");
        }

        let pin0 = editor.controller.session.history_pin();
        let nodes0 = editor.controller.session.history_nodes().len();

        // 1. 点击槽位循环：只改本地草稿，不改已提交 seam 与 History
        click_key(editor, &ctx, "seam_route_cycle:duration");
        assert_eq!(
            editor
                .panels
                .seam
                .seam
                .routes
                .iter()
                .find(|(c, _)| c == "duration")
                .map(|(_, t)| t.as_str()),
            Some("duration_alt_in")
        );
        assert_eq!(editor.controller.session.history_pin(), pin0);
        assert_eq!(editor.controller.session.history_nodes().len(), nodes0);
        assert_eq!(
            editor
                .controller
                .session
                .snapshot()
                .track("lead")
                .unwrap()
                .seam
                .as_ref(),
            Some(&f.seam0)
        );

        // 2. 点击原子绑定：成功落 1 条边，已提交 routes 更新
        click_key(editor, &ctx, "seam_apply_bind");
        assert_eq!(editor.controller.session.history_nodes().len(), nodes0 + 1);
        assert_ne!(editor.controller.session.history_pin(), pin0);
        let committed = editor
            .controller
            .session
            .snapshot()
            .track("lead")
            .unwrap()
            .seam
            .clone()
            .unwrap();
        assert_eq!(
            committed
                .routes
                .iter()
                .find(|(c, _)| c == "duration")
                .map(|(_, t)| t.as_str()),
            Some("duration_alt_in")
        );
        assert!(!editor.panels.seam.user_edited);

        // 3. 再选错槽接到 pitch_offset_in：点击绑定失败，0 边且草稿不丢
        for _ in 0..12 {
            let target = editor
                .panels
                .seam
                .seam
                .routes
                .iter()
                .find(|(c, _)| c == "duration")
                .map(|(_, t)| t.as_str());
            if target == Some("pitch_offset_in") {
                break;
            }
            click_key(editor, &ctx, "seam_route_cycle:duration");
        }
        assert_eq!(
            editor
                .panels
                .seam
                .seam
                .routes
                .iter()
                .find(|(c, _)| c == "duration")
                .map(|(_, t)| t.as_str()),
            Some("pitch_offset_in")
        );
        let pin_before_bad = editor.controller.session.history_pin();
        let nodes_before_bad = editor.controller.session.history_nodes().len();
        click_key(editor, &ctx, "seam_apply_bind");
        assert_eq!(editor.controller.session.history_pin(), pin_before_bad);
        assert_eq!(
            editor.controller.session.history_nodes().len(),
            nodes_before_bad
        );
        assert_eq!(
            editor
                .panels
                .seam
                .seam
                .routes
                .iter()
                .find(|(c, _)| c == "duration")
                .map(|(_, t)| t.as_str()),
            Some("pitch_offset_in")
        );

        // 4. 预览只读：点击禁用按钮不修改草稿也不落边
        editor.preview_node = Some((pin_before_bad, editor.controller.session.snapshot()));
        frame(editor, &ctx, vec![]);
        let draft_before_preview = editor.panels.seam.seam.clone();
        click_key(editor, &ctx, "seam_apply_bind");
        click_key(editor, &ctx, "seam_switch_graph");
        click_key(editor, &ctx, "seam_route_cycle:duration");
        assert_eq!(editor.controller.session.history_pin(), pin_before_bad);
        assert_eq!(
            editor.controller.session.history_nodes().len(),
            nodes_before_bad
        );
        assert_eq!(editor.panels.seam.seam, draft_before_preview);
    }

    #[test]
    fn seam_demo_button_visible_at_1440x960_clickable_and_disabled_in_preview() {
        let ctx = egui::Context::default();
        crate::theme::configure(&ctx);
        let mut editor = Editor::with_audio_mode(true);
        editor.panels.inspector_tab = InspectorTab::Seam;

        let sized_frame = |editor: &mut Editor, ctx: &egui::Context, events: Vec<egui::Event>| {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1440.0, 960.0))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    editor.ui_hit_rects.clear();
                    egui::SidePanel::right("seam_demo_test_panel")
                        .exact_width(340.0)
                        .show(ctx, |ui| {
                            editor.draw_inspector_panel(ui, ctx);
                        });
                },
            );
        };

        sized_frame(&mut editor, &ctx, vec![]);
        let r = editor
            .ui_hit_rects
            .get("seam_load_demo")
            .copied()
            .expect("seam_load_demo hit rect 已注册");
        assert!(r.min.x >= 0.0 && r.min.y >= 0.0);
        assert!(r.max.x <= 1440.0 && r.max.y <= 960.0);
        assert!(r.width() > 40.0 && r.height() > 15.0);

        let click_sized = |editor: &mut Editor, ctx: &egui::Context| {
            let pos = r.center();
            for pressed in [true, false] {
                sized_frame(
                    editor,
                    ctx,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                );
            }
            sized_frame(editor, ctx, vec![]);
        };
        click_sized(&mut editor, &ctx);
        assert_eq!(editor.panels.inspector_tab, InspectorTab::Seam);
        assert_eq!(editor.editing.track, "seam_demo");
        assert!(
            editor
                .controller
                .session
                .snapshot()
                .track(&editor.editing.track)
                .unwrap()
                .seam
                .is_some()
        );
        assert!(
            editor
                .controller
                .session
                .inspect_pins(&editor.editing.track, &editor.pin_host())
                .unwrap()
                .track_passed
        );

        let pin_before = editor.controller.session.history_pin();
        let nodes_before = editor.controller.session.history_nodes().len();
        editor.preview_node = Some((pin_before, editor.controller.session.snapshot()));
        sized_frame(&mut editor, &ctx, vec![]);
        assert!(editor.ui_hit_rects.contains_key("seam_load_demo"));
        let rp = editor.ui_hit_rects["seam_load_demo"].center();
        for pressed in [true, false] {
            sized_frame(
                &mut editor,
                &ctx,
                vec![
                    egui::Event::PointerMoved(rp),
                    egui::Event::PointerButton {
                        pos: rp,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        sized_frame(&mut editor, &ctx, vec![]);
        assert_eq!(editor.controller.session.history_pin(), pin_before);
        assert_eq!(
            editor.controller.session.history_nodes().len(),
            nodes_before
        );
        assert!(r.max.y <= 960.0);
    }

    #[test]
    fn seam_debug_ui_state_and_model_fields_roundtrip_readonly_projection() {
        let ctx = egui::Context::default();
        crate::theme::configure(&ctx);
        let mut f = crate::app::seam_form::test_seam_editor_fixture();
        let editor = &mut f.editor;
        editor.panels.inspector_tab = InspectorTab::Seam;
        editor.refresh_caches();
        frame(editor, &ctx, vec![]);

        let doc = editor.debug_ui_state(&ctx);
        let s = &doc["seam"];
        assert_eq!(s["track_id"], "lead");
        assert_eq!(s["committed"]["schema_id"], "chimera.main.seam");
        assert_eq!(s["graph_seam"]["version"], 1);
        assert_eq!(s["compatibility_issue_count"], 0);
        assert_eq!(s["delivery"]["duration"], "Delivered");
        assert_eq!(s["delivery"]["pitch_offset"], "Delivered");
        assert_eq!(s["draft"]["user_edited"], false);
        assert_eq!(s["draft"]["stale"], false);
        assert_eq!(s["form_buttons_visible"], true);
        assert!(
            s["committed"]["routes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|pair| pair[0] == "duration" && pair[1] == "duration_in")
        );

        let track0 = &doc["model"]["tracks"][0];
        assert_eq!(track0["generation_graph"][0], 4321);
        assert_eq!(track0["generation_graph"][1], 0);
        assert_eq!(track0["seam"], true);
        let pins = track0["pins"].as_array().unwrap();
        assert!(!pins.is_empty());
        assert!(
            pins.iter()
                .all(|p| p["channel"].is_string() && p["status"].is_string())
        );
        assert!(
            pins.iter()
                .any(|p| p["channel"] == "pitch_offset" && p["status"] == "Effective")
        );

        editor.cycle_seam_form_route("duration");
        frame(editor, &ctx, vec![]);
        let doc2 = editor.debug_ui_state(&ctx);
        assert_eq!(doc2["seam"]["draft"]["user_edited"], true);
        assert_eq!(
            doc2["seam"]["committed"], s["committed"],
            "草稿未提交不影响 committed 回读"
        );
    }
}
