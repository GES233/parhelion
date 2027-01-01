#![allow(dead_code)]

//! 可插拔的声学 DAG Adapter 契约。
//!
//! 任何语音合成引擎（Chimera 物理建模、DiffSinger 神经声码器、UTAU 拼接合成等）
//! 都可以实现 [`AcousticAdapter`]：
//! 1. 通过 [`DagSpec`] 声明自身的 Stage DAG 拓扑、各节点输入/输出端口类型与支持的 Pin 通道；
//! 2. 通过 [`ExtraInputSpec`] 声明自身所需的额外输入/旋钮（如音色体格、唱法、气声、flags 等）；
//! 3. 最终统一汇流输出为定采样率 PCM 波形（[`WaveformOutput`]），交给通用的混音与播放层。

pub mod chimera;
pub mod chimera_stages;
pub mod dependencies;
pub mod execution;
pub mod graph;
pub mod seam;

pub use seam::{
    BoundaryBindingIssue, GraphBoundarySpec, SeamChannelDelivery, SeamDeliveryKind,
    SeamDeliveryProjection, SeamDeliverySpec, SeamInputSlotSpec, SeamSourceSpec,
    boundary_binding_issue_zh, check_track_boundary_binding, project_seam_delivery,
};

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use parhelion_app::{CurvePoint, NoteView, PinKind};

/// DAG 节点之间传递的端口数据类型。
#[derive(Clone, Debug, Eq, PartialEq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub enum PortType {
    /// 乐谱音符序列与时间轴（tick / BPM / TPQN）。
    Score,
    /// 音素序列与音系切分。
    Phonemes,
    /// 音素时长规划与声学时间投影。
    DurationPlan,
    Timeline,
    /// 连续或分段音高曲线（F0）。
    PitchCurve,
    /// 引擎内部发声控制/声学特征（如物理声道手势、梅尔谱等）。
    AcousticFeatures,
    /// 引擎自定义的额外控制端口（如气声、张力、UTAU flags）。
    ExtraControl(String),
    /// 最终汇流输出的定采样率 PCM 波形。
    Waveform,
}

/// 单个 Stage 的输入或输出端口声明。
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortSpec {
    pub name: String,
    pub port_type: PortType,
    pub required: bool,
    pub from_request: bool,
}

impl PortSpec {
    pub fn required(name: impl Into<String>, port_type: PortType) -> Self {
        Self {
            name: name.into(),
            port_type,
            required: true,
            from_request: false,
        }
    }

    pub fn optional(name: impl Into<String>, port_type: PortType) -> Self {
        Self {
            name: name.into(),
            port_type,
            required: false,
            from_request: false,
        }
    }

    pub fn score_input() -> Self {
        Self {
            from_request: true,
            ..Self::required("score", PortType::Score)
        }
    }
}

/// 额外输入/旋钮的值类型。
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub enum ExtraValue {
    Enum(String),
    Float(f64),
    Int(i64),
    Bool(bool),
    Text(String),
}

/// 额外输入/旋钮的值域约束。
#[derive(Clone, Debug, PartialEq)]
pub enum ExtraInputKind {
    Enum {
        options: Vec<(String, String)>,
        default: String,
    },
    FloatRange {
        min: f64,
        max: f64,
        default: f64,
    },
    Bool {
        default: bool,
    },
    Text {
        default: String,
    },
}

/// Adapter 声明的额外输入端口/旋钮（供 UI 动态挂出控件或参数泳道）。
#[derive(Clone, Debug, PartialEq)]
pub struct ExtraInputSpec {
    pub key: String,
    pub label: String,
    pub kind: ExtraInputKind,
}

/// DAG 中的单个处理 Stage 节点声明。
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StageNodeSpec {
    pub id: String,
    pub kind: String,
    /// Expected installed implementation and resource content, owned by this graph revision.
    pub dependency: Option<execution::Identity>,
    pub params: BTreeMap<String, ExtraValue>,
    pub label: String,
    pub inputs: Vec<PortSpec>,
    pub outputs: Vec<PortSpec>,
    #[serde(with = "graph::archive::pin_kinds")]
    pub supported_pins: Vec<PinKind>,
}

/// DAG 中连接上游输出端口到下游输入端口的有向边。
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DagEdge {
    pub from_stage: String,
    pub from_port: String,
    pub to_stage: String,
    pub to_port: String,
}

/// 完整的声学处理 DAG 拓扑声明。
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DagSpec {
    pub stages: Vec<StageNodeSpec>,
    pub edges: Vec<DagEdge>,
    pub terminal_stage: String,
    pub terminal_port: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seam: Option<GraphBoundarySpec>,
}

impl DagSpec {
    /// 校验 DAG 合法性：
    /// - 节点 ID 唯一，同方向端口唯一，必填输入恰有一个来源；
    /// - 所有边引用已存在的节点与端口，且端口类型完全匹配；
    /// - 拓扑无环；
    /// - 终端输出端口必须存在且类型为 [`PortType::Waveform`]。
    pub fn validate(&self) -> Result<(), String> {
        self.topological_order().map(|_| ())
    }

    fn topological_order(&self) -> Result<Vec<&StageNodeSpec>, String> {
        if let Some(seam) = &self.seam {
            let issues = parhelion::seam::validate_schema(&seam.to_kernel());
            if !issues.is_empty() {
                return Err(format!("DAG 接缝 schema 声明无效: {issues:?}"));
            }
            let mut source_names = HashSet::new();
            for source in &seam.sources {
                if source.name.trim().is_empty() {
                    return Err("接缝 sources 条目 name 不能为空".into());
                }
                if !source_names.insert(source.name.as_str()) {
                    return Err(format!("接缝 sources 条目 name 重复: {}", source.name));
                }
                let stage = self
                    .stages
                    .iter()
                    .find(|stage| stage.id == source.node)
                    .ok_or_else(|| {
                        format!("接缝来源 {} 的目标节点不存在: {}", source.name, source.node)
                    })?;
                let port = stage
                    .outputs
                    .iter()
                    .find(|port| port.name == source.port)
                    .ok_or_else(|| {
                        format!(
                            "接缝来源 {} 的目标节点 {} 缺少输出端口 {}",
                            source.name, source.node, source.port
                        )
                    })?;
                if port.port_type != PortType::Phonemes {
                    return Err(format!(
                        "接缝来源 {} 的目标端口 {}.{} 必须是 Phonemes 类型",
                        source.name, source.node, source.port
                    ));
                }
            }
            for slot in &seam.inputs {
                if let Some(delivery) = &slot.delivery {
                    let stage = self
                        .stages
                        .iter()
                        .find(|stage| stage.id == delivery.node)
                        .ok_or_else(|| {
                            format!(
                                "接缝槽 {} 的 delivery 目标节点不存在: {}",
                                slot.name, delivery.node
                            )
                        })?;
                    let port = stage
                        .outputs
                        .iter()
                        .find(|port| port.name == delivery.port)
                        .ok_or_else(|| {
                            format!(
                                "接缝槽 {} 的 delivery 目标输出端口不存在: {}.{}",
                                slot.name, delivery.node, delivery.port
                            )
                        })?;
                    if port.port_type != delivery.kind.expected_port_type() {
                        return Err(format!(
                            "接缝槽 {} 的 delivery 目标端口 {}.{} 类型 {:?} 不符合预期 {:?}",
                            slot.name,
                            delivery.node,
                            delivery.port,
                            port.port_type,
                            delivery.kind.expected_port_type()
                        ));
                    }
                    let expected_schema = delivery.kind.expected_value_schema();
                    if slot.value_schema != expected_schema {
                        return Err(format!(
                            "接缝槽 {} 的 value_schema {} 与 delivery kind 预期 {} 不符",
                            slot.name, slot.value_schema, expected_schema
                        ));
                    }
                }
            }
        }
        if self.stages.is_empty() {
            return Err("DAG 至少需要一个 stage 节点".into());
        }

        let mut stage_map: HashMap<&str, &StageNodeSpec> = HashMap::new();
        for stage in &self.stages {
            if stage.id.trim().is_empty() {
                return Err("DAG stage id 不能为空".into());
            }
            if stage_map.insert(stage.id.as_str(), stage).is_some() {
                return Err(format!("DAG 中存在重复的 stage id: {}", stage.id));
            }
            if stage.kind.trim().is_empty() {
                return Err(format!("节点 {} 缺少类型", stage.id));
            }
            if let Some(identity) = &stage.dependency {
                identity
                    .validate()
                    .map_err(|error| format!("{}: {error}", stage.id))?;
            }
            for (key, value) in &stage.params {
                if key.trim().is_empty()
                    || matches!(value, ExtraValue::Float(number) if !number.is_finite())
                {
                    return Err(format!("节点参数无效: {}.{key}", stage.id));
                }
            }
            for (input, ports) in [(true, &stage.inputs), (false, &stage.outputs)] {
                let mut names = HashSet::new();
                for port in ports {
                    if port.name.trim().is_empty() || !names.insert(&port.name) {
                        return Err(format!("端口名为空或重复: {}.{}", stage.id, port.name));
                    }
                    if port.from_request && (!input || port.port_type != PortType::Score) {
                        return Err(format!("无效乐谱入口: {}.{}", stage.id, port.name));
                    }
                }
            }
        }

        // 校验终端输出端口必须为 Waveform。
        let terminal = stage_map
            .get(self.terminal_stage.as_str())
            .ok_or_else(|| format!("终端 stage 不存在: {}", self.terminal_stage))?;
        let terminal_out = terminal
            .outputs
            .iter()
            .find(|p| p.name == self.terminal_port)
            .ok_or_else(|| {
                format!(
                    "终端 stage {} 缺少输出端口 {}",
                    self.terminal_stage, self.terminal_port
                )
            })?;
        if terminal_out.port_type != PortType::Waveform {
            return Err(format!(
                "终端端口 {}.{} 必须输出 Waveform，实际为 {:?}",
                self.terminal_stage, self.terminal_port, terminal_out.port_type
            ));
        }

        // 校验每条边的节点、端口存在性与类型匹配，并构建邻接表检测环。
        let mut adj: HashMap<&str, Vec<&str>> = HashMap::new();
        let mut indegree: HashMap<&str, usize> =
            self.stages.iter().map(|s| (s.id.as_str(), 0)).collect();

        let mut connected = HashSet::new();
        for edge in &self.edges {
            let from_stage = stage_map
                .get(edge.from_stage.as_str())
                .ok_or_else(|| format!("边的上游 stage 不存在: {}", edge.from_stage))?;
            let to_stage = stage_map
                .get(edge.to_stage.as_str())
                .ok_or_else(|| format!("边的下游 stage 不存在: {}", edge.to_stage))?;

            let from_port = from_stage
                .outputs
                .iter()
                .find(|p| p.name == edge.from_port)
                .ok_or_else(|| {
                    format!(
                        "上游 stage {} 缺少输出端口 {}",
                        edge.from_stage, edge.from_port
                    )
                })?;
            let to_port = to_stage
                .inputs
                .iter()
                .find(|p| p.name == edge.to_port)
                .ok_or_else(|| {
                    format!("下游 stage {} 缺少输入端口 {}", edge.to_stage, edge.to_port)
                })?;

            if from_port.port_type != to_port.port_type {
                return Err(format!(
                    "端口类型不匹配: {}.{} ({:?}) -> {}.{} ({:?})",
                    edge.from_stage,
                    edge.from_port,
                    from_port.port_type,
                    edge.to_stage,
                    edge.to_port,
                    to_port.port_type
                ));
            }

            if to_port.from_request || !connected.insert((&to_stage.id, &to_port.name)) {
                return Err(format!(
                    "输入存在多个来源: {}.{}",
                    to_stage.id, to_port.name
                ));
            }
            adj.entry(edge.from_stage.as_str())
                .or_default()
                .push(edge.to_stage.as_str());
            if let Some(deg) = indegree.get_mut(edge.to_stage.as_str()) {
                *deg += 1;
            }
        }

        for stage in &self.stages {
            for port in &stage.inputs {
                if port.required
                    && !port.from_request
                    && !connected.contains(&(&stage.id, &port.name))
                {
                    return Err(format!("必填输入未连接: {}.{}", stage.id, port.name));
                }
            }
        }

        // Kahn 拓扑排序检测环。
        let mut queue: BTreeSet<&str> = indegree
            .iter()
            .filter_map(|(&id, &deg)| (deg == 0).then_some(id))
            .collect();
        let mut order = Vec::with_capacity(self.stages.len());
        while let Some(node) = queue.pop_first() {
            order.push(stage_map[node]);
            if let Some(neighbors) = adj.get(node) {
                for &next in neighbors {
                    if let Some(deg) = indegree.get_mut(next) {
                        *deg -= 1;
                        if *deg == 0 {
                            queue.insert(next);
                        }
                    }
                }
            }
        }

        if order.len() != self.stages.len() {
            let blocked: Vec<_> = self
                .stages
                .iter()
                .map(|stage| stage.id.as_str())
                .filter(|id| indegree[id] != 0)
                .collect();
            return Err(format!("DAG 存在环路，受阻节点: {}", blocked.join(", ")));
        }

        Ok(order)
    }
}

/// 引擎无关的渲染请求。
#[derive(Clone, Debug)]
pub struct RenderRequest {
    pub graph: Option<graph::GraphInstance>,
    pub notes: Vec<NoteView>,
    pub tpqn: u64,
    /// 本次渲染的实际 BPM（工程速度 × 试听倍率）。
    pub bpm: f64,
    /// 本次渲染的有效速度阶梯 `(tick, milli_bpm)`（已含试听倍率）；空表示恒用 `bpm`。
    pub tempo_events: Vec<(u64, u64)>,
    /// 乐谱 tick 起点；只渲染该位置之后的内容。
    pub start_tick: u64,
    /// 已通过严格检查并 lowering 的音高偏移手调。
    pub pitch_offsets: Vec<(String, Vec<CurvePoint>)>,
    /// 已通过严格检查并 lowering 的绝对音高手调。
    pub score_pitches: Vec<(String, Vec<CurvePoint>)>,
    /// 已通过严格检查的音素时长覆盖：`(note_id, phoneme_index, duration_tick)`。
    pub duration_overrides: Vec<(String, u64, i64)>,
    /// 引擎声明的额外输入值。
    pub extra_inputs: BTreeMap<String, ExtraValue>,
}

/// 统一的最终汇流输出：定采样率 PCM 波形。
#[derive(Clone, Debug)]
pub struct WaveformOutput {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
    pub channels: u16,
    pub duration_sec: f64,
    pub summary: String,
}

/// 可插拔声学 DAG Adapter 契约。
pub trait AcousticAdapter: Send + Sync {
    fn id(&self) -> &'static str;
    fn display_name(&self) -> &'static str;
    fn dag_spec(&self) -> DagSpec;
    fn extra_inputs(&self) -> Vec<ExtraInputSpec>;
    fn voicebank_digest(&self) -> Option<String>;
    fn phonology_digest(&self) -> Option<String>;
    /// 引擎声明消费的自定义标量曲线通道 id 列表；默认不消费任何自定义通道。
    /// 只用于宿主 UI 标注与引擎接线参考，不进入 `StageNodeSpec` 序列化或生成归档哈希。
    fn supported_curve_channels(&self) -> Vec<String> {
        Vec::new()
    }

    fn register_stages(
        &self,
        _job: &crate::pipeline::RenderJob,
        _registry: &mut execution::Registry<crate::pipeline::Value>,
    ) {
    }

    fn installed_dependency(&self, _kind: &str) -> Result<Option<execution::Identity>, String> {
        Ok(None)
    }

    fn validate_node_spec(&self, _node: &StageNodeSpec) -> Result<bool, String> {
        Ok(false)
    }

    fn probe_track_phonemes(
        &self,
        _track_id: &str,
        _notes: &[parhelion_app::NoteView],
        _graph: &crate::adapter::graph::GraphInstance,
    ) -> parhelion_app::TrackPhonemeProbe {
        parhelion_app::TrackPhonemeProbe::unsupported("该引擎未提供音素 probe")
    }

    fn render_waveform(
        &self,
        request: &RenderRequest,
        cancel: &AtomicBool,
    ) -> Result<WaveformOutput, String>;
}

/// 运行时 Adapter 注册表：支持同时挂载 Chimera、DiffSinger、UTAU 等多个后端。
#[derive(Default, Clone)]
pub struct AdapterRegistry {
    adapters: BTreeMap<&'static str, Arc<dyn AcousticAdapter>>,
}

impl AdapterRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, adapter: Arc<dyn AcousticAdapter>) -> Result<(), String> {
        adapter.dag_spec().validate()?;
        self.adapters.insert(adapter.id(), adapter);
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<Arc<dyn AcousticAdapter>> {
        self.adapters.get(id).cloned()
    }

    pub fn default_id(&self) -> Option<&'static str> {
        self.adapters.keys().next().copied()
    }

    pub fn default_adapter(&self) -> Option<Arc<dyn AcousticAdapter>> {
        self.adapters.values().next().cloned()
    }

    pub fn build_stage_registry(
        &self,
        job: &crate::pipeline::RenderJob,
    ) -> Result<execution::Registry<crate::pipeline::Value>, String> {
        let mut out = execution::Registry::new();
        for adapter in self.adapters.values() {
            let mut part = execution::Registry::new();
            adapter.register_stages(job, &mut part);
            for (kind, stage) in part {
                if out.insert(kind.clone(), stage).is_some() {
                    return Err(format!("多个引擎重复注册节点 kind: {kind}"));
                }
            }
        }
        Ok(out)
    }

    pub fn installed_dependency(&self, kind: &str) -> Result<Option<execution::Identity>, String> {
        let mut found = None;
        for adapter in self.adapters.values() {
            if let Some(identity) = adapter.installed_dependency(kind)? {
                if found.is_some() {
                    return Err(format!("多个引擎声明了节点依赖 kind: {kind}"));
                }
                found = Some(identity);
            }
        }
        Ok(found)
    }

    pub fn validate_node_params(&self, spec: &DagSpec) -> Result<(), String> {
        for node in &spec.stages {
            for adapter in self.adapters.values() {
                if adapter.validate_node_spec(node)? {
                    break;
                }
            }
        }
        Ok(())
    }

    pub fn ids(&self) -> Vec<&'static str> {
        self.adapters.keys().copied().collect()
    }
}

#[cfg(test)]
mod seam_source_tests;

#[cfg(test)]
mod tests {
    use super::*;

    struct DummyUtauAdapter;

    impl AcousticAdapter for DummyUtauAdapter {
        fn id(&self) -> &'static str {
            "utau.dummy"
        }

        fn display_name(&self) -> &'static str {
            "UTAU (Mock)"
        }

        fn dag_spec(&self) -> DagSpec {
            DagSpec {
                stages: vec![
                    StageNodeSpec {
                        dependency: None,
                        id: "resampler".into(),
                        kind: "resampler".into(),
                        params: Default::default(),
                        label: "Resampler".into(),
                        inputs: vec![
                            PortSpec::score_input(),
                            PortSpec::optional("flags", PortType::ExtraControl("flags".into())),
                        ],
                        outputs: vec![PortSpec::required("grains", PortType::AcousticFeatures)],
                        supported_pins: vec![PinKind::PitchOffset],
                    },
                    StageNodeSpec {
                        dependency: None,
                        id: "wavtool".into(),
                        kind: "wavtool".into(),
                        params: Default::default(),
                        label: "Wavtool".into(),
                        inputs: vec![PortSpec::required("grains", PortType::AcousticFeatures)],
                        outputs: vec![PortSpec::required("pcm", PortType::Waveform)],
                        supported_pins: vec![],
                    },
                ],
                edges: vec![DagEdge {
                    from_stage: "resampler".into(),
                    from_port: "grains".into(),
                    to_stage: "wavtool".into(),
                    to_port: "grains".into(),
                }],
                terminal_stage: "wavtool".into(),
                terminal_port: "pcm".into(),
                seam: None,
            }
        }

        fn extra_inputs(&self) -> Vec<ExtraInputSpec> {
            vec![ExtraInputSpec {
                key: "flags".into(),
                label: "Resampler Flags".into(),
                kind: ExtraInputKind::Text {
                    default: "g0B0".into(),
                },
            }]
        }

        fn voicebank_digest(&self) -> Option<String> {
            Some("utau.mock.vb.v1".into())
        }

        fn phonology_digest(&self) -> Option<String> {
            Some("utau.mock.oto.v1".into())
        }

        fn render_waveform(
            &self,
            _request: &RenderRequest,
            _cancel: &AtomicBool,
        ) -> Result<WaveformOutput, String> {
            Ok(WaveformOutput {
                samples: vec![0.0; 480],
                sample_rate: 48_000,
                channels: 1,
                duration_sec: 0.01,
                summary: "utau mock".into(),
            })
        }
    }

    #[test]
    fn dag_validation_rejects_cycles_and_type_mismatches() {
        let cyclic = DagSpec {
            stages: vec![
                StageNodeSpec {
                    dependency: None,
                    id: "a".into(),
                    kind: "a".into(),
                    params: Default::default(),
                    label: "A".into(),
                    inputs: vec![PortSpec::required("in", PortType::PitchCurve)],
                    outputs: vec![PortSpec::required("out", PortType::PitchCurve)],
                    supported_pins: vec![],
                },
                StageNodeSpec {
                    dependency: None,
                    id: "b".into(),
                    kind: "b".into(),
                    params: Default::default(),
                    label: "B".into(),
                    inputs: vec![PortSpec::required("in", PortType::PitchCurve)],
                    outputs: vec![
                        PortSpec::required("out", PortType::PitchCurve),
                        PortSpec::required("pcm", PortType::Waveform),
                    ],
                    supported_pins: vec![],
                },
            ],
            edges: vec![
                DagEdge {
                    from_stage: "a".into(),
                    from_port: "out".into(),
                    to_stage: "b".into(),
                    to_port: "in".into(),
                },
                DagEdge {
                    from_stage: "b".into(),
                    from_port: "out".into(),
                    to_stage: "a".into(),
                    to_port: "in".into(),
                },
            ],
            terminal_stage: "b".into(),
            terminal_port: "pcm".into(),
            seam: None,
        };
        assert!(cyclic.validate().is_err());

        let mismatch = DagSpec {
            stages: vec![
                StageNodeSpec {
                    dependency: None,
                    id: "a".into(),
                    kind: "a".into(),
                    params: Default::default(),
                    label: "A".into(),
                    inputs: vec![],
                    outputs: vec![PortSpec::required("out", PortType::Phonemes)],
                    supported_pins: vec![],
                },
                StageNodeSpec {
                    dependency: None,
                    id: "b".into(),
                    kind: "b".into(),
                    params: Default::default(),
                    label: "B".into(),
                    inputs: vec![PortSpec::required("in", PortType::PitchCurve)],
                    outputs: vec![PortSpec::required("pcm", PortType::Waveform)],
                    supported_pins: vec![],
                },
            ],
            edges: vec![DagEdge {
                from_stage: "a".into(),
                from_port: "out".into(),
                to_stage: "b".into(),
                to_port: "in".into(),
            }],
            terminal_stage: "b".into(),
            terminal_port: "pcm".into(),
            seam: None,
        };
        assert!(mismatch.validate().is_err());
    }

    #[test]
    fn registry_accepts_multiple_engine_adapters() {
        let mut registry = AdapterRegistry::new();
        registry
            .register(Arc::new(chimera::ChimeraAdapter::new()))
            .expect("chimera adapter dag must be valid");
        registry
            .register(Arc::new(DummyUtauAdapter))
            .expect("utau mock adapter dag must be valid");

        assert_eq!(registry.ids(), vec!["chimera.physical", "utau.dummy"]);
        let utau = registry.get("utau.dummy").expect("utau registered");
        let cancel = AtomicBool::new(false);
        let req = RenderRequest {
            graph: None,
            notes: vec![],
            tpqn: 480,
            bpm: 120.0,
            tempo_events: vec![],
            start_tick: 0,
            pitch_offsets: vec![],
            score_pitches: vec![],
            duration_overrides: vec![],
            extra_inputs: BTreeMap::new(),
        };
        let out = utau.render_waveform(&req, &cancel).expect("mock render");
        assert_eq!(out.sample_rate, 48_000);
        assert_eq!(out.channels, 1);
    }
}
