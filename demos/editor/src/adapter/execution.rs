use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};

use super::{DagEdge, DagSpec, PortType, StageNodeSpec};

pub mod runtime;
use runtime::{Cache, Entry, Overrides};

pub trait Artifact: Clone + Eq {
    fn port_type(&self) -> PortType;
}

pub trait Stage<Value: Artifact> {
    fn context(&self) -> Option<Value> {
        None
    }
    fn identity(&self) -> Identity;
    fn validate(&self, node: &StageNodeSpec) -> Result<(), String>;

    fn run(
        &self,
        node: &StageNodeSpec,
        inputs: &BTreeMap<&str, &Value>,
        cancel: &AtomicBool,
    ) -> Result<BTreeMap<String, Value>, String>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub version: String,
    pub resources: BTreeMap<String, String>,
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
}

pub struct Plan<'a, Value> {
    overrides: Overrides<Value>,
    steps: Vec<Step<'a, Value>>,
    target: (&'a str, &'a str),
}

impl DagSpec {
    pub fn compile<'a, Value: Artifact>(
        &'a self,
        target: Target<'a>,
        registry: &'a Registry<Value>,
    ) -> Result<Plan<'a, Value>, String> {
        self.compile_with(target, registry, Overrides::new())
    }

    fn compile_with<'a, Value: Artifact>(
        &'a self,
        target: Target<'a>,
        registry: &'a Registry<Value>,
        overrides: Overrides<Value>,
    ) -> Result<Plan<'a, Value>, String> {
        let order = self.topological_order()?;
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
        let mut needed = BTreeSet::new();
        if !overrides.contains_key(&(stage.to_owned(), port.to_owned())) {
            needed.insert(stage);
        }
        let mut steps = Vec::new();
        for node in order.into_iter().rev() {
            if !needed.contains(node.id.as_str()) {
                continue;
            }
            let edges = incoming.remove(node.id.as_str()).unwrap_or_default();
            for edge in &edges {
                if !overrides.contains_key(&(edge.from_stage.clone(), edge.from_port.clone())) {
                    needed.insert(edge.from_stage.as_str());
                }
            }
            let implementation = registry
                .get(&node.kind)
                .ok_or_else(|| format!("节点 {} 缺少实现: {}", node.id, node.kind))?;
            implementation
                .validate(node)
                .map_err(|error| format!("{}: {error}", node.id))?;
            steps.push(Step {
                node,
                implementation: implementation.as_ref(),
                incoming: edges,
            });
        }
        steps.reverse();
        Ok(Plan {
            overrides,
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
}

impl<Value: Artifact> Plan<'_, Value> {
    pub fn stages(&self) -> impl Iterator<Item = &str> {
        self.steps.iter().map(|step| step.node.id.as_str())
    }

    pub fn execute(&self, score: &Value, cancel: &AtomicBool) -> Execution<Value> {
        self.cached(score, cancel, &mut Cache::new())
    }

    pub(crate) fn cached(
        &self,
        score: &Value,
        cancel: &AtomicBool,
        cache: &mut Cache<Value>,
    ) -> Execution<Value> {
        let mut invoked = Vec::new();
        let mut fresh = Cache::new();
        let output = self.evaluate(score, cancel, &mut invoked, cache, &mut fresh);
        if output.is_ok() {
            cache.extend(fresh);
        }
        Execution { invoked, output }
    }

    fn evaluate(
        &self,
        score: &Value,
        cancel: &AtomicBool,
        invoked: &mut Vec<String>,
        cache: &Cache<Value>,
        fresh: &mut Cache<Value>,
    ) -> Result<Value, Failure> {
        let check = || {
            if cancel.load(Ordering::Acquire) {
                Err(Failure::Cancelled)
            } else {
                Ok(())
            }
        };
        let mut results = BTreeMap::<&str, BTreeMap<String, Value>>::new();
        for step in &self.steps {
            check()?;
            let node = step.node;
            let mut inputs = BTreeMap::new();
            for port in node.inputs.iter().filter(|port| port.from_request) {
                if score.port_type() != port.port_type {
                    return Err(Failure::Invalid(format!(
                        "请求类型不匹配: {}.{}",
                        node.id, port.name
                    )));
                }
                inputs.insert(port.name.as_str(), score);
            }
            for edge in &step.incoming {
                let value = self
                    .overrides
                    .get(&(edge.from_stage.clone(), edge.from_port.clone()))
                    .or_else(|| results.get(edge.from_stage.as_str())?.get(&edge.from_port))
                    .ok_or_else(|| {
                        Failure::Invalid(format!(
                            "缺少输出: {}.{}",
                            edge.from_stage, edge.from_port
                        ))
                    })?;
                inputs.insert(edge.to_port.as_str(), value);
            }
            let identity = step.implementation.identity();
            let context = step.implementation.context();
            if let Some(hit) = cache
                .get(&node.id)
                .filter(|entry| entry.context == context && entry.matches(node, &identity, &inputs))
            {
                results.insert(&node.id, hit.outputs.clone());
                continue;
            }
            invoked.push(node.id.clone());
            let result = step.implementation.run(node, &inputs, cancel);
            check()?;
            let outputs =
                result.map_err(|error| Failure::Invalid(format!("{}: {error}", node.id)))?;
            for (name, value) in &outputs {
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
                if port.required && !outputs.contains_key(&port.name) {
                    return Err(Failure::Invalid(format!(
                        "缺少输出: {}.{}",
                        node.id, port.name
                    )));
                }
            }
            fresh.insert(
                node.id.clone(),
                Entry {
                    context,
                    node: node.clone(),
                    identity,
                    inputs: inputs
                        .into_iter()
                        .map(|(key, value)| (key.to_owned(), value.clone()))
                        .collect(),
                    outputs: outputs.clone(),
                },
            );
            results.insert(&node.id, outputs);
        }
        let (stage, port) = self.target;
        check()?;
        if let Some(value) = self.overrides.get(&(stage.to_owned(), port.to_owned())) {
            return Ok(value.clone());
        }
        results
            .remove(stage)
            .and_then(|mut outputs| outputs.remove(port))
            .ok_or_else(|| Failure::Invalid(format!("缺少目标输出: {stage}.{port}")))
    }
}

#[cfg(test)]
mod tests;
