//! 计算依赖与意图适用性的异质实例；图仅为算例，不定义任何合成阶段。

use num_bigint::BigInt;

use crate::{
    generic::{computation_view::ComputationView, dependency_graph::DependencyGraph},
    instances::{body_model::ExplicitState, score_adapter::State as ScoreState},
    pitch::Pitch,
    temporal::coord::Coord,
};

/// 0 → 1，加一个独立节点 2。
pub fn graph() -> DependencyGraph {
    DependencyGraph::new(vec![Vec::new(), vec![0], Vec::new()])
        .expect("computation example graph is acyclic")
}

/// drive 是计算事实，capacity 是另一独立计算的事实；annotation 不被读取。
pub fn body_view() -> ComputationView<'static, ExplicitState, u64, u64> {
    ComputationView::new(
        graph(),
        |state: &ExplicitState, node| {
            if node == 0 {
                state.body.drive
            } else if node == 2 {
                state.body.capacity
            } else {
                0
            }
        },
        |_node, fact: &u64, parents: &[u64]| fact + parents.iter().sum::<u64>(),
    )
}

/// 身份检查不钉音高；此计算读取音高，歌词长度只是独立计算的示例。
pub fn score_view() -> ComputationView<'static, ScoreState, Coord, Coord> {
    ComputationView::new(
        graph(),
        |state: &ScoreState, node| {
            if node == 0 {
                match &state.note.pitch {
                    Pitch::Midi(semitones) | Pitch::Ratio(semitones) => semitones.clone(),
                }
            } else if node == 2 {
                Coord::from_integer(BigInt::from(
                    state.note.lyric.as_deref().unwrap_or("").chars().count(),
                ))
            } else {
                Coord::from_integer(BigInt::from(0))
            }
        },
        |_node, fact: &Coord, parents: &[Coord]| {
            parents.iter().fold(fact.clone(), |sum, value| sum + value)
        },
    )
}

pub fn body_host(node: usize, state: &ExplicitState, parents: &[u64]) -> u64 {
    let fact = if node == 0 {
        state.body.drive
    } else if node == 2 {
        state.body.capacity
    } else {
        0
    };
    fact + parents.iter().sum::<u64>()
}
