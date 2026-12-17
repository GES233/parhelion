//! 与通道无关的锚点闭包：保存描述、解释器解析、有序证据组合与强制门禁。

use crate::pin_binding::Evidence;

/// 持久化的描述：只有数据，没有函数地址、会话或临时坐标变换。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Description<Capture> {
    pub interpreter: String,
    pub version: u64,
    pub capture: Capture,
}

/// 解析失败与领域证据严格分离，不能被解释成一次特征变化。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Error {
    MissingInterpreter(String),
    DuplicateInterpreter(String, u64),
    UnsupportedVersion(String, u64),
    InvalidCapture(String, u64, String),
}

/// 一个已解析的求值器。`validate` 只检查捕获本身是否可解释。
pub type Validate<Capture> = dyn Fn(&Capture) -> Result<(), String>;
pub type Evaluate<Capture, Context, Outcome> = dyn Fn(&Capture, &Context) -> Outcome;

pub struct Interpreter<Capture, Context, Outcome> {
    pub key: String,
    pub version: u64,
    pub validate: Box<Validate<Capture>>,
    pub evaluate: Box<Evaluate<Capture, Context, Outcome>>,
}

/// 已绑定捕获的运行时闭包；它只等待本次求值上下文。
pub struct Closure<'a, Capture, Context, Outcome> {
    interpreter: &'a Interpreter<Capture, Context, Outcome>,
    capture: Capture,
}

impl<Capture, Context, Outcome> Closure<'_, Capture, Context, Outcome> {
    pub fn run(&self, context: &Context) -> Outcome {
        (self.interpreter.evaluate)(&self.capture, context)
    }
}

/// 精确按 `(key, version)` 查找；同 key 的其他版本不会回退使用。
pub fn resolve<'a, Capture, Context, Outcome>(
    registry: &'a [Interpreter<Capture, Context, Outcome>],
    key: &str,
    version: u64,
) -> Result<&'a Interpreter<Capture, Context, Outcome>, Error> {
    if !registry.iter().any(|item| item.key == key) {
        return Err(Error::MissingInterpreter(key.to_owned()));
    }
    let mut candidates = registry
        .iter()
        .filter(|item| item.key == key && item.version == version);
    match candidates.next() {
        None => Err(Error::UnsupportedVersion(key.to_owned(), version)),
        Some(interpreter) => {
            if candidates.next().is_some() {
                Err(Error::DuplicateInterpreter(key.to_owned(), version))
            } else {
                Ok(interpreter)
            }
        }
    }
}

/// 唯一的绑定入口：解析解释器、校验捕获、固定捕获数据，产出闭包。
pub fn bind<'a, Capture: Clone, Context, Outcome>(
    registry: &'a [Interpreter<Capture, Context, Outcome>],
    saved: &Description<Capture>,
) -> Result<Closure<'a, Capture, Context, Outcome>, Error> {
    let interpreter = resolve(registry, &saved.interpreter, saved.version)?;
    match (interpreter.validate)(&saved.capture) {
        Err(detail) => Err(Error::InvalidCapture(
            saved.interpreter.clone(),
            saved.version,
            detail,
        )),
        Ok(()) => Ok(Closure {
            interpreter,
            capture: saved.capture.clone(),
        }),
    }
}

/// 求值 = 绑定后立即在该上下文运行；解析失败不产生任何领域证据。
pub fn evaluate<Capture: Clone, Context, Outcome>(
    registry: &[Interpreter<Capture, Context, Outcome>],
    saved: &Description<Capture>,
    context: &Context,
) -> Result<Outcome, Error> {
    let closure = bind(registry, saved)?;
    Ok(closure.run(context))
}

/// 由基础证据导出的可组合裁决；保留成功时的原位置与当前位置。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Verdict<Position> {
    Missing {
        position: Position,
    },
    Ambiguous {
        first: Position,
        second: Position,
        rest: Vec<Position>,
    },
    NeedsRebind {
        position: Position,
    },
    Inapplicable {
        position: Position,
    },
    Matched {
        original: Position,
        position: Position,
    },
}

impl<Position: Clone> Verdict<Position> {
    /// 位置投影只用于块摘要；完整证据仍由 `Condition::evidence` 保留。
    pub fn position(&self) -> Option<Position> {
        match self {
            Self::Matched { position, .. }
            | Self::Missing { position }
            | Self::NeedsRebind { position }
            | Self::Inapplicable { position } => Some(position.clone()),
            Self::Ambiguous { first, .. } => Some(first.clone()),
        }
    }
}

pub fn verdict_of<Position: Clone, Support, Failure>(
    evidence: &Evidence<Position, Support, Failure>,
) -> Verdict<Position> {
    match evidence {
        Evidence::Missing { original } => Verdict::Missing {
            position: original.clone(),
        },
        Evidence::Ambiguous {
            first,
            second,
            rest,
        } => Verdict::Ambiguous {
            first: first.clone(),
            second: second.clone(),
            rest: rest.clone(),
        },
        Evidence::Changed { position, .. } => Verdict::NeedsRebind {
            position: position.clone(),
        },
        Evidence::Rejected { position, .. } => Verdict::Inapplicable {
            position: position.clone(),
        },
        Evidence::Matched {
            original, position, ..
        } => Verdict::Matched {
            original: original.clone(),
            position: position.clone(),
        },
    }
}

/// 非空条件树。构造器要求至少一个子项，空组合在类型上不可表达。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Condition<Position, Support, Failure> {
    Leaf(Evidence<Position, Support, Failure>),
    AllOf {
        first: Box<Condition<Position, Support, Failure>>,
        rest: Vec<Condition<Position, Support, Failure>>,
    },
    AnyOf {
        first: Box<Condition<Position, Support, Failure>>,
        rest: Vec<Condition<Position, Support, Failure>>,
    },
}

impl<Position: Clone, Support: Clone, Failure: Clone> Condition<Position, Support, Failure> {
    pub fn leaf(evidence: Evidence<Position, Support, Failure>) -> Self {
        Self::Leaf(evidence)
    }

    pub fn all_of(first: Self, rest: Vec<Self>) -> Self {
        Self::AllOf {
            first: Box::new(first),
            rest,
        }
    }

    pub fn any_of(first: Self, rest: Vec<Self>) -> Self {
        Self::AnyOf {
            first: Box::new(first),
            rest,
        }
    }

    /// 先序保留全部叶子证据；无论成功失败都不在第一个子条件处停止收集。
    pub fn evidence(&self) -> Vec<Evidence<Position, Support, Failure>> {
        match self {
            Self::Leaf(item) => vec![item.clone()],
            Self::AllOf { first, rest } | Self::AnyOf { first, rest } => {
                let mut result = first.evidence();
                for child in rest {
                    result.extend(child.evidence());
                }
                result
            }
        }
    }

    pub fn children(&self) -> Vec<Self> {
        match self {
            Self::Leaf(_) => Vec::new(),
            Self::AllOf { first, rest } | Self::AnyOf { first, rest } => {
                let mut result = Vec::with_capacity(1 + rest.len());
                result.push((**first).clone());
                result.extend(rest.iter().cloned());
                result
            }
        }
    }

    /// 组合摘要；叶子证据本身始终可由 `evidence` 完整读取。
    pub fn summary(&self) -> Verdict<Position>
    where
        Position: Eq,
    {
        match self {
            Self::Leaf(item) => verdict_of(item),
            Self::AllOf { first, rest } => {
                let first_summary = first.summary();
                let mut verdicts = vec![first_summary.clone()];
                verdicts.extend(rest.iter().map(Self::summary));
                if let Some(blocked) = blocked_by(&verdicts) {
                    blocked
                } else if let Some(success) = success_verdict(&verdicts) {
                    success
                } else {
                    first_summary
                }
            }
            Self::AnyOf { first, rest } => {
                let first_summary = first.summary();
                let mut verdicts = vec![first_summary.clone()];
                verdicts.extend(rest.iter().map(Self::summary));
                if let Some(ambiguous) = first_ambiguous(&verdicts) {
                    ambiguous
                } else if let Some(success) = success_verdict(&verdicts) {
                    success
                } else {
                    blocked_by(&verdicts).unwrap_or(first_summary)
                }
            }
        }
    }
}

fn successes<Position: Clone>(verdicts: &[Verdict<Position>]) -> Vec<(Position, Position)> {
    let mut result = Vec::new();
    for verdict in verdicts {
        if let Verdict::Matched { original, position } = verdict {
            result.push((original.clone(), position.clone()));
        }
    }
    result
}

fn distinct_positions<Position: Eq + Clone>(positions: &[Position]) -> Vec<Position> {
    let mut kept: Vec<Position> = Vec::new();
    for position in positions {
        if !kept.contains(position) {
            kept.push(position.clone());
        }
    }
    kept
}

fn first_ambiguous<Position: Clone>(verdicts: &[Verdict<Position>]) -> Option<Verdict<Position>> {
    verdicts
        .iter()
        .find(|verdict| matches!(verdict, Verdict::Ambiguous { .. }))
        .cloned()
}

/// 失败优先级（各组合统一）：歧义 > 缺失 > 拒绝 > 需重绑。
fn blocked_by<Position: Clone>(verdicts: &[Verdict<Position>]) -> Option<Verdict<Position>> {
    let ambiguous = verdicts
        .iter()
        .find(|verdict| matches!(verdict, Verdict::Ambiguous { .. }));
    if let Some(verdict) = ambiguous {
        return Some(verdict.clone());
    }
    let missing = verdicts
        .iter()
        .find(|verdict| matches!(verdict, Verdict::Missing { .. }));
    if let Some(verdict) = missing {
        return Some(verdict.clone());
    }
    let inapplicable = verdicts
        .iter()
        .find(|verdict| matches!(verdict, Verdict::Inapplicable { .. }));
    if let Some(verdict) = inapplicable {
        return Some(verdict.clone());
    }
    verdicts
        .iter()
        .find(|verdict| matches!(verdict, Verdict::NeedsRebind { .. }))
        .cloned()
}

fn success_verdict<Position: Eq + Clone>(
    verdicts: &[Verdict<Position>],
) -> Option<Verdict<Position>> {
    let pairs = successes(verdicts);
    let positions: Vec<Position> = distinct_positions(
        &pairs
            .iter()
            .map(|(_, position)| position.clone())
            .collect::<Vec<_>>(),
    );
    match positions.as_slice() {
        [] => None,
        [position] => {
            let first_original = pairs
                .first()
                .map(|(original, _)| original.clone())
                .unwrap_or_else(|| position.clone());
            let original = if pairs.iter().all(|(original, _)| original == position) {
                position.clone()
            } else {
                first_original
            };
            Some(Verdict::Matched {
                original,
                position: position.clone(),
            })
        }
        [first, second, rest @ ..] => Some(Verdict::Ambiguous {
            first: first.clone(),
            second: second.clone(),
            rest: rest.to_vec(),
        }),
    }
}

/// 强制门禁只允许叶子与合取；可绕过的 `AnyOf` 在类型上不能成为门禁。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Gate<Position, Support, Failure> {
    Leaf(Evidence<Position, Support, Failure>),
    AllOf {
        first: Box<Gate<Position, Support, Failure>>,
        rest: Vec<Gate<Position, Support, Failure>>,
    },
}

impl<Position: Clone, Support: Clone, Failure: Clone> Gate<Position, Support, Failure> {
    pub fn leaf(evidence: Evidence<Position, Support, Failure>) -> Self {
        Self::Leaf(evidence)
    }

    pub fn all_of(first: Self, rest: Vec<Self>) -> Self {
        Self::AllOf {
            first: Box::new(first),
            rest,
        }
    }

    pub fn to_condition(&self) -> Condition<Position, Support, Failure> {
        match self {
            Self::Leaf(evidence) => Condition::Leaf(evidence.clone()),
            Self::AllOf { first, rest } => Condition::AllOf {
                first: Box::new(first.to_condition()),
                rest: rest.iter().map(Self::to_condition).collect(),
            },
        }
    }

    pub fn evidence(&self) -> Vec<Evidence<Position, Support, Failure>> {
        self.to_condition().evidence()
    }

    pub fn summary(&self) -> Verdict<Position>
    where
        Position: Eq,
    {
        self.to_condition().summary()
    }
}

/// 强制门禁与可替代条件分开：门禁失败时，即使选择枝成功也不执行意图。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Guarded<Position, Support, Failure> {
    pub gate: Gate<Position, Support, Failure>,
    pub choice: Option<Condition<Position, Support, Failure>>,
}

impl<Position: Clone + Eq, Support: Clone, Failure: Clone> Guarded<Position, Support, Failure> {
    pub fn new(
        gate: Gate<Position, Support, Failure>,
        choice: Option<Condition<Position, Support, Failure>>,
    ) -> Self {
        Self { gate, choice }
    }

    /// 门禁和选择枝的证据都保留，门禁失败也不会跳过对选择枝证据的收集。
    pub fn evidence(&self) -> Vec<Evidence<Position, Support, Failure>> {
        let mut result = self.gate.evidence();
        if let Some(choice) = &self.choice {
            result.extend(choice.evidence());
        }
        result
    }

    /// 门禁结果优先；只有门禁成功时才看选择枝。选择枝不能绕过任何强制门禁。
    pub fn summary(&self) -> Verdict<Position> {
        match self.gate.summary() {
            matched @ Verdict::Matched { .. } => match &self.choice {
                None => matched,
                Some(choice) => choice.summary(),
            },
            blocked => blocked,
        }
    }

    /// 是否可以执行该意图；组合摘要不以列表顺序挑中一个候选位置。
    pub fn executes(&self) -> bool {
        matches!(self.summary(), Verdict::Matched { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Item = Condition<u64, (), String>;
    type TestGate = Gate<u64, (), String>;
    type TestEvidence = Evidence<u64, (), String>;

    fn matched(original: u64, position: u64) -> TestEvidence {
        Evidence::Matched {
            original,
            position,
            expected: (),
            observed: (),
        }
    }

    fn leaf(evidence: TestEvidence) -> Item {
        Condition::Leaf(evidence)
    }

    fn interpreter(
        key: &str,
        version: u64,
        validate: impl Fn(&u64) -> Result<(), String> + 'static,
    ) -> Interpreter<u64, u64, u64> {
        Interpreter {
            key: key.to_owned(),
            version,
            validate: Box::new(validate),
            evaluate: Box::new(|capture, context| capture + context),
        }
    }

    #[test]
    fn resolve_is_exact_and_duplicate_wins_over_unknown_versions() {
        let registry = vec![
            interpreter("a", 1, |_| Ok(())),
            interpreter("a", 1, |_| Ok(())),
            interpreter("b", 2, |_| Ok(())),
        ];
        assert_eq!(
            resolve(&registry, "missing", 1).err(),
            Some(Error::MissingInterpreter("missing".to_owned()))
        );
        assert_eq!(
            resolve(&registry, "b", 1).err(),
            Some(Error::UnsupportedVersion("b".to_owned(), 1))
        );
        assert_eq!(
            resolve(&registry, "a", 1).err(),
            Some(Error::DuplicateInterpreter("a".to_owned(), 1))
        );
        assert!(resolve(&registry, "b", 2).is_ok());
    }

    #[test]
    fn bind_validates_capture_and_reports_the_saved_identity() {
        let registry = vec![interpreter("a", 1, |capture| {
            if *capture == 0 {
                Err("empty".to_owned())
            } else {
                Ok(())
            }
        })];
        let saved = Description {
            interpreter: "a".to_owned(),
            version: 1,
            capture: 0,
        };
        assert_eq!(
            bind(&registry, &saved).err(),
            Some(Error::InvalidCapture("a".to_owned(), 1, "empty".to_owned()))
        );
        let saved = Description {
            capture: 4,
            ..saved
        };
        assert_eq!(evaluate(&registry, &saved, &5), Ok(9));
    }

    #[test]
    fn all_of_priority_is_ambiguous_missing_inapplicable_needs_rebind() {
        let with_changed = leaf(Evidence::Changed {
            position: 2,
            expected: (),
            observed: (),
        });
        let with_rejected = leaf(Evidence::Rejected {
            position: 3,
            reason: "not applicable".to_owned(),
        });
        let with_missing = leaf(Evidence::Missing { original: 1 });
        let with_ambiguous = leaf(Evidence::Ambiguous {
            first: 4,
            second: 5,
            rest: vec![6],
        });

        let condition = Item::AllOf {
            first: Box::new(with_changed.clone()),
            rest: vec![with_rejected.clone(), with_missing.clone()],
        };
        assert_eq!(condition.summary(), Verdict::Missing { position: 1 });
        let condition = Item::AllOf {
            first: Box::new(with_missing.clone()),
            rest: vec![with_ambiguous.clone(), with_rejected.clone()],
        };
        assert_eq!(
            condition.summary(),
            Verdict::Ambiguous {
                first: 4,
                second: 5,
                rest: vec![6]
            }
        );
        let condition = Item::AllOf {
            first: Box::new(with_changed),
            rest: vec![with_rejected],
        };
        assert_eq!(condition.summary(), Verdict::Inapplicable { position: 3 });
    }

    #[test]
    fn summaries_keep_all_evidence_and_report_success_positions() {
        let condition = Item::AllOf {
            first: Box::new(leaf(matched(1, 1))),
            rest: vec![leaf(Evidence::Rejected {
                position: 3,
                reason: "not applicable".to_owned(),
            })],
        };
        assert_eq!(condition.evidence().len(), 2);
        assert_eq!(condition.summary(), Verdict::Inapplicable { position: 3 });

        let divergent = Item::AllOf {
            first: Box::new(leaf(matched(1, 1))),
            rest: vec![leaf(matched(2, 2))],
        };
        assert_eq!(
            divergent.summary(),
            Verdict::Ambiguous {
                first: 1,
                second: 2,
                rest: Vec::new()
            }
        );

        let transported = Item::AllOf {
            first: Box::new(leaf(matched(1, 2))),
            rest: vec![leaf(matched(1, 2))],
        };
        assert_eq!(
            transported.summary(),
            Verdict::Matched {
                original: 1,
                position: 2
            }
        );

        let in_place = Item::AnyOf {
            first: Box::new(leaf(matched(2, 2))),
            rest: vec![leaf(matched(2, 2)), leaf(Evidence::Missing { original: 9 })],
        };
        assert_eq!(
            in_place.summary(),
            Verdict::Matched {
                original: 2,
                position: 2
            }
        );
    }

    #[test]
    fn any_of_keeps_scanning_and_prioritizes_blocked_alternatives() {
        let alternatives = Item::AnyOf {
            first: Box::new(leaf(matched(1, 1))),
            rest: vec![leaf(matched(1, 1)), leaf(Evidence::Missing { original: 9 })],
        };
        assert_eq!(alternatives.evidence().len(), 3);
        assert_eq!(
            alternatives.summary(),
            Verdict::Matched {
                original: 1,
                position: 1
            }
        );

        let divergent = Item::AnyOf {
            first: Box::new(leaf(matched(1, 1))),
            rest: vec![leaf(matched(1, 2))],
        };
        assert_eq!(
            divergent.summary(),
            Verdict::Ambiguous {
                first: 1,
                second: 2,
                rest: Vec::new()
            }
        );

        let ambiguous = Item::AnyOf {
            first: Box::new(leaf(matched(1, 1))),
            rest: vec![leaf(Evidence::Ambiguous {
                first: 2,
                second: 3,
                rest: Vec::new(),
            })],
        };
        assert_eq!(
            ambiguous.summary(),
            Verdict::Ambiguous {
                first: 2,
                second: 3,
                rest: Vec::new()
            }
        );

        let failed = Item::AnyOf {
            first: Box::new(leaf(Evidence::Rejected {
                position: 1,
                reason: "no".to_owned(),
            })),
            rest: vec![leaf(Evidence::Missing { original: 2 })],
        };
        assert_eq!(failed.summary(), Verdict::Missing { position: 2 });
    }

    #[test]
    fn guarded_gate_blocks_or_allows_choice_and_always_keeps_evidence() {
        let gate = TestGate::AllOf {
            first: Box::new(Gate::Leaf(Evidence::Rejected {
                position: 1,
                reason: "gate".to_owned(),
            })),
            rest: vec![Gate::Leaf(Evidence::Missing { original: 2 })],
        };
        let guarded = Guarded {
            gate,
            choice: Some(leaf(matched(1, 1))),
        };
        assert_eq!(guarded.summary(), Verdict::Missing { position: 2 });
        assert!(!guarded.executes());
        assert_eq!(guarded.evidence().len(), 3);

        let open = Guarded {
            gate: Gate::Leaf(matched(1, 1)),
            choice: Some(leaf(matched(1, 1))),
        };
        assert_eq!(
            open.summary(),
            Verdict::Matched {
                original: 1,
                position: 1
            }
        );
        assert!(open.executes());
        assert_eq!(open.evidence().len(), 2);

        let bare = Guarded {
            gate: Gate::Leaf(matched(3, 4)),
            choice: None,
        };
        assert_eq!(
            bare.summary(),
            Verdict::Matched {
                original: 3,
                position: 4
            }
        );
        assert_eq!(bare.summary().position(), Some(4));
    }
}
