//! 多阶段计算链。
//!
//! 将任意固定数量的计算阶段与最终结果节点组成 `0 → 1 → … → stages` 的 DAG。
//! 每个阶段独立投影事实、产生候选并执行验证门禁；最终结果也是显式节点。

#![allow(clippy::type_complexity)]

use super::{
    artifact::{Candidate, Verified},
    computation_view::ComputationView,
    dependency_graph::{DependencyGraph, stage_chain},
};

/// 节点在 DAG 中的输出：要么是通过门禁的已验证产物，要么是被拒绝的问题列表。
pub type StageOutcome<Value, Issue> = Result<Verified<Value>, Vec<Issue>>;

/// 多阶段计算规约：每个节点独立声明事实投影、候选生成与验证门禁。
pub struct StageSpec<Context, Facts, Value, Issue> {
    pub stages: usize,
    pub project: Box<dyn Fn(&Context, usize) -> Facts>,
    pub produce:
        Box<dyn Fn(usize, &Facts, &[StageOutcome<Value, Issue>]) -> Candidate<Value, Issue>>,
    pub check: Box<dyn Fn(usize, &Value) -> Vec<Issue>>,
}

impl<Context, Facts, Value: Clone, Issue: Clone> StageSpec<Context, Facts, Value, Issue> {
    pub fn new(
        stages: usize,
        project: impl Fn(&Context, usize) -> Facts + 'static,
        produce: impl Fn(usize, &Facts, &[StageOutcome<Value, Issue>]) -> Candidate<Value, Issue>
        + 'static,
        check: impl Fn(usize, &Value) -> Vec<Issue> + 'static,
    ) -> Self {
        Self {
            stages,
            project: Box::new(project),
            produce: Box::new(produce),
            check: Box::new(check),
        }
    }

    pub fn step(
        &self,
        node: usize,
        facts: &Facts,
        parents: &[StageOutcome<Value, Issue>],
    ) -> StageOutcome<Value, Issue> {
        let candidate = (self.produce)(node, facts, parents);
        let check = &self.check;
        candidate.verify(|value| check(node, value))
    }

    /// 将阶段规约直接视为计算视图；事实变化即可驱动保守失效传播。
    pub fn view(&self) -> ComputationView<'_, Context, Facts, StageOutcome<Value, Issue>> {
        ComputationView::new(
            stage_chain(self.stages),
            |context, node| (self.project)(context, node),
            |node, facts, parents| self.step(node, facts, parents),
        )
    }

    /// 读取完整上下文的宿主节点函数。
    pub fn host(
        &self,
        node: usize,
        context: &Context,
        parents: &[StageOutcome<Value, Issue>],
    ) -> StageOutcome<Value, Issue> {
        let facts = (self.project)(context, node);
        self.step(node, &facts, parents)
    }

    /// 顺序参考语义：不经过图求值器，直接沿链递归。
    pub fn run(&self, context: &Context, node: usize) -> StageOutcome<Value, Issue> {
        if node > 0 {
            let previous = self.run(context, node - 1);
            self.host(node, context, &[previous])
        } else {
            self.host(0, context, &[])
        }
    }

    /// 查询最终 `Result` 节点。
    pub fn result(&self, context: &Context) -> StageOutcome<Value, Issue> {
        let graph = stage_chain(self.stages);
        graph.evaluate(
            |_| (),
            |node, (), parents| self.host(node, context, parents),
            self.stages,
        )
    }
}

/// 方便按 `DependencyGraph::stage_chain` 的命名访问。
pub fn stage_graph(stages: usize) -> DependencyGraph {
    stage_chain(stages)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> StageSpec<u64, u64, u64, String> {
        StageSpec::new(
            2,
            |context: &u64, node| {
                if node == 0 {
                    *context
                } else if node == 1 {
                    2
                } else {
                    3
                }
            },
            |node, facts, parents: &[StageOutcome<u64, String>]| {
                let base = parents
                    .first()
                    .and_then(|parent| parent.as_ref().ok())
                    .map_or(0, |verified| verified.value);
                Candidate {
                    value: if node == 0 { *facts } else { base * facts },
                    issues: Vec::new(),
                }
            },
            |_node, _value| Vec::new(),
        )
    }

    #[test]
    fn sequential_run_and_dag_view_agree_on_every_node() {
        let spec = spec();
        let view = spec.view();
        for node in 0..=spec.stages {
            assert_eq!(view.run(&3, node), spec.run(&3, node));
        }
        assert_eq!(spec.run(&3, 0), Ok(Verified { value: 3 }));
        assert_eq!(spec.run(&3, 1), Ok(Verified { value: 6 }));
        assert_eq!(spec.run(&3, 2), Ok(Verified { value: 18 }));
        assert_eq!(spec.result(&3), spec.run(&3, 2));
    }

    #[test]
    fn view_changed_only_where_projected_facts_differ() {
        let spec = spec();
        let view = spec.view();
        assert!(view.changed(&3, &4, 0));
        assert!(!view.changed(&3, &4, 1));
        assert!(!view.changed(&3, &4, 2));
    }
}
