//! `SeamSchema` 的可 serde 纯数据镜像与图交付声明，供 `DagSpec` 随 `GraphArchive`/`GeneratedArchive` 持久化。
//! 内核类型不派生 serde，边界只在这里做双向转换；`delivery` 属于宿主图 revision 扩展，不进入内核契约。

use std::collections::BTreeMap;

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

    pub const fn consumer_kind(&self) -> &'static str {
        match self {
            Self::PitchOffsets | Self::ScorePitches => "chimera.pitch_pins",
            Self::DurationOverrides => "chimera.duration_pins",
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

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeamDeliverySpec {
    pub kind: SeamDeliveryKind,
    pub stage: String,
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
            // 持久化真身是 SeamSchemaSpec serde 本身；从内核镜像重建时不携带宿主交付扩展。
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
pub struct SeamSchemaSpec {
    pub id: String,
    pub version: u64,
    pub inputs: Vec<SeamInputSlotSpec>,
    /// 逻辑来源名到图来源端口的绑定表；空列表时 JSON 省略该键。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<SeamSourceSpec>,
}

impl SeamSchemaSpec {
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

impl From<&SeamSchema> for SeamSchemaSpec {
    fn from(schema: &SeamSchema) -> Self {
        Self::from_kernel(schema)
    }
}

impl From<&SeamSchemaSpec> for SeamSchema {
    fn from(spec: &SeamSchemaSpec) -> Self {
        spec.to_kernel()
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
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SeamDeliveryProjection {
    pub pitch_offsets: Vec<(String, Vec<CurvePoint>)>,
    pub score_pitches: Vec<(String, Vec<CurvePoint>)>,
    pub duration_overrides: Vec<(String, u64, i64)>,
    pub channels: BTreeMap<String, SeamChannelDelivery>,
}

pub fn project_seam_delivery(
    track_seam: &TrackSeam,
    seam_spec: &SeamSchemaSpec,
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
        let spec = SeamSchemaSpec::from_kernel(&kernel);
        assert_eq!(spec.to_kernel(), kernel);
        assert_eq!(
            SeamSchemaSpec::from_kernel(&SeamSchema::from(&spec)).to_kernel(),
            kernel
        );
        let json = serde_json::to_string(&spec).unwrap();
        assert!(!json.contains("\"source\":null"));
        assert!(!json.contains("\"delivery\""));
        assert!(!json.contains("\"sources\""));
        assert_eq!(serde_json::from_str::<SeamSchemaSpec>(&json).unwrap(), spec);
        assert!(
            serde_json::from_str::<SeamSchemaSpec>(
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
                stage: "pitch_pins".into(),
            }),
        };
        let json = serde_json::to_value(&slot).unwrap();
        assert_eq!(json["delivery"]["kind"], "pitch_offsets");
        assert_eq!(json["delivery"]["stage"], "pitch_pins");
        assert!(json.get("source").is_none());
        let decoded: SeamInputSlotSpec = serde_json::from_value(json).unwrap();
        assert_eq!(decoded, slot);
        assert_eq!(slot.to_kernel().name, "pitch_offset_in");
        assert_eq!(
            SeamInputSlotSpec::from_kernel(&slot.to_kernel()).delivery,
            None
        );

        for (kind, wire, channel, consumer, payload_schema) in [
            (
                SeamDeliveryKind::PitchOffsets,
                "pitch_offsets",
                pin_channel::PITCH_OFFSET,
                "chimera.pitch_pins",
                PinPayload::PitchOffsetV2(Vec::new()).schema(),
            ),
            (
                SeamDeliveryKind::ScorePitches,
                "score_pitches",
                pin_channel::PITCH,
                "chimera.pitch_pins",
                PinPayload::ScorePitchV2(Vec::new()).schema(),
            ),
            (
                SeamDeliveryKind::DurationOverrides,
                "duration_overrides",
                pin_channel::DURATION,
                "chimera.duration_pins",
                PinPayload::PhonemeDurationV2(Vec::new()).schema(),
            ),
        ] {
            assert_eq!(kind.expected_channel(), channel);
            assert_eq!(kind.consumer_kind(), consumer);
            assert_eq!(kind.expected_value_schema(), payload_schema);
            assert_eq!(serde_json::to_string(&kind).unwrap(), format!("\"{wire}\""));
        }

        assert!(
            serde_json::from_str::<SeamDeliverySpec>(
                r#"{"kind":"pitch_offsets","stage":"pitch_pins","extra":1}"#
            )
            .is_err()
        );
    }

    #[test]
    fn seam_sources_spec_serde_optional_and_ignored_by_kernel() {
        let spec = SeamSchemaSpec {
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
        let decoded: SeamSchemaSpec = serde_json::from_value(value).unwrap();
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
            SeamSchemaSpec::from_kernel(&spec.to_kernel()).sources,
            Vec::new()
        );
        assert!(
            serde_json::from_str::<SeamSourceSpec>(
                r#"{"name":"a","node":"n","port":"p","extra":1}"#
            )
            .is_err()
        );
    }
}
