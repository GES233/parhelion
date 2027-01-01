//! `SeamSchema` 的可 serde 纯数据镜像与图交付声明，供 `DagSpec` 随 `GraphArchive`/`GeneratedArchive` 持久化。
//! 内核类型不派生 serde，边界只在这里做双向转换；`delivery` 属于宿主图 revision 扩展，不进入内核契约。

use std::collections::BTreeMap;

use super::PortType;
use parhelion::editing::check_engine::{Bindings, PortRef};
use parhelion::pin_lifecycle::{PinPayload, pin_channel};
use parhelion::seam::{SeamInputSlot, SeamSchema, TrackSeam};
use parhelion_app::{CurvePoint, PinCheckReport, resolve_seam_channel_source};

/// 内置手调 lowering 桶交付到 DAG 消费节点的映射类别。
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeamDeliveryKind {
    PitchOffsets,
    ScorePitches,
    DurationOverrides,
}

impl SeamDeliveryKind {
    pub const fn expected_channel(&self) -> &'static str {
        match self {
            Self::PitchOffsets => pin_channel::PITCH_OFFSET,
            Self::ScorePitches => pin_channel::PITCH,
            Self::DurationOverrides => pin_channel::DURATION,
        }
    }

    pub const fn expected_port_type(&self) -> PortType {
        match self {
            Self::PitchOffsets | Self::ScorePitches => PortType::PitchCurve,
            Self::DurationOverrides => PortType::DurationPlan,
        }
    }

    pub fn expected_value_schema(&self) -> String {
        match self {
            Self::PitchOffsets => PinPayload::PitchOffsetV2(Vec::new()).schema(),
            Self::ScorePitches => PinPayload::ScorePitchV2(Vec::new()).schema(),
            Self::DurationOverrides => PinPayload::PhonemeDurationV2(Vec::new()).schema(),
        }
    }
}

/// 接缝槽位的宿主交付声明：指定外部干涉（已准入 pin 的 lowering 结果）合并到图内哪个
/// **生产者输出端口**（`node.port`），不绑定特定手调消费节点，也不进入内核 `SeamInputSlot`。
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeamDeliverySpec {
    pub kind: SeamDeliveryKind,
    pub node: String,
    pub port: String,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeamInputSlotSpec {
    pub name: String,
    pub value_schema: String,
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// 宿主图 revision 声明的交付目标；不参与内核 `SeamInputSlot` 契约字段。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<SeamDeliverySpec>,
}

impl SeamInputSlotSpec {
    pub fn to_kernel(&self) -> SeamInputSlot {
        SeamInputSlot {
            name: self.name.clone(),
            value_schema: self.value_schema.clone(),
            required: self.required,
            source: self.source.clone(),
        }
    }

    pub fn from_kernel(slot: &SeamInputSlot) -> Self {
        Self {
            name: slot.name.clone(),
            value_schema: slot.value_schema.clone(),
            required: slot.required,
            source: slot.source.clone(),
            // 持久化真身是 GraphBoundarySpec serde 本身；从内核镜像重建时不携带宿主交付扩展。
            delivery: None,
        }
    }
}

/// 逻辑来源槽名到图中具体 G2P 节点输出端口的宿主映射（不进内核 `SeamSchema`）。
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeamSourceSpec {
    pub name: String,
    pub node: String,
    pub port: String,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphBoundarySpec {
    pub id: String,
    pub version: u64,
    pub inputs: Vec<SeamInputSlotSpec>,
    /// 逻辑来源名到图来源端口的绑定表；空列表时 JSON 省略该键。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<SeamSourceSpec>,
}

impl GraphBoundarySpec {
    pub fn to_kernel(&self) -> SeamSchema {
        SeamSchema {
            id: self.id.clone(),
            version: self.version,
            inputs: self
                .inputs
                .iter()
                .map(SeamInputSlotSpec::to_kernel)
                .collect(),
        }
    }

    pub fn from_kernel(schema: &SeamSchema) -> Self {
        Self {
            id: schema.id.clone(),
            version: schema.version,
            inputs: schema
                .inputs
                .iter()
                .map(SeamInputSlotSpec::from_kernel)
                .collect(),
            sources: Vec::new(),
        }
    }
}

impl From<&SeamSchema> for GraphBoundarySpec {
    fn from(schema: &SeamSchema) -> Self {
        Self::from_kernel(schema)
    }
}

impl From<&GraphBoundarySpec> for SeamSchema {
    fn from(spec: &GraphBoundarySpec) -> Self {
        spec.to_kernel()
    }
}

/// 宿主图边界绑定的完整纯校验问题（UI 表单预览与 `SessionController::bind_track_seam` 唯一预检口径）。
/// 注意与 `SvsSession::bind_track_seam` 区分：后者是内核纯数据原子写入，不查宿主图档案。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BoundaryBindingIssue {
    MissingBoundary,
    Contract(parhelion::seam::SeamIssue),
    DeliveryChannelMismatch {
        channel: String,
        slot: String,
        expected_channel: String,
    },
}

/// 非短路、顺序确定的宿主边界绑定纯校验：边界存在 → 内核 `check_compatibility` 全部问题 →
/// routes 顺序检查 delivery 目标槽的预期 channel 匹配。
pub fn check_track_boundary_binding(
    track_seam: &TrackSeam,
    boundary: Option<&GraphBoundarySpec>,
) -> Vec<BoundaryBindingIssue> {
    let Some(boundary) = boundary else {
        return vec![BoundaryBindingIssue::MissingBoundary];
    };
    let mut out = parhelion::seam::check_compatibility(track_seam, &boundary.to_kernel())
        .into_iter()
        .map(BoundaryBindingIssue::Contract)
        .collect::<Vec<_>>();
    for (channel, target) in &track_seam.routes {
        if let Some(slot) = boundary.inputs.iter().find(|slot| &slot.name == target)
            && let Some(delivery) = &slot.delivery
            && delivery.kind.expected_channel() != channel.as_str()
        {
            out.push(BoundaryBindingIssue::DeliveryChannelMismatch {
                channel: channel.clone(),
                slot: target.clone(),
                expected_channel: delivery.kind.expected_channel().to_owned(),
            });
        }
    }
    out
}

pub fn boundary_binding_issue_zh(issue: &BoundaryBindingIssue) -> String {
    match issue {
        BoundaryBindingIssue::MissingBoundary => {
            "目标图未声明边界契约 seam 或图引用不可解析".into()
        }
        BoundaryBindingIssue::Contract(issue) => format!("接缝契约问题：{issue:?}"),
        BoundaryBindingIssue::DeliveryChannelMismatch {
            channel,
            slot,
            expected_channel,
        } => format!("接缝通道 {channel} 映射到内置交付槽 {slot}，预期通道 {expected_channel}"),
    }
}

/// 单个 channel 的图交付状态：路由兼容与槽位 `delivery` 共同决定手调桶是否进入 `RenderJob`。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SeamChannelDelivery {
    Delivered,
    NoDeliveryTarget,
    Incompatible,
}

/// 按图接缝槽 `delivery` 过滤后的内置手调投影；只有 `Delivered` 的渠道桶会被填入。
/// `deliveries` 复用 `check_engine::Bindings` 给出 `(目标输出端口 PortRef, 交付合并类别)`。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SeamDeliveryProjection {
    pub pitch_offsets: Vec<(String, Vec<CurvePoint>)>,
    pub score_pitches: Vec<(String, Vec<CurvePoint>)>,
    pub duration_overrides: Vec<(String, u64, i64)>,
    pub deliveries: Bindings<String, String, SeamDeliveryKind>,
    pub channels: BTreeMap<String, SeamChannelDelivery>,
}

pub fn project_seam_delivery(
    track_seam: &TrackSeam,
    seam_spec: &GraphBoundarySpec,
    check: &PinCheckReport,
) -> SeamDeliveryProjection {
    let kernel_schema = seam_spec.to_kernel();
    let mut projection = SeamDeliveryProjection::default();
    for decl in &track_seam.channels {
        let channel = decl.id.as_str();
        if resolve_seam_channel_source(track_seam, &kernel_schema, channel).is_err() {
            projection
                .channels
                .insert(decl.id.clone(), SeamChannelDelivery::Incompatible);
            continue;
        }
        let target = track_seam
            .routes
            .iter()
            .find(|(ch, _)| ch == channel)
            .map(|(_, target)| target.as_str());
        let delivery = target
            .and_then(|name| seam_spec.inputs.iter().find(|slot| slot.name == name))
            .and_then(|slot| slot.delivery.as_ref());
        match delivery {
            None => {
                projection
                    .channels
                    .insert(decl.id.clone(), SeamChannelDelivery::NoDeliveryTarget);
            }
            Some(delivery) if delivery.kind.expected_channel() == channel => {
                projection.deliveries.push((
                    PortRef {
                        node: delivery.node.clone(),
                        port: delivery.port.clone(),
                    },
                    delivery.kind,
                ));
                match delivery.kind {
                    SeamDeliveryKind::PitchOffsets => projection
                        .pitch_offsets
                        .extend(check.lowered_pitch_offsets.iter().cloned()),
                    SeamDeliveryKind::ScorePitches => projection
                        .score_pitches
                        .extend(check.lowered_score_pitch.iter().cloned()),
                    SeamDeliveryKind::DurationOverrides => {
                        for (note_id, values) in &check.lowered_durations {
                            for (index, duration) in values {
                                projection.duration_overrides.push((
                                    note_id.clone(),
                                    *index,
                                    *duration,
                                ));
                            }
                        }
                    }
                }
                projection
                    .channels
                    .insert(decl.id.clone(), SeamChannelDelivery::Delivered);
            }
            Some(_) => {
                projection
                    .channels
                    .insert(decl.id.clone(), SeamChannelDelivery::Incompatible);
            }
        }
    }
    projection
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirror_roundtrips_and_preserves_explicit_none_source() {
        let kernel = SeamSchema {
            id: "mix".into(),
            version: 3,
            inputs: vec![
                SeamInputSlot {
                    name: "a".into(),
                    value_schema: "v1".into(),
                    required: true,
                    source: Some("srcA".into()),
                },
                SeamInputSlot {
                    name: "b".into(),
                    value_schema: "v2".into(),
                    required: false,
                    source: None,
                },
            ],
        };
        let spec = GraphBoundarySpec::from_kernel(&kernel);
        assert_eq!(spec.to_kernel(), kernel);
        assert_eq!(
            GraphBoundarySpec::from_kernel(&SeamSchema::from(&spec)).to_kernel(),
            kernel
        );
        let json = serde_json::to_string(&spec).unwrap();
        assert!(!json.contains("\"source\":null"));
        assert!(!json.contains("\"delivery\""));
        assert!(!json.contains("\"sources\""));
        assert_eq!(
            serde_json::from_str::<GraphBoundarySpec>(&json).unwrap(),
            spec
        );
        assert!(
            serde_json::from_str::<GraphBoundarySpec>(
                r#"{"id":"mix","version":1,"inputs":[],"extra":1}"#
            )
            .is_err()
        );
    }

    #[test]
    fn delivery_spec_serde_snake_case_optional_and_ignored_by_kernel_mirror() {
        let slot = SeamInputSlotSpec {
            name: "pitch_offset_in".into(),
            value_schema: SeamDeliveryKind::PitchOffsets.expected_value_schema(),
            required: false,
            source: None,
            delivery: Some(SeamDeliverySpec {
                kind: SeamDeliveryKind::PitchOffsets,
                node: "pitch_stage".into(),
                port: "base".into(),
            }),
        };
        let json = serde_json::to_value(&slot).unwrap();
        assert_eq!(json["delivery"]["kind"], "pitch_offsets");
        assert_eq!(json["delivery"]["node"], "pitch_stage");
        assert_eq!(json["delivery"]["port"], "base");
        assert!(json.get("source").is_none());
        let decoded: SeamInputSlotSpec = serde_json::from_value(json).unwrap();
        assert_eq!(decoded, slot);
        assert_eq!(slot.to_kernel().name, "pitch_offset_in");
        assert_eq!(
            SeamInputSlotSpec::from_kernel(&slot.to_kernel()).delivery,
            None
        );

        for (kind, wire, channel, port_type, payload_schema) in [
            (
                SeamDeliveryKind::PitchOffsets,
                "pitch_offsets",
                pin_channel::PITCH_OFFSET,
                PortType::PitchCurve,
                PinPayload::PitchOffsetV2(Vec::new()).schema(),
            ),
            (
                SeamDeliveryKind::ScorePitches,
                "score_pitches",
                pin_channel::PITCH,
                PortType::PitchCurve,
                PinPayload::ScorePitchV2(Vec::new()).schema(),
            ),
            (
                SeamDeliveryKind::DurationOverrides,
                "duration_overrides",
                pin_channel::DURATION,
                PortType::DurationPlan,
                PinPayload::PhonemeDurationV2(Vec::new()).schema(),
            ),
        ] {
            assert_eq!(kind.expected_channel(), channel);
            assert_eq!(kind.expected_port_type(), port_type);
            assert_eq!(kind.expected_value_schema(), payload_schema);
            assert_eq!(serde_json::to_string(&kind).unwrap(), format!("\"{wire}\""));
        }

        assert!(
            serde_json::from_str::<SeamDeliverySpec>(
                r#"{"kind":"pitch_offsets","node":"pitch_stage","port":"base","extra":1}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<SeamDeliverySpec>(
                r#"{"kind":"pitch_offsets","stage":"pitch_pins"}"#
            )
            .is_err(),
            "旧 stage 字段不再接受"
        );
    }

    #[test]
    fn seam_sources_spec_serde_optional_and_ignored_by_kernel() {
        let spec = GraphBoundarySpec {
            id: "mix".into(),
            version: 1,
            inputs: vec![],
            sources: vec![SeamSourceSpec {
                name: "g2p_main".into(),
                node: "phon_b".into(),
                port: "phones".into(),
            }],
        };
        let value = serde_json::to_value(&spec).unwrap();
        assert_eq!(value["sources"][0]["name"], "g2p_main");
        assert_eq!(value["sources"][0]["node"], "phon_b");
        assert_eq!(value["sources"][0]["port"], "phones");
        let decoded: GraphBoundarySpec = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, spec);
        assert_eq!(
            spec.to_kernel(),
            SeamSchema {
                id: "mix".into(),
                version: 1,
                inputs: vec![]
            }
        );
        assert_eq!(
            GraphBoundarySpec::from_kernel(&spec.to_kernel()).sources,
            Vec::new()
        );
        assert!(
            serde_json::from_str::<SeamSourceSpec>(
                r#"{"name":"a","node":"n","port":"p","extra":1}"#
            )
            .is_err()
        );
    }

    #[test]
    fn check_track_boundary_binding_aggregates_non_short_circuit_issues() {
        use parhelion::seam::ChannelDecl;

        assert_eq!(
            check_track_boundary_binding(&TrackSeam::default(), None),
            vec![BoundaryBindingIssue::MissingBoundary]
        );

        let dag = crate::adapter::chimera::ChimeraAdapter::new().seam_dag_spec();
        let boundary = dag.seam.as_ref().unwrap();
        let mut ts = TrackSeam {
            schema_id: boundary.id.clone(),
            schema_version: boundary.version + 99,
            channels: vec![
                ChannelDecl {
                    id: "duration".into(),
                    value_schema: SeamDeliveryKind::DurationOverrides.expected_value_schema(),
                },
                ChannelDecl {
                    id: "custom_dur".into(),
                    value_schema: SeamDeliveryKind::DurationOverrides.expected_value_schema(),
                },
            ],
            routes: vec![
                ("duration".into(), "duration_in".into()),
                ("custom_dur".into(), "duration_in".into()),
            ],
        };
        // 先把版本号改对以去掉版本 Contract，再测试混合 Contract + DeliveryChannelMismatch
        let issues = check_track_boundary_binding(&ts, Some(boundary));
        assert!(
            issues
                .iter()
                .any(|i| matches!(i, BoundaryBindingIssue::Contract(_)))
        );
        assert!(issues.iter().any(|i| matches!(
            i,
            BoundaryBindingIssue::DeliveryChannelMismatch { channel, slot, expected_channel }
                if channel == "custom_dur" && slot == "duration_in" && expected_channel == "duration"
        )));
        // 非短路：Contract 与 DeliveryChannelMismatch 同时出现（DuplicateRouteTarget 也不短路 delivery 检查）
        let total_len = issues.len();
        assert!(total_len >= 3, "非短路聚合问题数应 >= 3，实际 {issues:?}");

        ts.schema_version = boundary.version;
        ts.routes.retain(|(ch, _)| ch != "custom_dur");
        ts.channels.retain(|c| c.id != "custom_dur");
        assert!(check_track_boundary_binding(&ts, Some(boundary)).is_empty());
    }
}
