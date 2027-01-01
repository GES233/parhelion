use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};

use super::{DagEdge, DagSpec, PortType, StageNodeSpec};

pub mod runtime;
pub use runtime::Address;
use runtime::{Cache, Entry};
use std::sync::Arc;

pub type MergeFn<Value> = Arc<dyn Fn(&Value) -> Result<Value, String> + Send + Sync>;

#[derive(Clone)]
pub enum PortIntervention<Value> {
    Override { key: String, value: Value },
    Merge { key: String, apply: MergeFn<Value> },
}

impl<Value> PortIntervention<Value> {
    pub fn override_value(key: impl Into<String>, value: Value) -> Self {
        Self::Override {
            key: key.into(),
            value,
        }
    }

    pub fn merge(key: impl Into<String>, apply: MergeFn<Value>) -> Self {
        Self::Merge {
            key: key.into(),
            apply,
        }
    }

    pub fn key(&self) -> &str {
        match self {
            Self::Override { key, .. } | Self::Merge { key, .. } => key,
        }
    }

    pub fn uses_inner(&self) -> bool {
        matches!(self, Self::Merge { .. })
    }
}

pub type PortInterventions<Value> = BTreeMap<Address, PortIntervention<Value>>;

pub trait Artifact: Clone + Eq {
    fn port_type(&self) -> PortType;
}

pub trait Stage<Value: Artifact> {
    fn context(&self) -> Option<Value> {
        None
    }
    fn identity(&self) -> Identity;
    /// Hosts must report the identity of the resources actually loaded for execution.
    fn verified_identity(&self) -> Result<Identity, String> {
        Ok(self.identity())
    }
    /// 节点级已验证资源身份：默认回退到算子级 `verified_identity`；资源随节点参数变化的算子
    /// （如 `chimera.phonemize` 的 `mandarin_overlay` 词表）必须按实际加载内容报告身份。
    fn verified_identity_for(&self, _node: &StageNodeSpec) -> Result<Identity, String> {
        self.verified_identity()
    }
    fn validate(&self, node: &StageNodeSpec) -> Result<(), String>;

    fn run(
        &self,
        node: &StageNodeSpec,
        inputs: &BTreeMap<&str, &Value>,
        cancel: &AtomicBool,
    ) -> Result<BTreeMap<String, Value>, String>;
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub version: String,
    pub resources: BTreeMap<String, String>,
}

impl Identity {
    pub fn validate(&self) -> Result<(), String> {
        if self.version.trim().is_empty()
            || self
                .resources
                .iter()
                .any(|(key, value)| key.trim().is_empty() || value.trim().is_empty())
        {
            return Err("依赖缺少版本或资源内容摘要".into());
        }
        Ok(())
    }

    fn verify(&self, node: &StageNodeSpec) -> Result<(), String> {
        self.validate()?;
        let expected = node
            .dependency
            .as_ref()
            .ok_or_else(|| format!("节点 {} 缺少依赖锁定信息，请显式选择已安装依赖", node.id))?;
        if expected != self {
            return Err(format!(
                "节点 {} ({}) 依赖不匹配：工程要求 {:?}，已安装 {:?}",
                node.id, node.kind, expected, self
            ));
        }
        Ok(())
    }
}

pub type Registry<Value> = BTreeMap<String, Box<dyn Stage<Value>>>;

pub enum Target<'a> {
    Terminal,
    Output(&'a str, &'a str),
}

struct Step<'a, Value> {
    node: &'a StageNodeSpec,
    implementation: &'a dyn Stage<Value>,
    incoming: Vec<&'a DagEdge>,
    identity: Identity,
}

pub struct Plan<'a, Value> {
    interventions: PortInterventions<Value>,
    steps: Vec<Step<'a, Value>>,
    target: (&'a str, &'a str),
}

impl DagSpec {
    pub fn compile<'a, Value: Artifact>(
        &'a self,
        target: Target<'a>,
        registry: &'a Registry<Value>,
    ) -> Result<Plan<'a, Value>, String> {
        self.compile_with(target, registry, PortInterventions::new())
    }

    pub fn compile_intervened<'a, Value: Artifact>(
        &'a self,
        target: Target<'a>,
        registry: &'a Registry<Value>,
        interventions: PortInterventions<Value>,
    ) -> Result<Plan<'a, Value>, String> {
        self.compile_with(target, registry, interventions)
    }

    /// 探针观测入口：只求值到目标输出端口 `(node, port)` 所在子图（可带端口干预），
    /// 返回目标产物与本次实际参与计算的端口产物表。纯内存计算，不进入历史、不碰主音频输出。
    pub fn evaluate_port<Value: Artifact>(
        &self,
        target: (&str, &str),
        score: &Value,
        registry: &Registry<Value>,
        interventions: PortInterventions<Value>,
        cache: &mut Cache<Value>,
        cancel: &AtomicBool,
    ) -> Result<(Value, BTreeMap<Address, Value>), Failure> {
        let (node, port) = target;
        let plan = self
            .compile_intervened(Target::Output(node, port), registry, interventions)
            .map_err(Failure::Invalid)?;
        let run = plan.cached(score, cancel, cache);
        let value = run.output?;
        Ok((value, run.port_outputs))
    }

    fn compile_with<'a, Value: Artifact>(
        &'a self,
        target: Target<'a>,
        registry: &'a Registry<Value>,
        interventions: PortInterventions<Value>,
    ) -> Result<Plan<'a, Value>, String> {
        let order = self.topological_order()?;
        for ((node_id, port_name), intervention) in &interventions {
            let port = self
                .stages
                .iter()
                .find(|node| node.id == *node_id)
                .and_then(|node| node.outputs.iter().find(|p| p.name == *port_name))
                .ok_or_else(|| format!("干预目标输出不存在: {node_id}.{port_name}"))?;
            if intervention.key().trim().is_empty() {
                return Err(format!("干预缓存键不能为空: {node_id}.{port_name}"));
            }
            if let PortIntervention::Override { value, .. } = intervention
                && value.port_type() != port.port_type
            {
                return Err(format!(
                    "干预值类型 {:?} 与端口 {}.{} 声明类型 {:?} 不符",
                    value.port_type(),
                    node_id,
                    port_name,
                    port.port_type
                ));
            }
        }
        let (stage, port) = match target {
            Target::Terminal => (self.terminal_stage.as_str(), self.terminal_port.as_str()),
            Target::Output(stage, port) => (stage, port),
        };
        if !order
            .iter()
            .any(|node| node.id == stage && node.outputs.iter().any(|output| output.name == port))
        {
            return Err(format!("目标输出不存在: {stage}.{port}"));
        }
        let mut incoming = BTreeMap::<&str, Vec<&DagEdge>>::new();
        for edge in &self.edges {
            incoming.entry(&edge.to_stage).or_default().push(edge);
        }
        let short_circuits = |node_id: &str, port_name: &str| {
            interventions
                .get(&(node_id.to_owned(), port_name.to_owned()))
                .is_some_and(|intervention| !intervention.uses_inner())
        };
        let mut needed = BTreeSet::new();
        if !short_circuits(stage, port) {
            needed.insert(stage);
        }
        let mut steps = Vec::new();
        for node in order.into_iter().rev() {
            if !needed.contains(node.id.as_str()) {
                continue;
            }
            let edges = incoming.remove(node.id.as_str()).unwrap_or_default();
            for edge in &edges {
                if !short_circuits(&edge.from_stage, &edge.from_port) {
                    needed.insert(edge.from_stage.as_str());
                }
            }
            let implementation = registry
                .get(&node.kind)
                .ok_or_else(|| format!("节点 {} 缺少实现: {}", node.id, node.kind))?;
            implementation
                .validate(node)
                .map_err(|error| format!("{}: {error}", node.id))?;
            let identity = implementation
                .verified_identity_for(node)
                .map_err(|error| format!("{}: {error}", node.id))?;
            identity.verify(node)?;
            steps.push(Step {
                node,
                implementation: implementation.as_ref(),
                incoming: edges,
                identity,
            });
        }
        steps.reverse();
        Ok(Plan {
            interventions,
            steps,
            target: (stage, port),
        })
    }
}

#[derive(Debug, PartialEq)]
pub enum Failure {
    Cancelled,
    Invalid(String),
}

#[derive(Debug)]
pub struct Execution<Value> {
    pub invoked: Vec<String>,
    pub output: Result<Value, Failure>,
    /// 本次成功执行实际参与计算的节点输出端口值（已应用端口干预后的生效值）。
    pub port_outputs: BTreeMap<Address, Value>,
}

impl<Value: Artifact> Plan<'_, Value> {
    pub fn stages(&self) -> impl Iterator<Item = &str> {
        self.steps.iter().map(|step| step.node.id.as_str())
    }

    pub fn execute(&self, score: &Value, cancel: &AtomicBool) -> Execution<Value> {
        self.cached(score, cancel, &mut Cache::new())
    }

    pub fn cached(
        &self,
        score: &Value,
        cancel: &AtomicBool,
        cache: &mut Cache<Value>,
    ) -> Execution<Value> {
        let mut invoked = Vec::new();
        let mut fresh = Cache::new();
        let (output, port_outputs) = self.evaluate(score, cancel, &mut invoked, cache, &mut fresh);
        if output.is_ok() {
            cache.extend(fresh);
        } else {
            return Execution {
                invoked,
                output,
                port_outputs: BTreeMap::new(),
            };
        }
        Execution {
            invoked,
            output,
            port_outputs,
        }
    }

    fn node_interventions<'b>(
        &'b self,
        node_id: &str,
    ) -> Vec<(&'b str, &'b PortIntervention<Value>)> {
        let mut list: Vec<_> = self
            .interventions
            .iter()
            .filter(|((id, _), _)| id == node_id)
            .map(|((_, port), intervention)| (port.as_str(), intervention))
            .collect();
        list.sort_by_key(|(port, _)| *port);
        list
    }

    fn node_intervention_key(&self, node_id: &str) -> String {
        let parts: Vec<String> = self
            .node_interventions(node_id)
            .into_iter()
            .map(|(port, intervention)| format!("{port}={}", intervention.key()))
            .collect();
        parts.join(";")
    }

    fn apply_node_interventions(
        &self,
        node: &StageNodeSpec,
        mut outputs: BTreeMap<String, Value>,
    ) -> Result<BTreeMap<String, Value>, Failure> {
        for (port_name, intervention) in self.node_interventions(&node.id) {
            match intervention {
                PortIntervention::Override { value, .. } => {
                    outputs.insert(port_name.to_owned(), value.clone());
                }
                PortIntervention::Merge { apply, .. } => {
                    let inner = outputs.get(port_name).ok_or_else(|| {
                        Failure::Invalid(format!("缺少干预输入: {}.{}", node.id, port_name))
                    })?;
                    let merged = apply(inner).map_err(Failure::Invalid)?;
                    let declared = node
                        .outputs
                        .iter()
                        .find(|p| p.name == port_name)
                        .expect("干预端口已在编译期校验");
                    if merged.port_type() != declared.port_type {
                        return Err(Failure::Invalid(format!(
                            "端口干预合并结果类型 {:?} 与 {}.{} 声明 {:?} 不符",
                            merged.port_type(),
                            node.id,
                            port_name,
                            declared.port_type
                        )));
                    }
                    outputs.insert(port_name.to_owned(), merged);
                }
            }
        }
        Ok(outputs)
    }

    fn evaluate(
        &self,
        score: &Value,
        cancel: &AtomicBool,
        invoked: &mut Vec<String>,
        cache: &Cache<Value>,
        fresh: &mut Cache<Value>,
    ) -> (Result<Value, Failure>, BTreeMap<Address, Value>) {
        match self.run_steps(score, cancel, invoked, cache, fresh) {
            Ok(effective) => {
                let flat: BTreeMap<Address, Value> = effective
                    .into_iter()
                    .flat_map(|(node_id, ports)| {
                        ports
                            .into_iter()
                            .map(move |(port_name, value)| ((node_id.clone(), port_name), value))
                    })
                    .collect();
                let (stage, port) = self.target;
                let output = flat
                    .get(&(stage.to_owned(), port.to_owned()))
                    .cloned()
                    .ok_or_else(|| Failure::Invalid(format!("缺少目标输出: {stage}.{port}")));
                (output, flat)
            }
            Err(error) => (Err(error), BTreeMap::new()),
        }
    }

    fn run_steps(
        &self,
        score: &Value,
        cancel: &AtomicBool,
        invoked: &mut Vec<String>,
        cache: &Cache<Value>,
        fresh: &mut Cache<Value>,
    ) -> Result<BTreeMap<String, BTreeMap<String, Value>>, Failure> {
        let check = || {
            if cancel.load(Ordering::Acquire) {
                Err(Failure::Cancelled)
            } else {
                Ok(())
            }
        };
        let mut effective = BTreeMap::<String, BTreeMap<String, Value>>::new();
        for ((node_id, port_name), intervention) in &self.interventions {
            if let PortIntervention::Override { value, .. } = intervention {
                effective
                    .entry(node_id.clone())
                    .or_default()
                    .insert(port_name.clone(), value.clone());
            }
        }
        // Recheck before cache lookup or any stage runs: plans may outlive host resource changes.
        for step in &self.steps {
            check()?;
            let actual = step
                .implementation
                .verified_identity_for(step.node)
                .map_err(Failure::Invalid)?;
            actual.verify(step.node).map_err(Failure::Invalid)?;
            if actual != step.identity {
                return Err(Failure::Invalid(format!(
                    "{}: 执行依赖在编译后发生变化",
                    step.node.id
                )));
            }
        }
        for step in &self.steps {
            check()?;
            let node = step.node;
            let all_outputs_overridden = !node.outputs.is_empty()
                && node.outputs.iter().all(|port| {
                    self.interventions
                        .get(&(node.id.clone(), port.name.clone()))
                        .is_some_and(|intervention| !intervention.uses_inner())
                });
            if all_outputs_overridden {
                continue;
            }
            let mut inputs_owned = BTreeMap::<String, Value>::new();
            for port in node.inputs.iter().filter(|port| port.from_request) {
                if score.port_type() != port.port_type {
                    return Err(Failure::Invalid(format!(
                        "请求类型不匹配: {}.{}",
                        node.id, port.name
                    )));
                }
                inputs_owned.insert(port.name.clone(), score.clone());
            }
            for edge in &step.incoming {
                let value = effective
                    .get(&edge.from_stage)
                    .and_then(|ports| ports.get(&edge.from_port))
                    .cloned()
                    .ok_or_else(|| {
                        Failure::Invalid(format!(
                            "缺少输出: {}.{}",
                            edge.from_stage, edge.from_port
                        ))
                    })?;
                inputs_owned.insert(edge.to_port.clone(), value);
            }
            let identity = step.identity.clone();
            let context = step.implementation.context();
            let intervention_key = self.node_intervention_key(&node.id);
            let effective_hit = {
                let inputs_refs: BTreeMap<&str, &Value> = inputs_owned
                    .iter()
                    .map(|(name, value)| (name.as_str(), value))
                    .collect();
                cache
                    .get(&node.id)
                    .filter(|entry| {
                        entry.context == context
                            && entry.intervention_key == intervention_key
                            && entry.matches(node, &identity, &inputs_refs)
                    })
                    .map(|hit| hit.outputs.clone())
            };
            if let Some(outputs) = effective_hit {
                effective.insert(node.id.clone(), outputs);
                continue;
            }
            let cached_inner = {
                let inputs_refs: BTreeMap<&str, &Value> = inputs_owned
                    .iter()
                    .map(|(name, value)| (name.as_str(), value))
                    .collect();
                cache
                    .get(&node.id)
                    .filter(|entry| {
                        entry.context == context && entry.matches(node, &identity, &inputs_refs)
                    })
                    .map(|hit| hit.inner_outputs.clone())
            };
            if let Some(inner_outputs) = cached_inner {
                let outputs = self.apply_node_interventions(node, inner_outputs.clone())?;
                fresh.insert(
                    node.id.clone(),
                    Entry {
                        context,
                        node: node.clone(),
                        identity,
                        inputs: inputs_owned,
                        inner_outputs,
                        outputs: outputs.clone(),
                        intervention_key,
                    },
                );
                effective.insert(node.id.clone(), outputs);
                continue;
            }
            check()?;
            invoked.push(node.id.clone());
            let inner_outputs = {
                let inputs_refs: BTreeMap<&str, &Value> = inputs_owned
                    .iter()
                    .map(|(name, value)| (name.as_str(), value))
                    .collect();
                let result = step.implementation.run(node, &inputs_refs, cancel);
                check()?;
                result.map_err(|error| Failure::Invalid(format!("{}: {error}", node.id)))?
            };
            for (name, value) in &inner_outputs {
                if !node
                    .outputs
                    .iter()
                    .any(|port| port.name == *name && port.port_type == value.port_type())
                {
                    return Err(Failure::Invalid(format!(
                        "未声明的输出或类型错误: {}.{name}",
                        node.id
                    )));
                }
            }
            for port in &node.outputs {
                if port.required && !inner_outputs.contains_key(&port.name) {
                    return Err(Failure::Invalid(format!(
                        "缺少输出: {}.{}",
                        node.id, port.name
                    )));
                }
            }
            let outputs = self.apply_node_interventions(node, inner_outputs.clone())?;
            fresh.insert(
                node.id.clone(),
                Entry {
                    context,
                    node: node.clone(),
                    identity,
                    inputs: inputs_owned,
                    inner_outputs,
                    outputs: outputs.clone(),
                    intervention_key,
                },
            );
            effective.insert(node.id.clone(), outputs);
        }
        check()?;
        Ok(effective)
    }
}

#[cfg(test)]
mod tests;
