//! 上下文到计算事实的投影。
//!
//! `compute` 只能读取投影事实和父节点成果；版本与随机性若影响结果，
//! 也须显式提供。

#![allow(clippy::type_complexity)]

use super::dependency_graph::DependencyGraph;

/// 一个上下文投影视图；图、事实投影与计算函数都作为显式数据提供。
pub struct ComputationView<'a, Context, Facts, Value> {
    pub graph: DependencyGraph,
    pub project: Box<dyn Fn(&Context, usize) -> Facts + 'a>,
    pub compute: Box<dyn Fn(usize, &Facts, &[Value]) -> Value + 'a>,
}

impl<'a, Context, Facts, Value> ComputationView<'a, Context, Facts, Value> {
    pub fn new(
        graph: DependencyGraph,
        project: impl Fn(&Context, usize) -> Facts + 'a,
        compute: impl Fn(usize, &Facts, &[Value]) -> Value + 'a,
    ) -> Self {
        Self {
            graph,
            project: Box::new(project),
            compute: Box::new(compute),
        }
    }

    /// 某节点的投影事实在两次上下文之间是否直接变化。
    pub fn changed(&self, before: &Context, after: &Context, node: usize) -> bool
    where
        Facts: PartialEq,
    {
        (self.project)(before, node) != (self.project)(after, node)
    }

    /// 经依赖图求值某节点。
    pub fn run(&self, context: &Context, node: usize) -> Value
    where
        Value: Clone,
    {
        self.graph.evaluate(
            |node| (self.project)(context, node),
            |node, facts, parents| (self.compute)(node, facts, parents),
            node,
        )
    }
}
