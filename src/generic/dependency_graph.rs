//! 以拓扑序编号的有向无环依赖图与保守影响传播。

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DependencyGraph {
    size: usize,
    parents: Vec<Vec<usize>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GraphError {
    SizeMismatch,
    InvalidParent { node: usize, parent: usize },
}

impl DependencyGraph {
    pub fn new(parents: Vec<Vec<usize>>) -> Result<Self, GraphError> {
        for (node, parents) in parents.iter().enumerate() {
            for &parent in parents {
                if parent >= node {
                    return Err(GraphError::InvalidParent { node, parent });
                }
            }
        }
        Ok(Self {
            size: parents.len(),
            parents,
        })
    }

    pub fn size(&self) -> usize {
        self.size
    }

    pub fn parents(&self, node: usize) -> Option<&[usize]> {
        self.parents.get(node).map(Vec::as_slice)
    }

    pub fn affected(&self, changed: impl Fn(usize) -> bool, node: usize) -> bool {
        self.affected_inner(&changed, node)
    }

    fn affected_inner(&self, changed: &dyn Fn(usize) -> bool, node: usize) -> bool {
        if node >= self.size {
            return false;
        }
        changed(node)
            || self.parents[node]
                .iter()
                .copied()
                .any(|parent| self.affected_inner(changed, parent))
    }

    pub fn upstream(&self, target: usize) -> Vec<usize> {
        (0..self.size)
            .filter(|&source| self.affected(|node| node == source, target))
            .collect()
    }

    pub fn downstream(&self, source: usize) -> Vec<usize> {
        (0..self.size)
            .filter(|&node| self.affected(|candidate| candidate == source, node))
            .collect()
    }

    /// 纯计算参考语义：每个节点只读取自己的输入和声明的父节点结果。
    pub fn evaluate<Input, Value: Clone>(
        &self,
        inputs: impl Fn(usize) -> Input,
        compute: impl Fn(usize, &Input, &[Value]) -> Value,
        node: usize,
    ) -> Value {
        evaluate_node(self, &inputs, &compute, node)
    }

    /// 按拓扑序单遍求值全部节点；共享子图只求值一次。
    pub fn evaluate_all<Input, Value: Clone>(
        &self,
        inputs: impl Fn(usize) -> Input,
        compute: impl Fn(usize, &Input, &[Value]) -> Value,
    ) -> Vec<Value> {
        let mut values: Vec<Value> = Vec::with_capacity(self.size);
        for node in 0..self.size {
            let input = inputs(node);
            let parent_values = self.parents[node]
                .iter()
                .map(|parent| values[*parent].clone())
                .collect::<Vec<_>>();
            values.push(compute(node, &input, &parent_values));
        }
        values
    }
}

fn evaluate_node<Input, Value: Clone>(
    graph: &DependencyGraph,
    inputs: &impl Fn(usize) -> Input,
    compute: &impl Fn(usize, &Input, &[Value]) -> Value,
    node: usize,
) -> Value {
    let input = inputs(node);
    let parents = graph.parents[node]
        .iter()
        .map(|parent| evaluate_node(graph, inputs, compute, *parent))
        .collect::<Vec<_>>();
    compute(node, &input, &parents)
}

/// `stages` 个计算阶段加一个最终结果节点；节点 `i > 0` 只依赖节点 `i - 1`。
pub fn stage_chain(stages: usize) -> DependencyGraph {
    let mut parents = vec![Vec::new(); stages + 1];
    for (node, entry) in parents.iter_mut().enumerate().skip(1) {
        entry.push(node - 1);
    }
    DependencyGraph {
        size: stages + 1,
        parents,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closure_excludes_independent_nodes_and_rejects_backward_edges() {
        let graph = DependencyGraph::new(vec![vec![], vec![], vec![0, 1], vec![]]).unwrap();
        assert_eq!(graph.upstream(2), [0, 1, 2]);
        assert_eq!(graph.downstream(0), [0, 2]);
        assert_eq!(graph.upstream(3), [3]);
        assert_eq!(
            DependencyGraph::new(vec![vec![0]]),
            Err(GraphError::InvalidParent { node: 0, parent: 0 })
        );
    }

    #[test]
    fn evaluate_all_agrees_with_recursive_evaluate_on_diamond() {
        let graph =
            DependencyGraph::new(vec![vec![], vec![0], vec![0], vec![1, 2], vec![]]).unwrap();
        let inputs = |node: usize| if node == 0 { 10 } else { node + 1 };
        let compute =
            |_node: usize, input: &usize, parents: &[usize]| input + parents.iter().sum::<usize>();
        let all = graph.evaluate_all(inputs, compute);
        let recursive = (0..graph.size())
            .map(|node| graph.evaluate(inputs, compute, node))
            .collect::<Vec<_>>();
        assert_eq!(all, vec![10, 12, 13, 29, 5]);
        assert_eq!(all, recursive);
    }

    #[test]
    fn stage_chain_only_depends_on_previous_node() {
        let chain = stage_chain(3);
        assert_eq!(chain.size(), 4);
        assert_eq!(chain.parents(0), Some(&[][..]));
        assert_eq!(chain.parents(1), Some(&[0][..]));
        assert_eq!(chain.parents(2), Some(&[1][..]));
        assert_eq!(chain.parents(3), Some(&[2][..]));
        assert_eq!(chain.downstream(1), [1, 2, 3]);
    }
}
