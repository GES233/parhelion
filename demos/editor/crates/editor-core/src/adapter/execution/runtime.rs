use super::*;
use crate::adapter::graph::{ChangeSet, Edit, GraphInstance};
use parhelion_generic::pin_binding::{Decision, Evidence, inspect_aligned};

pub type Address = (String, String);
pub type Cache<Value> = BTreeMap<String, Entry<Value>>;

#[derive(Clone)]
pub struct Entry<Value> {
    pub context: Option<Value>,
    pub node: StageNodeSpec,
    pub identity: Identity,
    pub inputs: BTreeMap<String, Value>,
    /// 未叠加节点端口干预的原始产物，供干预变化时复用内部计算结果。
    pub inner_outputs: BTreeMap<String, Value>,
    /// 叠加本节点端口干预后的生效产物（下游缓存键输入与实际消费值）。
    pub outputs: BTreeMap<String, Value>,
    pub intervention_key: String,
}

impl<Value: Artifact> Entry<Value> {
    pub fn matches(
        &self,
        node: &StageNodeSpec,
        identity: &Identity,
        inputs: &BTreeMap<&str, &Value>,
    ) -> bool {
        self.node == *node
            && self.identity == *identity
            && self.inputs.len() == inputs.len()
            && inputs
                .iter()
                .all(|(name, value)| self.inputs.get(*name) == Some(*value))
    }
}

struct Intervention<Value> {
    expected: Value,
    replacement: Value,
    evidence: Option<Evidence<Address, Value, String>>,
}

pub struct Runtime<Value: Artifact> {
    graph: GraphInstance,
    score: Value,
    registry: Registry<Value>,
    pins: BTreeMap<Address, Intervention<Value>>,
    cache: Cache<Value>,
}

impl<Value: Artifact> Runtime<Value> {
    pub fn new(graph: GraphInstance, score: Value, registry: Registry<Value>) -> Self {
        Self {
            graph,
            score,
            registry,
            pins: BTreeMap::new(),
            cache: Cache::new(),
        }
    }

    pub fn clear_cache(&mut self) {
        self.cache.clear();
    }

    pub fn spec(&self) -> &DagSpec {
        self.graph.spec()
    }

    pub fn attach(
        &mut self,
        address: Address,
        expected: Value,
        replacement: Value,
    ) -> Result<(), String> {
        if self.pins.contains_key(&address) {
            return Err(format!("已有覆盖: {address:?}"));
        }
        let port = self
            .spec()
            .stages
            .iter()
            .find(|node| node.id == address.0)
            .and_then(|node| node.outputs.iter().find(|port| port.name == address.1));
        if !port.is_some_and(|port| {
            port.port_type == expected.port_type() && port.port_type == replacement.port_type()
        }) {
            return Err(format!("覆盖端口不存在或类型不匹配: {address:?}"));
        }
        self.pins.insert(
            address,
            Intervention {
                expected,
                replacement,
                evidence: None,
            },
        );
        Ok(())
    }

    pub fn detach(&mut self, address: &Address) -> bool {
        self.pins.remove(address).is_some()
    }

    pub fn review(&self, address: &Address) -> Result<Option<Decision<Address>>, String> {
        self.pins
            .get(address)
            .map(|pin| pin.evidence.as_ref().map(Evidence::decision))
            .ok_or_else(|| format!("无覆盖: {address:?}"))
    }

    fn invalidate(&mut self, mut affected: BTreeSet<String>) -> BTreeSet<String> {
        let spec = self.graph.spec();
        for node in spec.topological_order().expect("validated graph") {
            if spec
                .edges
                .iter()
                .any(|edge| edge.to_stage == node.id && affected.contains(&edge.from_stage))
            {
                affected.insert(node.id.clone());
            }
        }
        for (address, pin) in &mut self.pins {
            if affected.contains(&address.0) {
                pin.evidence = None;
            }
        }
        affected
    }

    pub fn set_score(&mut self, score: Value) -> BTreeSet<String> {
        if self.score == score {
            return BTreeSet::new();
        }
        self.score = score;
        let roots = self
            .spec()
            .stages
            .iter()
            .filter(|node| node.inputs.iter().any(|port| port.from_request))
            .map(|node| node.id.clone())
            .collect();
        self.invalidate(roots)
    }

    pub fn commit(
        &mut self,
        edits: Vec<Edit>,
    ) -> Result<Option<(ChangeSet, BTreeSet<String>)>, String> {
        let Some(change) = self.graph.commit(edits)? else {
            return Ok(None);
        };
        let mut roots = BTreeSet::new();
        for edit in change.edits() {
            match edit {
                Edit::Add(node) | Edit::Replace(node) => {
                    roots.insert(node.id.clone());
                }
                Edit::Remove(id) | Edit::Parameter { stage: id, .. } => {
                    roots.insert(id.clone());
                }
                Edit::Connect(edge) | Edit::Disconnect(edge) => {
                    roots.insert(edge.to_stage.clone());
                }
                Edit::Terminal { .. } | Edit::Seam(_) => (),
            }
        }
        for edge in &change.base.edges {
            if !self.spec().edges.contains(edge) {
                roots.insert(edge.to_stage.clone());
            }
        }
        Ok(Some((change, self.invalidate(roots))))
    }

    pub fn check(
        &mut self,
        address: &Address,
        cancel: &AtomicBool,
    ) -> Result<Decision<Address>, Failure> {
        let pin = self
            .pins
            .get_mut(address)
            .ok_or_else(|| Failure::Invalid(format!("无覆盖: {address:?}")))?;
        pin.evidence = None;
        let plan = self
            .graph
            .spec()
            .compile(Target::Output(&address.0, &address.1), &self.registry)
            .map_err(Failure::Invalid)?;
        let observed = plan.cached(&self.score, cancel, &mut self.cache).output?;
        Ok(Self::assess(pin, address, observed))
    }

    fn assess(
        pin: &mut Intervention<Value>,
        address: &Address,
        observed: Value,
    ) -> Decision<Address> {
        let evidence = inspect_aligned(
            address.clone(),
            address.clone(),
            pin.expected.clone(),
            observed,
            Value::eq,
            || Ok(()),
        );
        let decision = evidence.decision();
        pin.evidence = Some(evidence);
        decision
    }

    pub fn render_raw(
        &mut self,
        target: Target<'_>,
        cancel: &AtomicBool,
    ) -> Result<Execution<Value>, String> {
        let plan = self.graph.spec().compile(target, &self.registry)?;
        let run = plan.cached(&self.score, cancel, &mut self.cache);
        if run.output.is_ok() {
            let evaluated: BTreeSet<_> = plan.stages().collect();
            for (address, pin) in &mut self.pins {
                if evaluated.contains(address.0.as_str())
                    && let Some(value) = self.cache[&address.0].outputs.get(&address.1)
                {
                    Self::assess(pin, address, value.clone());
                }
            }
        }
        Ok(run)
    }

    pub fn preview(&mut self, cancel: &AtomicBool) -> Result<Execution<Value>, String> {
        let mut overrides = PortInterventions::new();
        for (address, pin) in &self.pins {
            if pin
                .evidence
                .as_ref()
                .is_some_and(|evidence| evidence.decision() != Decision::Accepted)
            {
                return Err(format!("覆盖需要重新绑定: {address:?}"));
            }
            if !self.spec().stages.iter().any(|node| {
                node.id == address.0
                    && node.outputs.iter().any(|port| {
                        port.name == address.1 && port.port_type == pin.replacement.port_type()
                    })
            }) {
                return Err(format!("覆盖目标已变更: {address:?}"));
            }
            let key = format!(
                "override:{}:{}:{:?}",
                address.0,
                address.1,
                pin.replacement.port_type()
            );
            overrides.insert(
                address.clone(),
                PortIntervention::override_value(key, pin.replacement.clone()),
            );
        }
        let plan =
            self.graph
                .spec()
                .compile_intervened(Target::Terminal, &self.registry, overrides)?;
        Ok(plan.cached(&self.score, cancel, &mut self.cache))
    }
}
