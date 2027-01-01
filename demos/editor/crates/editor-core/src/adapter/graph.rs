pub mod archive;

use std::sync::Arc;

use super::{DagEdge, DagSpec, ExtraValue, GraphBoundarySpec, StageNodeSpec};

#[derive(Clone, Debug)]
pub struct GraphInstance {
    current: Arc<DagSpec>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Edit {
    Add(StageNodeSpec),
    Remove(String),
    Replace(StageNodeSpec),
    Parameter {
        stage: String,
        key: String,
        value: Option<ExtraValue>,
    },
    Connect(DagEdge),
    Disconnect(DagEdge),
    Terminal {
        stage: String,
        port: String,
    },
    Seam(Option<GraphBoundarySpec>),
}

#[derive(Clone, Debug)]
pub struct ChangeSet {
    pub(super) base: Arc<DagSpec>,
    edits: Vec<Edit>,
}

impl ChangeSet {
    pub fn edits(&self) -> &[Edit] {
        &self.edits
    }

    pub fn replay(&self, target: &mut GraphInstance) -> Result<(), String> {
        if target.current != self.base {
            return Err("变更集与当前生成图基线不符".into());
        }
        target.commit(self.edits.clone())?;
        Ok(())
    }
}

impl DagSpec {
    pub fn instantiate(&self) -> Result<GraphInstance, String> {
        self.validate()?;
        Ok(GraphInstance {
            current: Arc::new(self.clone()),
        })
    }
}

impl GraphInstance {
    pub fn spec(&self) -> &DagSpec {
        &self.current
    }

    pub fn commit(&mut self, edits: Vec<Edit>) -> Result<Option<ChangeSet>, String> {
        let mut draft = self.spec().clone();
        let mut overlay_param_touched = std::collections::BTreeSet::new();
        for edit in &edits {
            if let Edit::Parameter { stage, key, .. } = edit
                && key == "mandarin_overlay"
            {
                overlay_param_touched.insert(stage.as_str());
            }
            edit.apply(&mut draft)?;
        }
        for node in &mut draft.stages {
            // 只对显式声明 mandarin_overlay 参数或被本次 Parameter 修改词表的节点派生同步 overlay
            // 资源哈希；无参节点上的显式 dependency 锁定保持原样，由 compile 的 Identity::verify 裁决。
            if node.kind == "chimera.phonemize"
                && (node.params.contains_key("mandarin_overlay")
                    || overlay_param_touched.contains(node.id.as_str()))
            {
                super::dependencies::sync_node_resources(node)?;
            }
        }
        draft.validate()?;
        if same_graph(self.spec(), &draft) {
            return Ok(None);
        }
        let base = std::mem::replace(&mut self.current, Arc::new(draft));
        Ok(Some(ChangeSet { base, edits }))
    }
}

fn same_graph(left: &DagSpec, right: &DagSpec) -> bool {
    fn ordered(graph: &DagSpec) -> (Vec<&StageNodeSpec>, Vec<&DagEdge>) {
        let mut stages: Vec<_> = graph.stages.iter().collect();
        stages.sort_unstable_by_key(|stage| &stage.id);
        let mut edges: Vec<_> = graph.edges.iter().collect();
        edges.sort_unstable();
        (stages, edges)
    }
    left.terminal_stage == right.terminal_stage
        && left.terminal_port == right.terminal_port
        && left.seam == right.seam
        && ordered(left) == ordered(right)
}

impl Edit {
    fn apply(&self, draft: &mut DagSpec) -> Result<(), String> {
        let index = |id: &str| {
            draft
                .stages
                .iter()
                .position(|stage| stage.id == id)
                .ok_or_else(|| format!("节点不存在: {id}"))
        };
        match self {
            Self::Add(node) => {
                if draft.stages.iter().any(|stage| stage.id == node.id) {
                    return Err(format!("节点已存在: {}", node.id));
                }
                draft.stages.push(node.clone());
            }
            Self::Remove(id) => {
                let position = index(id)?;
                draft.stages.remove(position);
                draft
                    .edges
                    .retain(|edge| edge.from_stage != *id && edge.to_stage != *id);
            }
            Self::Replace(node) => {
                let position = index(&node.id)?;
                draft.stages[position] = node.clone();
            }
            Self::Parameter { stage, key, value } => {
                let position = index(stage)?;
                let params = &mut draft.stages[position].params;
                if let Some(value) = value {
                    params.insert(key.clone(), value.clone());
                } else {
                    params.remove(key);
                }
            }
            Self::Connect(edge) => draft.edges.push(edge.clone()),
            Self::Disconnect(edge) => {
                let position = draft
                    .edges
                    .iter()
                    .position(|candidate| candidate == edge)
                    .ok_or_else(|| format!("连线不存在: {edge:?}"))?;
                draft.edges.remove(position);
            }
            Self::Terminal { stage, port } => {
                draft.terminal_stage = stage.clone();
                draft.terminal_port = port.clone();
            }
            Self::Seam(seam) => draft.seam = seam.clone(),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
