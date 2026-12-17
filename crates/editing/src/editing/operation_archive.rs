//! 跨 History 窗口保存可重放操作与来源信息。

use crate::history::{History, HistoryError, NodeId, NodeMap, TreeNode, lookup_node};

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct OperationArchive<S, C> {
    pub nodes: NodeMap<S, C>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Origin {
    ChangedAt(NodeId),
    Baseline(NodeId),
    Mismatch,
    Unavailable,
    Derived,
}

impl<S: Clone, C: Clone> OperationArchive<S, C> {
    pub fn revisit<E>(
        &self,
        history: &History<S, C>,
        node_id: NodeId,
        exec: impl Fn(&S, &C) -> Result<(S, C), E>,
    ) -> Result<S, HistoryError<E>> {
        if lookup_node(&self.nodes, node_id).is_some() {
            History {
                nodes: self.nodes.clone(),
                ..history.clone()
            }
            .state_at(node_id, exec)
        } else {
            history.state_at(node_id, exec)
        }
    }

    pub fn named(&self, label: &str) -> Vec<NodeId> {
        self.nodes
            .iter()
            .filter(|(_, node)| node.record.is_some() && node.label.as_deref() == Some(label))
            .map(|(node_id, _)| *node_id)
            .collect()
    }

    pub fn record(
        &self,
        before: &History<S, C>,
        after: &History<S, C>,
        command: &C,
        label: Option<String>,
    ) -> Self {
        let parent = before.cursor;
        let mut nodes = self.nodes.clone();
        if lookup_node(&nodes, parent).is_none() {
            nodes.insert(
                0,
                (
                    parent,
                    TreeNode {
                        parent: None,
                        record: None,
                        checkpoint: Some(before.present.clone()),
                        label: None,
                    },
                ),
            );
        }
        let committed = lookup_node(&after.nodes, after.cursor);
        let entry = TreeNode {
            parent: Some(parent),
            record: Some(
                committed
                    .and_then(|node| node.record.clone())
                    .unwrap_or_else(|| command.clone()),
            ),
            checkpoint: committed.and_then(|node| node.checkpoint.clone()),
            label,
        };
        nodes.insert(0, (after.cursor, entry));
        Self { nodes }
    }

    pub fn parent_of(&self, history: &History<S, C>, node_id: NodeId) -> Option<NodeId> {
        lookup_node(&self.nodes, node_id)
            .and_then(|node| node.parent)
            .or_else(|| lookup_node(&history.nodes, node_id).and_then(|node| node.parent))
    }

    pub fn descends_from(
        &self,
        history: &History<S, C>,
        ancestor: NodeId,
        node_id: NodeId,
    ) -> bool {
        let mut cursor = node_id;
        loop {
            if cursor == ancestor {
                return true;
            }
            let Some(parent) = self.parent_of(history, cursor) else {
                return false;
            };
            if parent >= cursor {
                return false;
            }
            cursor = parent;
        }
    }

    pub fn origin<E>(
        &self,
        history: &History<S, C>,
        probe: impl Fn(NodeId, &S) -> Option<bool>,
        node_id: NodeId,
        exec: impl Fn(&S, &C) -> Result<(S, C), E>,
    ) -> Origin {
        self.origin_inner(history, &probe, node_id, &exec)
    }

    fn origin_inner<E>(
        &self,
        history: &History<S, C>,
        probe: &impl Fn(NodeId, &S) -> Option<bool>,
        node_id: NodeId,
        exec: &impl Fn(&S, &C) -> Result<(S, C), E>,
    ) -> Origin {
        let state = match self.revisit(history, node_id, exec) {
            Ok(state) => state,
            Err(_) => return Origin::Unavailable,
        };
        match probe(node_id, &state) {
            None => Origin::Unavailable,
            Some(false) => Origin::Mismatch,
            Some(true) => match self.parent_of(history, node_id) {
                None => Origin::Baseline(node_id),
                Some(parent) if parent < node_id => {
                    match self.origin_inner(history, probe, parent, exec) {
                        Origin::Mismatch => Origin::ChangedAt(node_id),
                        result => result,
                    }
                }
                Some(_) => Origin::Unavailable,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add(state: &u64, command: &u64) -> Result<(u64, u64), String> {
        Ok((state + command, *command))
    }

    #[test]
    fn origin_classifies_changes_and_stops_at_invalid_parents() {
        let initial = History::<u64, u64>::new(0, 8, 20);
        let first = initial.run(add, &2, None, None).unwrap();
        let second = first.run(add, &3, None, None).unwrap();
        let empty = OperationArchive { nodes: Vec::new() };
        let archive = empty.record(&initial, &first, &2, Some("increase".to_owned()));
        let archive = archive.record(&first, &second, &3, Some("increase".to_owned()));

        assert_eq!(
            archive.origin(&second, |_, _| Some(true), 2, add),
            Origin::Baseline(0)
        );
        assert_eq!(
            archive.origin(&second, |node, _| Some(node != 1), 2, add),
            Origin::ChangedAt(2)
        );
        assert_eq!(
            archive.origin(&second, |_, _| Some(false), 2, add),
            Origin::Mismatch
        );
        assert_eq!(
            archive.origin(&second, |_, _| None, 2, add),
            Origin::Unavailable
        );

        let invalid = OperationArchive {
            nodes: vec![(
                2,
                TreeNode {
                    parent: Some(2),
                    record: Some(0),
                    checkpoint: Some(5),
                    label: None,
                },
            )],
        };
        assert!(!invalid.descends_from(&second, 0, 2));
        assert_eq!(
            invalid.origin(&second, |_, _| Some(true), 2, add),
            Origin::Unavailable
        );
    }
}
