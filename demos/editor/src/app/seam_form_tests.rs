use parhelion::seam::TrackSeam;
use parhelion_app::{AppError, PinStatus};

use crate::adapter::SeamDeliveryKind;
use crate::app::seam_form::{default_track_seam_for_spec, seam_issue_zh, test_seam_editor_fixture};

fn route_target(seam: &TrackSeam, channel: &str) -> Option<String> {
    seam.routes
        .iter()
        .find(|(ch, _)| ch == channel)
        .map(|(_, t)| t.clone())
}

fn cycle_until_route(editor: &mut crate::Editor, channel: &str, want: &str) {
    for _ in 0..12 {
        if route_target(&editor.panels.seam.seam, channel).as_deref() == Some(want) {
            return;
        }
        editor.cycle_seam_form_route(channel);
    }
    panic!(
        "未能循环到目标槽 {want}，当前 routes={:?}",
        editor.panels.seam.seam.routes
    );
}

#[test]
fn default_track_seam_prefers_delivery_slot_and_fixed_channel_order() {
    let f = test_seam_editor_fixture();
    let track = f
        .editor
        .controller
        .session
        .snapshot()
        .track("lead")
        .unwrap()
        .clone();
    let mut spec = crate::adapter::GraphBoundarySpec {
        id: "pref-seam".into(),
        version: 4,
        inputs: vec![
            crate::adapter::SeamInputSlotSpec {
                name: "dur_plain_first".into(),
                value_schema: SeamDeliveryKind::DurationOverrides.expected_value_schema(),
                required: false,
                source: None,
                delivery: None,
            },
            crate::adapter::SeamInputSlotSpec {
                name: "pitch_plain_first".into(),
                value_schema: SeamDeliveryKind::PitchOffsets.expected_value_schema(),
                required: false,
                source: None,
                delivery: None,
            },
            crate::adapter::SeamInputSlotSpec {
                name: "dur_deliv_later".into(),
                value_schema: SeamDeliveryKind::DurationOverrides.expected_value_schema(),
                required: false,
                source: None,
                delivery: Some(crate::adapter::SeamDeliverySpec {
                    kind: SeamDeliveryKind::DurationOverrides,
                    node: "duration_predict".into(),
                    port: "raw".into(),
                }),
            },
            crate::adapter::SeamInputSlotSpec {
                name: "pitch_deliv_later".into(),
                value_schema: SeamDeliveryKind::PitchOffsets.expected_value_schema(),
                required: false,
                source: None,
                delivery: Some(crate::adapter::SeamDeliverySpec {
                    kind: SeamDeliveryKind::PitchOffsets,
                    node: "pitch_stage".into(),
                    port: "base".into(),
                }),
            },
        ],
        sources: vec![],
    };
    let built = default_track_seam_for_spec(&track, &spec);
    assert_eq!(built.schema_id, "pref-seam");
    assert_eq!(built.schema_version, 4);
    assert_eq!(
        built
            .channels
            .iter()
            .map(|c| c.id.as_str())
            .collect::<Vec<_>>(),
        vec!["pitch_offset", "duration"],
        "固定渠道顺序且省略无匹配槽的 pitch"
    );
    assert_eq!(
        route_target(&built, "pitch_offset").as_deref(),
        Some("pitch_deliv_later")
    );
    assert_eq!(
        route_target(&built, "duration").as_deref(),
        Some("dur_deliv_later")
    );
    spec.inputs.pop();
    assert_eq!(
        seam_issue_zh(&parhelion::seam::SeamIssue::UnknownTargetSlot("x".into())),
        "目标槽位 x 在图 seam 中不存在"
    );
}

#[test]
fn two_step_explore_switch_then_route_repair_and_undo() {
    let mut f = test_seam_editor_fixture();
    let editor = &mut f.editor;
    editor.ensure_seam_form();
    assert!(editor.panels.seam.initialized && !editor.panels.seam.user_edited);
    assert_eq!(editor.panels.seam.seam, f.seam0);
    assert_eq!(editor.panels.seam.target_graph, Some(f.ref0));

    let nodes0 = editor.controller.session.history_nodes().len();
    editor.cycle_seam_form_target_graph();
    assert_eq!(editor.panels.seam.target_graph, Some(f.ref1));
    assert!(editor.panels.seam.user_edited);
    assert_eq!(
        editor.panels.seam.opened_pin,
        editor.controller.session.history_pin()
    );

    let switch_out = editor.submit_seam_form_explore_switch().unwrap();
    assert!(switch_out.changed);
    assert_eq!(
        editor.controller.session.history_nodes().len(),
        nodes0 + 1,
        "仅换图落 1 条边"
    );
    let snap1 = editor.controller.session.snapshot();
    let tr1 = snap1.track("lead").unwrap();
    assert_eq!(tr1.generation_graph, Some(f.ref1));
    assert_eq!(
        tr1.seam.as_ref(),
        Some(&f.seam0),
        "仅换图不改写已提交 TrackSeam/routes"
    );
    assert_eq!(
        editor.panels.seam.seam, f.seam0,
        "表单 draft.seam routes 保留"
    );
    assert_eq!(editor.panels.seam.opened_pin, switch_out.history_pin);
    assert_eq!(
        editor.panels.seam.opened_pin,
        editor.controller.session.history_pin(),
        "仅换图后草稿游标同步、不进入 stale"
    );
    let check_on_rev1 = editor
        .controller
        .session
        .inspect_pins("lead", &editor.pin_host())
        .unwrap();
    assert!(
        check_on_rev1
            .pins
            .iter()
            .any(|p| p.channel == "duration" && p.status != PinStatus::Effective),
        "rev1 槽名变化后旧 duration 路由上的 pin 非生效"
    );

    cycle_until_route(editor, "duration", "duration_fix_in");
    assert_ne!(
        route_target(&editor.panels.seam.seam, "duration"),
        route_target(tr1.seam.as_ref().unwrap(), "duration")
    );
    let dur_decl = editor
        .panels
        .seam
        .seam
        .channels
        .iter()
        .find(|c| c.id == "duration")
        .unwrap();
    assert_eq!(
        dur_decl.value_schema,
        SeamDeliveryKind::DurationOverrides.expected_value_schema(),
        "循环改槽不改变已有 ChannelDecl.value_schema"
    );

    let bind_out = editor.submit_seam_form_bind().unwrap();
    assert!(bind_out.changed);
    assert_eq!(
        editor.controller.session.history_nodes().len(),
        nodes0 + 2,
        "修线路径原子绑定再落 1 条边"
    );
    let snap2 = editor.controller.session.snapshot();
    let tr2 = snap2.track("lead").unwrap();
    assert_eq!(tr2.generation_graph, Some(f.ref1));
    assert_eq!(
        tr2.seam.as_ref(),
        Some(&editor.panels.seam.seam),
        "已提交 TrackSeam 与表单草稿一致"
    );
    assert_eq!(
        route_target(tr2.seam.as_ref().unwrap(), "duration").as_deref(),
        Some("duration_fix_in")
    );
    assert!(!editor.panels.seam.user_edited);
    let check_fixed = editor
        .controller
        .session
        .inspect_pins("lead", &editor.pin_host())
        .unwrap();
    assert!(
        check_fixed.track_passed
            && check_fixed
                .pins
                .iter()
                .all(|p| p.status == PinStatus::Effective)
    );

    editor
        .controller
        .session
        .undo(editor.controller.session.history_pin())
        .unwrap();
    let after_undo1 = editor
        .controller
        .session
        .snapshot()
        .track("lead")
        .unwrap()
        .clone();
    assert_eq!(after_undo1.generation_graph, Some(f.ref1));
    assert_eq!(after_undo1.seam.as_ref(), Some(&f.seam0));
    editor.ensure_seam_form();
    assert_eq!(
        editor.panels.seam.opened_pin,
        editor.controller.session.history_pin()
    );
    assert!(!editor.panels.seam.user_edited);

    editor
        .controller
        .session
        .undo(editor.controller.session.history_pin())
        .unwrap();
    let after_undo2 = editor
        .controller
        .session
        .snapshot()
        .track("lead")
        .unwrap()
        .clone();
    assert_eq!(after_undo2.generation_graph, Some(f.ref0));
    assert_eq!(after_undo2.seam.as_ref(), Some(&f.seam0));
    assert!(
        editor
            .controller
            .session
            .inspect_pins("lead", &editor.pin_host())
            .unwrap()
            .track_passed
    );
}

#[test]
fn failed_atomic_bind_keeps_draft_routes_and_user_edited() {
    let mut f = test_seam_editor_fixture();
    let editor = &mut f.editor;
    editor.ensure_seam_form();
    let pin0 = editor.controller.session.history_pin();
    let nodes0 = editor.controller.session.history_nodes().len();

    cycle_until_route(editor, "duration", "pitch_offset_in");
    let err = editor.submit_seam_form_bind().unwrap_err();
    assert!(matches!(err, AppError::Rejected(_)));
    assert_eq!(editor.controller.session.history_pin(), pin0);
    assert_eq!(editor.controller.session.history_nodes().len(), nodes0);
    assert_eq!(
        route_target(&editor.panels.seam.seam, "duration").as_deref(),
        Some("pitch_offset_in"),
        "失败不重置选错的路由草稿"
    );
    assert!(editor.panels.seam.user_edited);
    editor.ensure_seam_form();
    assert_eq!(
        route_target(&editor.panels.seam.seam, "duration").as_deref(),
        Some("pitch_offset_in"),
        "ensure 不覆盖 user_edited 草稿"
    );

    cycle_until_route(editor, "duration", "duration_alt_in");
    let ok = editor.submit_seam_form_bind().unwrap();
    assert!(ok.changed);
    assert_eq!(editor.controller.session.history_nodes().len(), nodes0 + 1);
    assert_eq!(
        route_target(
            editor
                .controller
                .session
                .snapshot()
                .track("lead")
                .unwrap()
                .seam
                .as_ref()
                .unwrap(),
            "duration"
        )
        .as_deref(),
        Some("duration_alt_in")
    );
    assert!(!editor.panels.seam.user_edited);
}

#[test]
fn bind_rejects_graph_without_seam_but_explore_switch_allows_it() {
    let mut f = test_seam_editor_fixture();
    let editor = &mut f.editor;
    editor.ensure_seam_form();
    editor.cycle_seam_form_target_graph();
    assert_eq!(editor.panels.seam.target_graph, Some(f.ref1));
    editor.cycle_seam_form_target_graph();
    assert_eq!(editor.panels.seam.target_graph, Some(f.no_seam_ref));
    let nodes0 = editor.controller.session.history_nodes().len();
    let routes_before = editor.panels.seam.seam.routes.clone();

    assert!(
        !editor.seam_form_reset_to_target(),
        "无 seam 目标不重置接线草稿"
    );
    assert_eq!(editor.panels.seam.seam.routes, routes_before);

    assert!(matches!(
        editor.submit_seam_form_bind(),
        Err(AppError::Rejected(_))
    ));
    assert_eq!(editor.controller.session.history_nodes().len(), nodes0);

    let sw = editor.submit_seam_form_explore_switch().unwrap();
    assert!(sw.changed);
    assert_eq!(editor.controller.session.history_nodes().len(), nodes0 + 1);
    let tr = editor
        .controller
        .session
        .snapshot()
        .track("lead")
        .unwrap()
        .clone();
    assert_eq!(tr.generation_graph, Some(f.no_seam_ref));
    assert_eq!(
        tr.seam.as_ref(),
        Some(&f.seam0),
        "探索换图保留已提交 TrackSeam"
    );
}

#[test]
fn stale_user_edited_draft_is_preserved_and_rejected_until_reload() {
    let mut f = test_seam_editor_fixture();
    let editor = &mut f.editor;
    editor.ensure_seam_form();
    cycle_until_route(editor, "duration", "duration_alt_in");
    let edited_draft = editor.panels.seam.clone();

    editor
        .controller
        .session
        .set_tempo_milli_bpm(editor.controller.session.history_pin(), 130_000)
        .unwrap();
    editor.ensure_seam_form();
    assert_eq!(
        editor.panels.seam, edited_draft,
        "user_edited 草稿在 ensure 中绝不覆盖或改 opened_pin"
    );
    let nodes_after_external = editor.controller.session.history_nodes().len();
    assert!(matches!(
        editor.submit_seam_form_bind(),
        Err(AppError::StaleHistory { .. })
    ));
    assert!(matches!(
        editor.submit_seam_form_explore_switch(),
        Err(AppError::StaleHistory { .. })
    ));
    assert_eq!(
        editor.controller.session.history_nodes().len(),
        nodes_after_external,
        "StaleHistory 提交 0 条边"
    );

    editor.reload_seam_form();
    assert_eq!(
        editor.panels.seam.opened_pin,
        editor.controller.session.history_pin()
    );
    assert!(!editor.panels.seam.user_edited);
    assert_eq!(editor.panels.seam.seam, f.seam0);

    editor.cycle_seam_form_route("duration");
    let ok = editor.submit_seam_form_bind().unwrap();
    assert!(ok.changed);
    assert!(!editor.panels.seam.user_edited);
}

#[test]
fn preview_mode_rejects_all_seam_submit_methods_without_edges() {
    let mut f = test_seam_editor_fixture();
    let editor = &mut f.editor;
    editor.ensure_seam_form();
    let pin = editor.controller.session.history_pin();
    let snap = editor.controller.session.snapshot();
    editor.preview_node = Some((pin, snap));
    let nodes_before = editor.controller.session.history_nodes().len();

    assert!(editor.submit_seam_form_bind().is_err());
    assert!(editor.submit_seam_form_explore_switch().is_err());
    assert!(editor.submit_seam_form_unbind().is_err());
    assert!(editor.use_chimera_seam_template().is_err());
    assert_eq!(editor.controller.session.history_pin(), pin);
    assert_eq!(
        editor.controller.session.history_nodes().len(),
        nodes_before
    );

    editor.preview_node = None;
    editor.ensure_seam_form();
    let out = editor.submit_seam_form_unbind().unwrap();
    assert!(out.changed);
    assert!(
        editor
            .controller
            .session
            .snapshot()
            .track("lead")
            .unwrap()
            .seam
            .is_none()
    );
    editor
        .controller
        .session
        .undo(editor.controller.session.history_pin())
        .unwrap();
    assert!(
        editor
            .controller
            .session
            .snapshot()
            .track("lead")
            .unwrap()
            .seam
            .is_some()
    );
}
