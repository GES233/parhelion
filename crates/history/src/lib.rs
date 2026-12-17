#![forbid(unsafe_code)]

//! 泛型分支历史、稀疏 checkpoint、窗口压缩与精确重放。

pub type NodeId = u64;
pub type NodeMap<S, C> = Vec<(NodeId, TreeNode<S, C>)>;
pub type UndoTrace<S> = Vec<(NodeId, S)>;

pub const DEFAULT_CHECKPOINT_INTERVAL: NodeId = 100;
pub const DEFAULT_MAX_EDGES: NodeId = 5000;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TreeNode<S, C> {
    pub parent: Option<NodeId>,
    pub record: Option<C>,
    pub checkpoint: Option<S>,
    pub label: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HistoryError<E> {
    InvalidCheckpointInterval(NodeId),
    InvalidMaxEdges(NodeId),
    UnknownNode(NodeId),
    NothingToUndo,
    NothingToRedo,
    StalePin {
        pin: NodeId,
        current: NodeId,
    },
    ExecFailed(E),
    InvalidWindow {
        root_seq: NodeId,
        cursor: NodeId,
        seq: NodeId,
    },
    NonDenseWindow {
        root_seq: NodeId,
        seq: NodeId,
    },
    DuplicateNodeId(NodeId),
    MissingRootCheckpoint(NodeId),
    InvalidRootRecord(NodeId),
    InvalidParent {
        node: NodeId,
        parent: NodeId,
    },
    MissingEdgeRecord(NodeId),
    MaterializeFailed(NodeId),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct History<S, C> {
    pub nodes: NodeMap<S, C>,
    pub cursor: NodeId,
    pub seq: NodeId,
    pub root_seq: NodeId,
    pub present: S,
    pub checkpoint_interval: NodeId,
    pub max_edges: NodeId,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HistorySnapshot<S, C> {
    pub nodes: NodeMap<S, C>,
    pub cursor: NodeId,
    pub seq: NodeId,
    pub root_seq: NodeId,
    pub checkpoint_interval: NodeId,
    pub max_edges: NodeId,
}

pub fn lookup_node<S, C>(
    nodes: &[(NodeId, TreeNode<S, C>)],
    node_id: NodeId,
) -> Option<&TreeNode<S, C>> {
    nodes
        .iter()
        .find(|(id, _)| *id == node_id)
        .map(|(_, node)| node)
}

/// 更新首个匹配键；不存在时追加，保留关联表原有顺序。
pub fn put_node<S: Clone, C: Clone>(
    nodes: &NodeMap<S, C>,
    node_id: NodeId,
    node: TreeNode<S, C>,
) -> NodeMap<S, C> {
    let mut result = nodes.clone();
    if let Some((_, current)) = result.iter_mut().find(|(id, _)| *id == node_id) {
        *current = node;
    } else {
        result.push((node_id, node));
    }
    result
}

pub fn drop_before<S: Clone, C: Clone>(nodes: &NodeMap<S, C>, base: NodeId) -> NodeMap<S, C> {
    nodes
        .iter()
        .filter(|(id, _)| *id >= base)
        .cloned()
        .collect()
}

/// 沿严格递减的父链寻找 checkpoint，再逆序重放已解析命令。
pub fn materialize_at<S: Clone, C, E>(
    nodes: &NodeMap<S, C>,
    node_id: NodeId,
    exec: impl Fn(&S, &C) -> Result<(S, C), E>,
) -> Option<S> {
    let mut cursor = node_id;
    let mut commands = Vec::new();
    loop {
        let node = lookup_node(nodes, cursor)?;
        if let Some(checkpoint) = &node.checkpoint {
            let mut state = checkpoint.clone();
            for command in commands.into_iter().rev() {
                state = exec(&state, command).ok()?.0;
            }
            return Some(state);
        }
        let parent = node.parent?;
        let command = node.record.as_ref()?;
        if parent >= cursor {
            return None;
        }
        commands.push(command);
        cursor = parent;
    }
}

pub fn replay_steps_at<S, C>(nodes: &NodeMap<S, C>, node_id: NodeId) -> Option<NodeId> {
    let mut cursor = node_id;
    let mut steps = 0;
    loop {
        let node = lookup_node(nodes, cursor)?;
        if node.checkpoint.is_some() {
            return Some(steps);
        }
        let parent = node.parent?;
        if parent >= cursor {
            return None;
        }
        steps += 1;
        cursor = parent;
    }
}

fn fix_frontier_one<S: Clone, C: Clone, E>(
    nodes: &NodeMap<S, C>,
    new_base: NodeId,
    node_id: NodeId,
    exec: &impl Fn(&S, &C) -> Result<(S, C), E>,
) -> NodeMap<S, C> {
    let Some(node) = lookup_node(nodes, node_id).cloned() else {
        return nodes.clone();
    };
    let is_frontier = node.parent.is_none_or(|parent| parent < new_base);
    if !is_frontier {
        return nodes.clone();
    }
    let checkpoint = match node.checkpoint {
        Some(state) => Some(state),
        None => materialize_at(nodes, node_id, exec),
    };
    put_node(
        nodes,
        node_id,
        TreeNode {
            parent: None,
            record: None,
            checkpoint,
            label: node.label,
        },
    )
}

impl<S: Clone, C: Clone> History<S, C> {
    pub fn new(present: S, checkpoint_interval: NodeId, max_edges: NodeId) -> Self {
        Self {
            nodes: vec![(
                0,
                TreeNode {
                    parent: None,
                    record: None,
                    checkpoint: Some(present.clone()),
                    label: None,
                },
            )],
            cursor: 0,
            seq: 0,
            root_seq: 0,
            present,
            checkpoint_interval,
            max_edges,
        }
    }

    pub fn new_checked<E>(
        present: S,
        checkpoint_interval: NodeId,
        max_edges: NodeId,
    ) -> Result<Self, HistoryError<E>> {
        if checkpoint_interval == 0 {
            Err(HistoryError::InvalidCheckpointInterval(checkpoint_interval))
        } else if max_edges == 0 {
            Err(HistoryError::InvalidMaxEdges(max_edges))
        } else {
            Ok(Self::new(present, checkpoint_interval, max_edges))
        }
    }

    pub fn current(&self) -> (S, NodeId) {
        (self.present.clone(), self.cursor)
    }

    pub fn to_snapshot(&self) -> HistorySnapshot<S, C> {
        HistorySnapshot {
            nodes: self.nodes.clone(),
            cursor: self.cursor,
            seq: self.seq,
            root_seq: self.root_seq,
            checkpoint_interval: self.checkpoint_interval,
            max_edges: self.max_edges,
        }
    }

    pub fn state_at<E>(
        &self,
        node_id: NodeId,
        exec: impl Fn(&S, &C) -> Result<(S, C), E>,
    ) -> Result<S, HistoryError<E>> {
        if lookup_node(&self.nodes, node_id).is_none() {
            return Err(HistoryError::UnknownNode(node_id));
        }
        materialize_at(&self.nodes, node_id, exec).ok_or(HistoryError::MaterializeFailed(node_id))
    }

    pub fn commit_raw(&self, command: C, new_present: S, label: Option<String>) -> Self {
        let new_seq = self.seq + 1;
        let mut nodes = self.nodes.clone();
        if self.cursor != self.seq
            && let Some(current) = lookup_node(&nodes, self.cursor).cloned()
        {
            let checkpoint = current.checkpoint.or_else(|| Some(self.present.clone()));
            nodes = put_node(
                &nodes,
                self.cursor,
                TreeNode {
                    checkpoint,
                    ..current
                },
            );
        }
        let checkpoint = if self.checkpoint_interval != 0 && new_seq % self.checkpoint_interval == 0
        {
            Some(new_present.clone())
        } else {
            None
        };
        nodes = put_node(
            &nodes,
            new_seq,
            TreeNode {
                parent: Some(self.cursor),
                record: Some(command),
                checkpoint,
                label,
            },
        );
        Self {
            nodes,
            cursor: new_seq,
            seq: new_seq,
            present: new_present,
            ..self.clone()
        }
    }

    pub fn squash<E>(&self, exec: impl Fn(&S, &C) -> Result<(S, C), E>) -> Self {
        if self.seq - self.root_seq <= self.max_edges {
            return self.clone();
        }
        let new_base = self.seq - self.max_edges + 1;
        let mut nodes = self.nodes.clone();
        for node_id in new_base..=self.seq {
            nodes = fix_frontier_one(&nodes, new_base, node_id, &exec);
        }
        Self {
            nodes: drop_before(&nodes, new_base),
            root_seq: new_base,
            ..self.clone()
        }
    }

    pub fn commit<E>(
        &self,
        command: C,
        new_present: S,
        label: Option<String>,
        exec: impl Fn(&S, &C) -> Result<(S, C), E>,
    ) -> Self {
        self.commit_raw(command, new_present, label).squash(exec)
    }

    pub fn check_pin<E>(&self, pin: Option<NodeId>) -> Result<(), HistoryError<E>> {
        match pin {
            None => Ok(()),
            Some(pin) if pin == self.cursor => Ok(()),
            Some(pin) => Err(HistoryError::StalePin {
                pin,
                current: self.cursor,
            }),
        }
    }

    pub fn run<E>(
        &self,
        exec: impl Fn(&S, &C) -> Result<(S, C), E>,
        command: &C,
        pin: Option<NodeId>,
        label: Option<String>,
    ) -> Result<Self, HistoryError<E>> {
        self.check_pin(pin)?;
        let (new_present, resolved) =
            exec(&self.present, command).map_err(HistoryError::ExecFailed)?;
        Ok(self.commit(resolved, new_present, label, exec))
    }

    pub fn move_cursor<E>(
        &self,
        target: NodeId,
        exec: impl Fn(&S, &C) -> Result<(S, C), E>,
    ) -> Result<Self, HistoryError<E>> {
        let present = materialize_at(&self.nodes, target, exec)
            .ok_or(HistoryError::MaterializeFailed(target))?;
        Ok(Self {
            cursor: target,
            present,
            ..self.clone()
        })
    }

    pub fn undo<E>(
        &self,
        exec: impl Fn(&S, &C) -> Result<(S, C), E>,
    ) -> Result<Self, HistoryError<E>> {
        if self.cursor > self.root_seq {
            self.move_cursor(self.cursor - 1, exec)
        } else {
            Err(HistoryError::NothingToUndo)
        }
    }

    pub fn redo<E>(
        &self,
        exec: impl Fn(&S, &C) -> Result<(S, C), E>,
    ) -> Result<Self, HistoryError<E>> {
        if self.cursor < self.seq {
            self.move_cursor(self.cursor + 1, exec)
        } else {
            Err(HistoryError::NothingToRedo)
        }
    }

    pub fn undo_sweep<E>(
        &self,
        count: NodeId,
        exec: impl Fn(&S, &C) -> Result<(S, C), E>,
    ) -> Result<(Self, UndoTrace<S>), HistoryError<E>> {
        let mut history = self.clone();
        let mut trace = vec![(history.cursor, history.present.clone())];
        for _ in 0..count {
            history = history.undo(&exec)?;
            trace.push((history.cursor, history.present.clone()));
        }
        Ok((history, trace))
    }
}

impl<S: Clone, C: Clone> HistorySnapshot<S, C> {
    pub fn restore<E>(
        &self,
        exec: impl Fn(&S, &C) -> Result<(S, C), E>,
    ) -> Result<History<S, C>, HistoryError<E>> {
        if self.checkpoint_interval == 0 {
            return Err(HistoryError::InvalidCheckpointInterval(
                self.checkpoint_interval,
            ));
        }
        if self.max_edges == 0 {
            return Err(HistoryError::InvalidMaxEdges(self.max_edges));
        }
        if !(self.root_seq <= self.cursor && self.cursor <= self.seq) {
            return Err(HistoryError::InvalidWindow {
                root_seq: self.root_seq,
                cursor: self.cursor,
                seq: self.seq,
            });
        }
        for (index, (node_id, _)) in self.nodes.iter().enumerate() {
            if lookup_node(&self.nodes[index + 1..], *node_id).is_some() {
                return Err(HistoryError::DuplicateNodeId(*node_id));
            }
        }
        if self
            .nodes
            .iter()
            .any(|(node_id, _)| *node_id < self.root_seq || *node_id > self.seq)
        {
            return Err(HistoryError::NonDenseWindow {
                root_seq: self.root_seq,
                seq: self.seq,
            });
        }
        for node_id in self.root_seq..=self.seq {
            let Some(node) = lookup_node(&self.nodes, node_id) else {
                return Err(HistoryError::NonDenseWindow {
                    root_seq: self.root_seq,
                    seq: self.seq,
                });
            };
            match node.parent {
                None => {
                    if node.checkpoint.is_none() {
                        return Err(HistoryError::MissingRootCheckpoint(node_id));
                    }
                    if node.record.is_some() {
                        return Err(HistoryError::InvalidRootRecord(node_id));
                    }
                }
                Some(parent) => {
                    if parent < self.root_seq || parent >= node_id {
                        return Err(HistoryError::InvalidParent {
                            node: node_id,
                            parent,
                        });
                    }
                    if node.record.is_none() {
                        return Err(HistoryError::MissingEdgeRecord(node_id));
                    }
                }
            }
        }
        let present = materialize_at(&self.nodes, self.cursor, exec)
            .ok_or(HistoryError::MaterializeFailed(self.cursor))?;
        Ok(History {
            nodes: self.nodes.clone(),
            cursor: self.cursor,
            seq: self.seq,
            root_seq: self.root_seq,
            present,
            checkpoint_interval: self.checkpoint_interval,
            max_edges: self.max_edges,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn add(state: &u64, command: &u64) -> Result<(u64, u64), String> {
        Ok((state + command, *command))
    }

    fn checkpoint_node(checkpoint: u64) -> TreeNode<u64, u64> {
        TreeNode {
            parent: None,
            record: None,
            checkpoint: Some(checkpoint),
            label: None,
        }
    }

    fn assert_replay_invariants(history: &History<u64, u64>) {
        assert_eq!(history.state_at(history.cursor, add), Ok(history.present));
        assert_eq!(
            history.nodes.len() as u64,
            history.seq - history.root_seq + 1
        );
        for node_id in history.root_seq..=history.seq {
            assert!(history.state_at(node_id, add).is_ok());
            let steps = replay_steps_at(&history.nodes, node_id).unwrap();
            assert!(steps <= node_id % history.checkpoint_interval);
        }
    }

    #[test]
    fn node_map_update_preserves_order_and_unrelated_entries() {
        let nodes = vec![
            (2, checkpoint_node(20)),
            (1, checkpoint_node(10)),
            (2, checkpoint_node(30)),
        ];
        let updated = put_node(&nodes, 2, checkpoint_node(99));
        assert_eq!(updated.len(), 3);
        assert_eq!(updated[0], (2, checkpoint_node(99)));
        assert_eq!(updated[1], nodes[1]);
        assert_eq!(updated[2], nodes[2]);

        let appended = put_node(&updated, 3, checkpoint_node(40));
        assert_eq!(appended.len(), 4);
        assert_eq!(appended[3], (3, checkpoint_node(40)));
    }

    #[test]
    fn branch_and_squash_preserve_general_replay_invariants() {
        let mut history = History::<u64, u64>::new(0, 3, 4);
        for command in [1, 2, 3, 4] {
            history = history.run(add, &command, None, None).unwrap();
        }
        for _ in 0..3 {
            history = history.undo(add).unwrap();
        }
        history = history.run(add, &9, None, None).unwrap();
        history = history.run(add, &5, None, None).unwrap();
        history = history.undo(add).unwrap();
        history = history.redo(add).unwrap();

        assert!(history.root_seq > 0);
        assert_replay_invariants(&history);
        assert_eq!(history.to_snapshot().restore(add), Ok(history));
    }

    #[test]
    fn malformed_parent_or_record_fails_materialization_without_fuel() {
        let nodes = vec![
            (0, checkpoint_node(0)),
            (
                2,
                TreeNode {
                    parent: Some(2),
                    record: Some(1),
                    checkpoint: None,
                    label: None,
                },
            ),
        ];
        assert_eq!(materialize_at(&nodes, 2, add), None);
        assert_eq!(replay_steps_at(&nodes, 2), None);

        let missing_record = put_node(
            &nodes,
            3,
            TreeNode {
                parent: Some(0),
                record: None,
                checkpoint: None,
                label: None,
            },
        );
        assert_eq!(materialize_at(&missing_record, 3, add), None);
    }

    #[test]
    fn stale_pin_and_exec_failure_do_not_write_history() {
        let history = History::<u64, u64>::new(0, 3, 10);
        let original = history.clone();
        let calls = Cell::new(0);

        let stale = history.run(
            |state, command| {
                calls.set(calls.get() + 1);
                add(state, command)
            },
            &1,
            Some(1),
            None,
        );
        assert_eq!(stale, Err(HistoryError::StalePin { pin: 1, current: 0 }));
        assert_eq!(calls.get(), 0);

        let failed = history.run(
            |_, _| {
                calls.set(calls.get() + 1);
                Err("forced")
            },
            &1,
            None,
            None,
        );
        assert_eq!(failed, Err(HistoryError::ExecFailed("forced")));
        assert_eq!(calls.get(), 1);
        assert_eq!(history, original);
    }
}
