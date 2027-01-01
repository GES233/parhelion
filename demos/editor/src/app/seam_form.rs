//! 接缝面板本地草稿的纯表单构造与中文文案（零 egui 依赖）。

use parhelion::seam::{ChannelDecl, SeamIssue, TrackSeam};
use parhelion_app::TrackView;

use crate::adapter::{GraphBoundarySpec, SeamDeliveryKind};

pub(crate) fn empty_draft_track_seam() -> TrackSeam {
    TrackSeam {
        schema_id: String::new(),
        schema_version: 0,
        channels: Vec::new(),
        routes: Vec::new(),
    }
}

/// 从目标图 seam 声明构造内置三渠道的默认接线草稿：只纳入存在同 value_schema 槽位的内置渠道，
/// 优先选择 delivery kind 与该渠道匹配的槽，否则取第一个匹配槽。渠道顺序固定为 pitch_offset、pitch、duration。
pub(crate) fn default_track_seam_for_spec(
    _track: &TrackView,
    spec: &GraphBoundarySpec,
) -> TrackSeam {
    let mut seam = TrackSeam {
        schema_id: spec.id.clone(),
        schema_version: spec.version,
        channels: Vec::new(),
        routes: Vec::new(),
    };
    let builtins = [
        (
            parhelion::pin_lifecycle::pin_channel::PITCH_OFFSET,
            SeamDeliveryKind::PitchOffsets.expected_value_schema(),
        ),
        (
            parhelion::pin_lifecycle::pin_channel::PITCH,
            SeamDeliveryKind::ScorePitches.expected_value_schema(),
        ),
        (
            parhelion::pin_lifecycle::pin_channel::DURATION,
            SeamDeliveryKind::DurationOverrides.expected_value_schema(),
        ),
    ];
    for (channel_id, expected_vs) in builtins {
        let mut matching = spec
            .inputs
            .iter()
            .filter(|slot| slot.value_schema == expected_vs);
        let Some(first) = matching.next() else {
            continue;
        };
        let preferred = std::iter::once(first)
            .chain(matching)
            .find(|slot| {
                slot.delivery
                    .as_ref()
                    .is_some_and(|d| d.kind.expected_channel() == channel_id)
            })
            .unwrap_or(first);
        seam.channels.push(ChannelDecl {
            id: channel_id.to_owned(),
            value_schema: preferred.value_schema.clone(),
        });
        seam.routes
            .push((channel_id.to_owned(), preferred.name.clone()));
    }
    seam
}

pub(crate) fn seam_issue_zh(issue: &SeamIssue) -> String {
    match issue {
        SeamIssue::EmptyTrackSchemaId => "轨道接缝 schema_id 为空".into(),
        SeamIssue::EmptySchemaId => "图接缝 schema id 为空".into(),
        SeamIssue::SchemaIdMismatch { expected, actual } => {
            format!("schema id 不符：轨道绑定 {expected}，图为 {actual}")
        }
        SeamIssue::SchemaVersionMismatch { expected, actual } => {
            format!("schema 版本不符：轨道绑定 v{expected}，图为 v{actual}")
        }
        SeamIssue::EmptySlotName => "图接缝存在空槽位名".into(),
        SeamIssue::DuplicateSlot(name) => format!("图接缝槽位重复定义：{name}"),
        SeamIssue::SlotValueSchemaEmpty(name) => format!("槽位 {name} 的 value_schema 为空"),
        SeamIssue::EmptyChannelId => "存在 channel id 为空的渠道声明".into(),
        SeamIssue::DuplicateChannel(channel) => format!("渠道 {channel} 重复声明"),
        SeamIssue::ChannelValueSchemaEmpty(channel) => {
            format!("渠道 {channel} 的 value_schema 为空")
        }
        SeamIssue::UnknownRouteChannel(channel) => format!("路由引用了未声明的渠道 {channel}"),
        SeamIssue::DuplicateRouteChannel(channel) => format!("渠道 {channel} 有多条路由"),
        SeamIssue::DuplicateRouteTarget(target) => format!("多个渠道重复接到同一槽位 {target}"),
        SeamIssue::UnknownTargetSlot(target) => format!("目标槽位 {target} 在图 seam 中不存在"),
        SeamIssue::ValueSchemaMismatch {
            channel,
            slot,
            expected,
            actual,
        } => format!("渠道 {channel} 接到槽 {slot} 时值契约不符（期望 {expected}，槽为 {actual}）"),
        SeamIssue::MissingRequiredSlot(slot) => format!("必填槽位 {slot} 未接线"),
    }
}

#[cfg(test)]
pub(crate) struct SeamEditorFixture {
    pub editor: crate::Editor,
    pub ref0: parhelion_app::GenerationGraphRef,
    pub ref1: parhelion_app::GenerationGraphRef,
    pub no_seam_ref: parhelion_app::GenerationGraphRef,
    pub seam0: TrackSeam,
}

/// 测试夹具：rev0 为带内置交付槽与备用 duration 槽的 seam 图，rev1 把 `duration_in` 改名
/// `duration_fix_in`（旧 routes 在 rev1 失配），rev2 为无 seam 图；轨道已绑 rev0 且两笔 pin Effective。
#[cfg(test)]
pub(crate) fn test_seam_editor_fixture() -> SeamEditorFixture {
    use std::collections::BTreeMap;

    use parhelion_app::{LocalPoint, NewNote, PinDraft, SvsSession};

    use crate::adapter::chimera::ChimeraAdapter;
    use crate::adapter::graph::Edit;
    use crate::adapter::graph::archive::{GraphArchive, Template};
    use crate::adapter::{SeamDeliveryKind, SeamInputSlotSpec};

    let mut editor = crate::Editor::with_audio_mode(true);
    editor.controller.session = SvsSession::new("seam-panel-fixture", "lead", 480).unwrap();
    for (id, start, lyric, pitch) in [("n0", 0_u64, "风", 60), ("n1", 480_u64, "吹", 64)] {
        let mut n = NewNote::new(id, start, start + 480, pitch);
        n.content.lyric = Some(lyric.to_owned());
        editor
            .controller
            .session
            .insert_note(editor.controller.session.history_pin(), "lead", n)
            .unwrap();
    }

    let mut dag0 = ChimeraAdapter::new().seam_dag_spec();
    let seam_spec0 = dag0.seam.clone().unwrap();
    dag0.seam.as_mut().unwrap().inputs.push(SeamInputSlotSpec {
        name: "duration_alt_in".into(),
        value_schema: SeamDeliveryKind::DurationOverrides.expected_value_schema(),
        required: false,
        source: None,
        delivery: None,
    });
    dag0.validate().unwrap();

    let mut seam_spec1 = dag0.seam.clone().unwrap();
    for slot in &mut seam_spec1.inputs {
        if slot.name == "duration_in" {
            slot.name = "duration_fix_in".into();
        }
    }
    let mut archive = GraphArchive::new(
        4321,
        Template {
            provider: "chimera.physical".into(),
            version: "chimera.v1".into(),
            resources: BTreeMap::new(),
            spec: dag0.clone(),
        },
    )
    .unwrap();
    let ref0 = parhelion_app::GenerationGraphRef {
        graph_id: 4321,
        revision: 0,
    };

    let ref1 = archive
        .append(0, vec![Edit::Seam(Some(seam_spec1))])
        .unwrap()
        .unwrap();
    let no_seam_ref = archive.append(1, vec![Edit::Seam(None)]).unwrap().unwrap();
    assert_eq!(ref1.revision, 1);
    assert_eq!(no_seam_ref.revision, 2);
    editor
        .controller
        .track_graphs
        .insert("lead".into(), archive);

    let track_view = editor
        .controller
        .session
        .snapshot()
        .track("lead")
        .unwrap()
        .clone();
    let seam0 = default_track_seam_for_spec(&track_view, &seam_spec0);
    assert!(parhelion::seam::check_compatibility(&seam0, &seam_spec0.to_kernel()).is_empty());

    editor
        .controller
        .bind_track_seam(
            editor.controller.session.history_pin(),
            "lead",
            Some(seam0.clone()),
            Some(ref0),
        )
        .unwrap();
    let host = editor.pin_host();
    editor
        .controller
        .session
        .upsert_pins(
            editor.controller.session.history_pin(),
            vec![
                parhelion_app::PinUpsert::new(
                    "lead",
                    "n0",
                    PinDraft::Duration {
                        index: 0,
                        duration_tick: 96,
                    },
                ),
                parhelion_app::PinUpsert::new(
                    "lead",
                    "n1",
                    PinDraft::PitchOffset(vec![LocalPoint::from_offset_milli(0, 700)]),
                ),
            ],
            &host,
        )
        .unwrap();
    editor.editing.track = "lead".to_owned();
    assert!(
        editor
            .controller
            .session
            .inspect_pins("lead", &editor.pin_host())
            .unwrap()
            .track_passed
    );

    SeamEditorFixture {
        editor,
        ref0,
        ref1,
        no_seam_ref,
        seam0,
    }
}
