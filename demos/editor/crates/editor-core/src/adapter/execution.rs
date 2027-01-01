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

/// 按输出端口组织的有序端口干预栈：同一输出端口上可按确定顺序叠加多条 `Merge`
///（或首条 `Override` 后接多条 `Merge`）；非首位出现 `Override` 会在编译期显式拒绝。
#[derive(Clone)]
pub struct PortInterventions<Value> {
    by_port: BTreeMap<Address, Vec<PortIntervention<Value>>>,
}

impl<Value> Default for PortInterventions<Value> {
    fn default() -> Self {
        Self::new()
    }
}

impl<Value> PortInterventions<Value> {
    pub fn new() -> Self {
        Self {
            by_port: BTreeMap::new(),
        }
    }

    /// 按确定顺序向目标输出端口追加一条干预。
    pub fn push(&mut self, address: Address, intervention: PortIntervention<Value>) {
        self.by_port.entry(address).or_default().push(intervention);
    }

    /// 写入单条端口干预（替换该端口已有栈）。
    pub fn insert(&mut self, address: Address, intervention: PortIntervention<Value>) {
        self.by_port.insert(address, vec![intervention]);
    }

    pub fn is_empty(&self) -> bool {
        self.by_port.values().all(Vec::is_empty)
    }

    pub fn get(&self, address: &Address) -> Option<&[PortIntervention<Value>]> {
        self.by_port
            .get(address)
            .filter(|stack| !stack.is_empty())
            .map(Vec::as_slice)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&Address, &[PortIntervention<Value>])> {
        self.by_port
            .iter()
            .filter(|(_, stack)| !stack.is_empty())
            .map(|(address, stack)| (address, stack.as_slice()))
    }
}

impl<Value> From<BTreeMap<Address, PortIntervention<Value>>> for PortInterventions<Value> {
    fn from(map: BTreeMap<Address, PortIntervention<Value>>) -> Self {
        let mut out = Self::new();
        for (address, intervention) in map {
            out.insert(address, intervention);
        }
        out
    }
}

fn stack_uses_inner<Value>(stack: &[PortIntervention<Value>]) -> bool {
    stack.first().is_none_or(PortIntervention::uses_inner)
}

fn apply_port_stack<Value: Artifact>(
    node_id: &str,
    port_name: &str,
    declared: &PortType,
    initial: Option<Value>,
    stack: &[PortIntervention<Value>],
) -> Result<Value, Failure> {
    let mut current = initial;
    for intervention in stack {
        match intervention {
            PortIntervention::Override { value, .. } => {
                if value.port_type() != *declared {
                    return Err(Failure::Invalid(format!(
                        "干预值类型 {:?} 与端口 {node_id}.{port_name} 声明类型 {:?} 不符",
                        value.port_type(),
                        declared
                    )));
                }
                current = Some(value.clone());
            }
            PortIntervention::Merge { apply, .. } => {
                let inner = current.as_ref().ok_or_else(|| {
                    Failure::Invalid(format!("缺少干预输入: {node_id}.{port_name}"))
                })?;
                let merged = apply(inner).map_err(Failure::Invalid)?;
                if merged.port_type() != *declared {
                    return Err(Failure::Invalid(format!(
                        "端口干预合并结果类型 {:?} 与 {node_id}.{port_name} 声明 {:?} 不符",
                        merged.port_type(),
                        declared
                    )));
                }
                current = Some(merged);
            }
        }
    }
    current.ok_or_else(|| Failure::Invalid(format!("缺少干预输出: {node_id}.{port_name}")))
}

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
    port_types: BTreeMap<Address, PortType>,
    steps: Vec<Step<'a, Value>>,
    target: (&'a str, &'a str),
}

/// 局部子图观测求值结果：同时提供干预前原始切面（`inner`）与干预后生效切面（`effective`），
/// 既服务于上游通道 pin（`OutputPin`）的底料核对，也服务于只读 UI 观测探针。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortEvaluation<Value> {
    pub effective: Value,
    pub inner: Option<Value>,
    pub port_outputs: BTreeMap<Address, Value>,
    pub inner_port_outputs: BTreeMap<Address, Value>,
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

    /// 探针/底料观测入口：只求值到目标输出端口 `(node, port)` 所在子图（可带端口干预），
    /// 同时返回干预前原始切面（`inner`）与干预后生效切面（`effective`）。纯内存计算，不进历史。
    pub fn evaluate_port<Value: Artifact>(
        &self,
        target: (&str, &str),
        score: &Value,
        registry: &Registry<Value>,
        interventions: PortInterventions<Value>,
        cache: &mut Cache<Value>,
        cancel: &AtomicBool,
    ) -> Result<PortEvaluation<Value>, Failure> {
        let (node, port) = target;
        let plan = self
            .compile_intervened(Target::Output(node, port), registry, interventions)
            .map_err(Failure::Invalid)?;
        let run = plan.cached(score, cancel, cache);
        let effective = run.output?;
        let inner = run
            .inner_port_outputs
            .get(&(node.to_owned(), port.to_owned()))
            .cloned();
        Ok(PortEvaluation {
            effective,
            inner,
            port_outputs: run.port_outputs,
            inner_port_outputs: run.inner_port_outputs,
        })
    }

    fn compile_with<'a, Value: Artifact>(
        &'a self,
        target: Target<'a>,
        registry: &'a Registry<Value>,
        interventions: PortInterventions<Value>,
    ) -> Result<Plan<'a, Value>, String> {
        let order = self.topological_order()?;
        let mut port_types = BTreeMap::new();
        for ((node_id, port_name), stack) in interventions.iter() {
            let port = self
                .stages
                .iter()
                .find(|node| node.id == *node_id)
                .and_then(|node| node.outputs.iter().find(|p| p.name == *port_name))
                .ok_or_else(|| format!("干预目标输出不存在: {node_id}.{port_name}"))?;
            port_types.insert((node_id.clone(), port_name.clone()), port.port_type.clone());
            for (idx, intervention) in stack.iter().enumerate() {
                if intervention.key().trim().is_empty() {
                    return Err(format!("干预缓存键不能为空: {node_id}.{port_name}"));
                }
                if idx > 0 && matches!(intervention, PortIntervention::Override { .. }) {
                    return Err(format!(
                        "端口 {node_id}.{port_name} 存在冲突的非首位 Override 干预"
                    ));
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
                .is_some_and(|stack| !stack_uses_inner(stack))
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
            port_types,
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
    /// 本次成功执行实际参与计算的节点干预前原始输出端口值（纯 Override 短路未运行的端口不在此表）。
    pub inner_port_outputs: BTreeMap<Address, Value>,
}

struct StepOutputs<Value> {
    inner: BTreeMap<String, BTreeMap<String, Value>>,
    effective: BTreeMap<String, BTreeMap<String, Value>>,
}

struct EvaluatedRun<Value> {
    output: Result<Value, Failure>,
    port_outputs: BTreeMap<Address, Value>,
    inner_port_outputs: BTreeMap<Address, Value>,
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
        let evaluated = self.evaluate(score, cancel, &mut invoked, cache, &mut fresh);
        if evaluated.output.is_ok() {
            cache.extend(fresh);
        } else {
            return Execution {
                invoked,
                output: evaluated.output,
                port_outputs: BTreeMap::new(),
                inner_port_outputs: BTreeMap::new(),
            };
        }
        Execution {
            invoked,
            output: evaluated.output,
            port_outputs: evaluated.port_outputs,
            inner_port_outputs: evaluated.inner_port_outputs,
        }
    }

    fn node_interventions<'b>(
        &'b self,
        node_id: &str,
    ) -> Vec<(&'b str, &'b [PortIntervention<Value>])> {
        let mut list: Vec<_> = self
            .interventions
            .iter()
            .filter(|((id, _), _)| id == node_id)
            .map(|((_, port), stack)| (port.as_str(), stack))
            .collect();
        list.sort_by_key(|(port, _)| *port);
        list
    }

    fn node_intervention_key(&self, node_id: &str) -> String {
        let parts: Vec<String> = self
            .node_interventions(node_id)
            .into_iter()
            .map(|(port, stack)| {
                let chain: Vec<String> = stack
                    .iter()
                    .map(|item| {
                        let key = item.key();
                        format!("{}:{key}", key.len())
                    })
                    .collect();
                format!("{port}=[{}]", chain.join(","))
            })
            .collect();
        parts.join(";")
    }

    fn apply_node_interventions(
        &self,
        node: &StageNodeSpec,
        mut outputs: BTreeMap<String, Value>,
    ) -> Result<BTreeMap<String, Value>, Failure> {
        for (port_name, stack) in self.node_interventions(&node.id) {
            let declared = node
                .outputs
                .iter()
                .find(|p| p.name == port_name)
                .expect("干预端口已在编译期校验");
            let initial = outputs.get(port_name).cloned();
            let result =
                apply_port_stack(&node.id, port_name, &declared.port_type, initial, stack)?;
            outputs.insert(port_name.to_owned(), result);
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
    ) -> EvaluatedRun<Value> {
        match self.run_steps(score, cancel, invoked, cache, fresh) {
            Ok(StepOutputs { inner, effective }) => {
                let flat: BTreeMap<Address, Value> = effective
                    .into_iter()
                    .flat_map(|(node_id, ports)| {
                        ports
                            .into_iter()
                            .map(move |(port_name, value)| ((node_id.clone(), port_name), value))
                    })
                    .collect();
                let flat_inner: BTreeMap<Address, Value> = inner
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
                EvaluatedRun {
                    output,
                    port_outputs: flat,
                    inner_port_outputs: flat_inner,
                }
            }
            Err(error) => EvaluatedRun {
                output: Err(error),
                port_outputs: BTreeMap::new(),
                inner_port_outputs: BTreeMap::new(),
            },
        }
    }

    fn run_steps(
        &self,
        score: &Value,
        cancel: &AtomicBool,
        invoked: &mut Vec<String>,
        cache: &Cache<Value>,
        fresh: &mut Cache<Value>,
    ) -> Result<StepOutputs<Value>, Failure> {
        let check = || {
            if cancel.load(Ordering::Acquire) {
                Err(Failure::Cancelled)
            } else {
                Ok(())
            }
        };
        let mut inner_map = BTreeMap::<String, BTreeMap<String, Value>>::new();
        let mut effective = BTreeMap::<String, BTreeMap<String, Value>>::new();
        for ((node_id, port_name), stack) in self.interventions.iter() {
            if !stack_uses_inner(stack) {
                let declared = self
                    .port_types
                    .get(&(node_id.clone(), port_name.clone()))
                    .expect("干预端口已在编译期校验");
                let value = apply_port_stack(node_id, port_name, declared, None, stack)?;
                effective
                    .entry(node_id.clone())
                    .or_default()
                    .insert(port_name.clone(), value);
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
                        .is_some_and(|stack| !stack_uses_inner(stack))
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
                    .map(|hit| (hit.inner_outputs.clone(), hit.outputs.clone()))
            };
            if let Some((inner_outputs, outputs)) = effective_hit {
                inner_map.insert(node.id.clone(), inner_outputs);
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
                inner_map.insert(node.id.clone(), inner_outputs.clone());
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
            inner_map.insert(node.id.clone(), inner_outputs.clone());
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
        Ok(StepOutputs {
            inner: inner_map,
            effective,
        })
    }
}

#[cfg(test)]
mod tests;
