//! 可复用的两阶段级联策略；恢复规则由实例提供，不规定领域语义。

#![allow(clippy::type_complexity)]

use super::dependency_graph::{DependencyGraph, stage_chain};

pub struct Cascade<Packet, Error> {
    pub first: Box<dyn Fn() -> Result<Packet, Error>>,
    pub prepare: Box<dyn Fn(&Packet) -> Packet>,
    pub second: Box<dyn Fn(&Packet) -> Result<Packet, Error>>,
    pub accept: Box<dyn Fn(&Packet, &Packet) -> Packet>,
    pub recover: Box<dyn Fn(&Packet, &Error) -> Packet>,
    pub finish: Box<dyn Fn(&Packet) -> Packet>,
}

impl<Packet, Error> Cascade<Packet, Error> {
    pub fn new(
        first: impl Fn() -> Result<Packet, Error> + 'static,
        prepare: impl Fn(&Packet) -> Packet + 'static,
        second: impl Fn(&Packet) -> Result<Packet, Error> + 'static,
        accept: impl Fn(&Packet, &Packet) -> Packet + 'static,
        recover: impl Fn(&Packet, &Error) -> Packet + 'static,
        finish: impl Fn(&Packet) -> Packet + 'static,
    ) -> Self {
        Self {
            first: Box::new(first),
            prepare: Box::new(prepare),
            second: Box::new(second),
            accept: Box::new(accept),
            recover: Box::new(recover),
            finish: Box::new(finish),
        }
    }
}

impl<Packet: Clone, Error: Clone> Cascade<Packet, Error> {
    /// 上游错误原样传递；下游错误保留已准备的成果并调用恢复规则。
    pub fn complete(&self, upstream: Result<Packet, Error>) -> Result<Packet, Error> {
        match upstream {
            Err(error) => Err(error),
            Ok(prepared) => {
                let next = match (self.second)(&prepared) {
                    Ok(result) => (self.accept)(&prepared, &result),
                    Err(error) => (self.recover)(&prepared, &error),
                };
                Ok((self.finish)(&next))
            }
        }
    }

    pub fn run(&self) -> Result<Packet, Error> {
        let first = (self.first)().map(|packet| (self.prepare)(&packet));
        self.complete(first)
    }
}

pub fn run_cascade<Packet: Clone, Error: Clone>(
    cascade: &Cascade<Packet, Error>,
) -> Result<Packet, Error> {
    cascade.run()
}

pub fn cascade_graph() -> DependencyGraph {
    stage_chain(1)
}

/// 两阶段级联的固定 DAG：节点 0 产生准备后的成果，节点 1 消费它。
pub fn cascade_compute<Packet: Clone, Error: Clone>(
    node: usize,
    cascade: &Cascade<Packet, Error>,
    parents: &[Result<Packet, Error>],
) -> Result<Packet, Error> {
    if node == 0 {
        (cascade.first)().map(|packet| (cascade.prepare)(&packet))
    } else {
        match parents {
            [upstream] => cascade.complete(upstream.clone()),
            _ => (cascade.first)(),
        }
    }
}

pub fn run_cascade_graph<Packet: Clone, Error: Clone>(
    cascade: &Cascade<Packet, Error>,
) -> Result<Packet, Error> {
    cascade_graph().evaluate(
        |_| cascade,
        |node, cascade, parents| cascade_compute(node, cascade, parents),
        1,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    type Packet = (u64, Vec<String>);

    fn cascade(second_fails: bool, first_fails: bool) -> Cascade<Packet, String> {
        Cascade::new(
            move || {
                if first_fails {
                    Err("first".to_owned())
                } else {
                    Ok((2, Vec::new()))
                }
            },
            |packet: &Packet| (packet.0 + 1, packet.1.clone()),
            move |packet: &Packet| {
                if second_fails {
                    Err("failed".to_owned())
                } else {
                    Ok((packet.0 * 2, packet.1.clone()))
                }
            },
            |_prepared: &Packet, result: &Packet| result.clone(),
            |packet: &Packet, error: &String| {
                let mut issues = packet.1.clone();
                issues.push(error.clone());
                (packet.0, issues)
            },
            |packet: &Packet| packet.clone(),
        )
    }

    #[test]
    fn cascade_and_graph_preserve_prepared_upstream_work() {
        let base = cascade(false, false);
        assert_eq!(base.run(), Ok((6, Vec::new())));
        assert_eq!(run_cascade_graph(&base), Ok((6, Vec::new())));

        let downstream = cascade(true, false);
        assert_eq!(downstream.run(), Ok((3, vec!["failed".to_owned()])));
        assert_eq!(
            run_cascade_graph(&downstream),
            Ok((3, vec!["failed".to_owned()]))
        );

        let upstream = cascade(false, true);
        assert_eq!(upstream.run(), Err("first".to_owned()));
        assert_eq!(run_cascade_graph(&upstream), Err("first".to_owned()));
    }

    #[test]
    fn cascade_graph_marks_downstream_invalidation_only_after_prepared_node() {
        let graph = cascade_graph();
        assert_eq!(graph.size(), 2);
        assert!(!graph.affected(|node| node == 1, 0));
        assert!(graph.affected(|node| node == 0, 1));
    }
}
