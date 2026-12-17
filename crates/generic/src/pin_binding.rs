//! Generic pin 对齐、证据保留、缓存审查与联合可实现性裁决。

pub type Align<'a, Context, Target, Position> =
    dyn Fn(&Context, &Target, &Position) -> Vec<Position> + 'a;
pub type Project<'a, Context, Target, Payload, Position, Support> =
    dyn Fn(&Context, &Target, &Payload, &Position) -> Support + 'a;
pub type Accepts<'a, Support> = dyn Fn(&Support, &Support) -> bool + 'a;
pub type Applicable<'a, Context, Target, Payload, Position, Failure> =
    dyn Fn(&Context, &Target, &Payload, &Position) -> Result<(), Failure> + 'a;
pub type ArtifactKey<'a, Context, Target, Payload, Key> =
    dyn Fn(&Context, &Target, &Payload) -> Key + 'a;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Binding<Target, Payload, Position, Support> {
    pub target: Target,
    pub payload: Payload,
    pub position: Position,
    pub support: Support,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Decision<Position> {
    Missing,
    Ambiguous {
        first: Position,
        second: Position,
        rest: Vec<Position>,
    },
    NeedsRebind,
    Inapplicable,
    Accepted,
    Transported(Position),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Review<Position> {
    pub decision: Decision<Position>,
    pub stale: bool,
}

pub struct Adapter<'a, Target, Payload, Position, Support, Context, Key, Failure> {
    pub align: Box<Align<'a, Context, Target, Position>>,
    pub project: Box<Project<'a, Context, Target, Payload, Position, Support>>,
    pub accepts: Box<Accepts<'a, Support>>,
    pub applicable: Box<Applicable<'a, Context, Target, Payload, Position, Failure>>,
    pub artifact_key: Box<ArtifactKey<'a, Context, Target, Payload, Key>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Evidence<Position, Support, Failure> {
    Missing {
        original: Position,
    },
    Ambiguous {
        first: Position,
        second: Position,
        rest: Vec<Position>,
    },
    Changed {
        position: Position,
        expected: Support,
        observed: Support,
    },
    Rejected {
        position: Position,
        reason: Failure,
    },
    Matched {
        original: Position,
        position: Position,
        expected: Support,
        observed: Support,
    },
}

impl<Position: Clone + Eq, Support, Failure> Evidence<Position, Support, Failure> {
    pub fn decision(&self) -> Decision<Position> {
        match self {
            Self::Missing { .. } => Decision::Missing,
            Self::Ambiguous {
                first,
                second,
                rest,
            } => Decision::Ambiguous {
                first: first.clone(),
                second: second.clone(),
                rest: rest.clone(),
            },
            Self::Changed { .. } => Decision::NeedsRebind,
            Self::Rejected { .. } => Decision::Inapplicable,
            Self::Matched {
                original, position, ..
            } => {
                if position == original {
                    Decision::Accepted
                } else {
                    Decision::Transported(position.clone())
                }
            }
        }
    }
}

pub fn inspect_aligned<Position, Support, Failure, A, C>(
    original: Position,
    position: Position,
    expected: Support,
    observed: Support,
    accepts: A,
    check: C,
) -> Evidence<Position, Support, Failure>
where
    A: Fn(&Support, &Support) -> bool,
    C: FnOnce() -> Result<(), Failure>,
{
    if !accepts(&expected, &observed) {
        Evidence::Changed {
            position,
            expected,
            observed,
        }
    } else {
        match check() {
            Err(reason) => Evidence::Rejected { position, reason },
            Ok(()) => Evidence::Matched {
                original,
                position,
                expected,
                observed,
            },
        }
    }
}

pub fn inspect_binding<Target, Payload, Position: Clone, Support: Clone, Context, Key, Failure>(
    adapter: &Adapter<Target, Payload, Position, Support, Context, Key, Failure>,
    pin: &Binding<Target, Payload, Position, Support>,
    current: &Context,
) -> Evidence<Position, Support, Failure> {
    let aligned = (adapter.align)(current, &pin.target, &pin.position);
    match aligned.as_slice() {
        [] => Evidence::Missing {
            original: pin.position.clone(),
        },
        [first, second, rest @ ..] => Evidence::Ambiguous {
            first: first.clone(),
            second: second.clone(),
            rest: rest.to_vec(),
        },
        [position] => {
            let observed = (adapter.project)(current, &pin.target, &pin.payload, position);
            inspect_aligned(
                pin.position.clone(),
                position.clone(),
                pin.support.clone(),
                observed,
                |expected, observed| (adapter.accepts)(expected, observed),
                || (adapter.applicable)(current, &pin.target, &pin.payload, position),
            )
        }
    }
}

pub fn decide_binding<
    Target,
    Payload,
    Position: Clone + Eq,
    Support: Clone,
    Context,
    Key,
    Failure,
>(
    adapter: &Adapter<Target, Payload, Position, Support, Context, Key, Failure>,
    pin: &Binding<Target, Payload, Position, Support>,
    current: &Context,
) -> Decision<Position> {
    inspect_binding(adapter, pin, current).decision()
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Report<Position, Support, Failure, Key> {
    pub evidence: Evidence<Position, Support, Failure>,
    pub cached: Key,
    pub current: Key,
}

pub fn explain<Target, Payload, Position: Clone, Support: Clone, Context, Key, Failure>(
    adapter: &Adapter<Target, Payload, Position, Support, Context, Key, Failure>,
    pin: &Binding<Target, Payload, Position, Support>,
    cached: Key,
    current: &Context,
) -> Report<Position, Support, Failure, Key> {
    Report {
        evidence: inspect_binding(adapter, pin, current),
        cached,
        current: (adapter.artifact_key)(current, &pin.target, &pin.payload),
    }
}

impl<Position: Clone + Eq, Support, Failure, Key: Eq> Report<Position, Support, Failure, Key> {
    pub fn summary(&self) -> Review<Position> {
        Review {
            decision: self.evidence.decision(),
            stale: self.cached != self.current,
        }
    }
}

pub fn review<Target, Payload, Position: Clone + Eq, Support: Clone, Context, Key: Eq, Failure>(
    adapter: &Adapter<Target, Payload, Position, Support, Context, Key, Failure>,
    pin: &Binding<Target, Payload, Position, Support>,
    cached: Key,
    current: &Context,
) -> Review<Position> {
    explain(adapter, pin, cached, current).summary()
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ScopeResult<Conflict> {
    Blocked,
    Conflict(Conflict),
    Applicable,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScopeReport<Position, Support, Failure, Conflict> {
    pub evidence: Vec<Evidence<Position, Support, Failure>>,
    pub result: ScopeResult<Conflict>,
}

pub fn inspect_scope<
    Target: Clone,
    Payload: Clone,
    Position: Clone,
    Support: Clone,
    Context,
    Key,
    Failure,
    Conflict,
    J,
>(
    adapter: &Adapter<Target, Payload, Position, Support, Context, Key, Failure>,
    current: &Context,
    pins: &[Binding<Target, Payload, Position, Support>],
    joint: J,
) -> ScopeReport<Position, Support, Failure, Conflict>
where
    J: Fn(&Context, &[(Target, Payload, Position)]) -> Result<(), Conflict>,
{
    let evidence = pins
        .iter()
        .map(|pin| inspect_binding(adapter, pin, current))
        .collect::<Vec<_>>();
    let resolved = pins
        .iter()
        .zip(&evidence)
        .map(|(pin, item)| match item {
            Evidence::Matched { position, .. } => {
                Some((pin.target.clone(), pin.payload.clone(), position.clone()))
            }
            _ => None,
        })
        .collect::<Option<Vec<_>>>();
    let result = match resolved {
        None => ScopeResult::Blocked,
        Some(intents) => match joint(current, &intents) {
            Err(reason) => ScopeResult::Conflict(reason),
            Ok(()) => ScopeResult::Applicable,
        },
    };
    ScopeReport { evidence, result }
}

pub fn check_scope<
    Target: Clone,
    Payload: Clone,
    Position: Clone,
    Support: Clone,
    Context,
    Key,
    Failure,
    Conflict,
    J,
>(
    adapter: &Adapter<Target, Payload, Position, Support, Context, Key, Failure>,
    current: &Context,
    pins: &[Binding<Target, Payload, Position, Support>],
    joint: J,
) -> bool
where
    J: Fn(&Context, &[(Target, Payload, Position)]) -> Result<(), Conflict>,
{
    matches!(
        inspect_scope(adapter, current, pins, joint).result,
        ScopeResult::Applicable
    )
}

pub fn check_or_redirect<Value, Reason, C, R>(
    check: C,
    redirect: R,
    payload: Value,
) -> Result<(Value, bool), Reason>
where
    C: Fn(&Value) -> Result<(), Reason>,
    R: Fn(&Value) -> Option<Value>,
{
    match check(&payload) {
        Ok(()) => Ok((payload, false)),
        Err(reason) => match redirect(&payload) {
            None => Err(reason),
            Some(rewritten) => match check(&rewritten) {
                Ok(()) => Ok((rewritten, true)),
                Err(_) => Err(reason),
            },
        },
    }
}

pub fn exact_support(expected: &str, observed: &str) -> bool {
    expected == observed
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    type TestAdapter = Adapter<'static, (), (), u64, u64, (), u64, &'static str>;

    fn adapter(aligned: Vec<u64>) -> TestAdapter {
        Adapter {
            align: Box::new(move |_, _, _| aligned.clone()),
            project: Box::new(|_, _, _, position| *position),
            accepts: Box::new(|expected, observed| expected == observed),
            applicable: Box::new(|_, _, _, position| {
                if *position == 2 {
                    Err("rejected")
                } else {
                    Ok(())
                }
            }),
            artifact_key: Box::new(|_, _, _| 0),
        }
    }

    fn pin(position: u64) -> Binding<(), (), u64, u64> {
        Binding {
            target: (),
            payload: (),
            position,
            support: position,
        }
    }

    #[test]
    fn cache_does_not_change_decision_and_ambiguity_retains_rest() {
        let transported = Adapter {
            applicable: Box::new(|_, _, _, _| Ok(())),
            ..adapter(vec![2])
        };
        let transported_pin = Binding {
            support: 2,
            ..pin(1)
        };
        let old = review(&transported, &transported_pin, 0, &());
        let fresh = review(&transported, &transported_pin, 20, &());
        assert_eq!(old.decision, Decision::Transported(2));
        assert_eq!(old.decision, fresh.decision);
        assert_ne!(old.stale, fresh.stale);

        assert_eq!(
            decide_binding(&adapter(vec![1, 2, 3, 4]), &pin(0), &()),
            Decision::Ambiguous {
                first: 1,
                second: 2,
                rest: vec![3, 4],
            }
        );
    }

    #[test]
    fn blocked_scope_preserves_all_evidence_and_never_calls_joint() {
        let joint_calls = Cell::new(0);
        let report = inspect_scope(&adapter(vec![1]), &(), &[pin(1), pin(1), pin(1)], |_, _| {
            joint_calls.set(joint_calls.get() + 1);
            Ok::<(), ()>(())
        });
        assert_eq!(report.evidence.len(), 3);
        assert_eq!(report.result, ScopeResult::Applicable);
        assert!(matches!(
            report.evidence.as_slice(),
            [
                Evidence::Matched { .. },
                Evidence::Matched { .. },
                Evidence::Matched { .. }
            ]
        ));
        assert_eq!(joint_calls.get(), 1);

        let aligned = Adapter {
            align: Box::new(|_, _, position: &u64| vec![*position]),
            ..adapter(Vec::new())
        };
        let report = inspect_scope(&aligned, &(), &[pin(1), pin(2), pin(3)], |_, _| {
            joint_calls.set(joint_calls.get() + 1);
            Ok::<(), ()>(())
        });
        assert_eq!(report.result, ScopeResult::Blocked);
        assert!(matches!(
            report.evidence.as_slice(),
            [
                Evidence::Matched { .. },
                Evidence::Rejected {
                    position: 2,
                    reason: "rejected"
                },
                Evidence::Matched { .. }
            ]
        ));
        assert_eq!(joint_calls.get(), 1);
    }

    #[test]
    fn redirect_preserves_original_failure_when_rewrite_also_fails() {
        assert_eq!(
            check_or_redirect(
                |value| if *value == 1 { Ok(()) } else { Err("original") },
                |_| Some(2),
                0,
            ),
            Err("original")
        );
        assert_eq!(
            check_or_redirect(
                |value| if *value >= 0 { Ok(()) } else { Err("unused") },
                |_| Some(1),
                0,
            ),
            Ok((0, false))
        );
        assert_eq!(
            check_or_redirect(
                |value| if *value == 1 { Ok(()) } else { Err("original") },
                |_| Some(1),
                0,
            ),
            Ok((1, true))
        );
    }
}
