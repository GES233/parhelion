#![allow(dead_code)]

//! 可插拔的声学 DAG Adapter 契约。
//!
//! 任何语音合成引擎（Chimera 物理建模、DiffSinger 神经声码器、UTAU 拼接合成等）
//! 都可以实现 [`AcousticAdapter`]：
//! 1. 通过 [`DagSpec`] 声明自身的 Stage DAG 拓扑、各节点输入/输出端口类型与支持的 Pin 通道；
//! 2. 通过 [`ExtraInputSpec`] 声明自身所需的额外输入/旋钮（如音色体格、唱法、气声、flags 等）；
//! 3. 最终统一汇流输出为定采样率 PCM 波形（[`WaveformOutput`]），交给通用的混音与播放层。

pub mod chimera;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use parhelion_app::{CurvePoint, NoteView, PinKind};

/// DAG 节点之间传递的端口数据类型。
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub enum PortType {
    /// 乐谱音符序列与时间轴（tick / BPM / TPQN）。
    Score,
    /// 音素序列与音系切分。
    Phonemes,
    /// 音素时长规划与声学时间投影。
    DurationPlan,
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
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PortSpec {
    pub name: String,
    pub port_type: PortType,
    pub required: bool,
}

impl PortSpec {
    pub fn required(name: impl Into<String>, port_type: PortType) -> Self {
        Self {
            name: name.into(),
            port_type,
            required: true,
        }
    }

    pub fn optional(name: impl Into<String>, port_type: PortType) -> Self {
        Self {
            name: name.into(),
            port_type,
            required: false,
        }
    }
}

/// 额外输入/旋钮的值类型。
#[derive(Clone, Debug, PartialEq)]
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
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StageNodeSpec {
    pub id: String,
    pub label: String,
    pub inputs: Vec<PortSpec>,
    pub outputs: Vec<PortSpec>,
    pub supported_pins: Vec<PinKind>,
}

/// DAG 中连接上游输出端口到下游输入端口的有向边。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DagEdge {
    pub from_stage: String,
    pub from_port: String,
    pub to_stage: String,
    pub to_port: String,
}

/// 完整的声学处理 DAG 拓扑声明。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DagSpec {
    pub stages: Vec<StageNodeSpec>,
    pub edges: Vec<DagEdge>,
    pub terminal_stage: String,
    pub terminal_port: String,
}

impl DagSpec {
    /// 校验 DAG 合法性：
    /// - 节点 ID 唯一；
    /// - 所有边引用已存在的节点与端口，且端口类型完全匹配；
    /// - 拓扑无环；
    /// - 终端输出端口必须存在且类型为 [`PortType::Waveform`]。
    pub fn validate(&self) -> Result<(), String> {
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

            adj.entry(edge.from_stage.as_str())
                .or_default()
                .push(edge.to_stage.as_str());
            if let Some(deg) = indegree.get_mut(edge.to_stage.as_str()) {
                *deg += 1;
            }
        }

        // Kahn 拓扑排序检测环。
        let mut queue: Vec<&str> = indegree
            .iter()
            .filter_map(|(&id, &deg)| (deg == 0).then_some(id))
            .collect();
        let mut visited = HashSet::new();
        while let Some(node) = queue.pop() {
            visited.insert(node);
            if let Some(neighbors) = adj.get(node) {
                for &next in neighbors {
                    if let Some(deg) = indegree.get_mut(next) {
                        *deg -= 1;
                        if *deg == 0 {
                            queue.push(next);
                        }
                    }
                }
            }
        }

        if visited.len() != self.stages.len() {
            return Err("DAG 存在环路，无法拓扑执行".into());
        }

        Ok(())
    }
}

/// 引擎无关的渲染请求。
#[derive(Clone, Debug)]
pub struct RenderRequest {
    pub notes: Vec<NoteView>,
    pub tpqn: u64,
    /// 本次渲染的实际 BPM（工程速度 × 试听倍率）。
    pub bpm: f64,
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
    fn voicebank_digest(&self) -> String;
    fn phonology_digest(&self) -> String;
    fn render_waveform(
        &self,
        request: &RenderRequest,
        cancel: &AtomicBool,
    ) -> Result<WaveformOutput, String>;
}

/// 运行时 Adapter 注册表：支持同时挂载 Chimera、DiffSinger、UTAU 等多个后端。
#[derive(Default)]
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

    pub fn ids(&self) -> Vec<&'static str> {
        self.adapters.keys().copied().collect()
    }
}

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
                        id: "resampler".into(),
                        label: "Resampler".into(),
                        inputs: vec![
                            PortSpec::required("score", PortType::Score),
                            PortSpec::optional("flags", PortType::ExtraControl("flags".into())),
                        ],
                        outputs: vec![PortSpec::required("grains", PortType::AcousticFeatures)],
                        supported_pins: vec![PinKind::PitchOffset],
                    },
                    StageNodeSpec {
                        id: "wavtool".into(),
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

        fn voicebank_digest(&self) -> String {
            "utau.mock.vb.v1".into()
        }

        fn phonology_digest(&self) -> String {
            "utau.mock.oto.v1".into()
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
                    id: "a".into(),
                    label: "A".into(),
                    inputs: vec![PortSpec::required("in", PortType::PitchCurve)],
                    outputs: vec![PortSpec::required("out", PortType::PitchCurve)],
                    supported_pins: vec![],
                },
                StageNodeSpec {
                    id: "b".into(),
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
        };
        assert!(cyclic.validate().is_err());

        let mismatch = DagSpec {
            stages: vec![
                StageNodeSpec {
                    id: "a".into(),
                    label: "A".into(),
                    inputs: vec![],
                    outputs: vec![PortSpec::required("out", PortType::Phonemes)],
                    supported_pins: vec![],
                },
                StageNodeSpec {
                    id: "b".into(),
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
            notes: vec![],
            tpqn: 480,
            bpm: 120.0,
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
