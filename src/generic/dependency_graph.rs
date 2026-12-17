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
}
