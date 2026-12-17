//! 只在证据为 `Matched` 时执行意图，拒绝与阻塞都保留领域证据。

use crate::pin_binding::Evidence;

/// 只有匹配证据才把原始/当前位置交给后续意图；其他证据原样返回。
pub fn on_match<Position, Support, Failure, Outcome>(
    evidence: Evidence<Position, Support, Failure>,
    next: impl FnOnce(Position, Position) -> Outcome,
) -> Result<Outcome, Evidence<Position, Support, Failure>> {
    match evidence {
        Evidence::Matched {
            original, position, ..
        } => Ok(next(original, position)),
        blocked => Err(blocked),
    }
}

/// 在匹配的前提下执行可失败的解释；解释失败变成携带当前位置的 `Rejected`。
pub fn realize<Position: Clone, Support, Failure, Intent, Outcome>(
    evidence: Evidence<Position, Support, Failure>,
    intent: Intent,
    interpret: impl FnOnce(Position, Position, Intent) -> Result<Outcome, Failure>,
) -> Result<Outcome, Evidence<Position, Support, Failure>> {
    match on_match(evidence, |original, current| {
        let rejected_position = current.clone();
        match interpret(original, current, intent) {
            Ok(result) => Ok(result),
            Err(reason) => Err(Evidence::Rejected {
                position: rejected_position,
                reason,
            }),
        }
    }) {
        Ok(result) => result,
        Err(blocked) => Err(blocked),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matched(original: u64, position: u64) -> Evidence<u64, u64, &'static str> {
        Evidence::Matched {
            original,
            position,
            expected: 1,
            observed: 1,
        }
    }

    #[test]
    fn on_match_projects_only_matched_evidence() {
        let evidence = matched(1, 2);
        assert_eq!(
            on_match(evidence, |original, current| (original, current)),
            Ok((1, 2))
        );
        let missing: Evidence<u64, u64, &'static str> = Evidence::Missing { original: 1 };
        assert_eq!(on_match(missing.clone(), |_, _| ()), Err(missing));
    }

    #[test]
    fn realize_maps_interpretation_failure_to_rejection_at_current_position() {
        let evidence = matched(1, 2);
        assert_eq!(
            realize(evidence.clone(), 10, |original, current, intent| {
                Ok::<_, &'static str>((original, current, intent))
            }),
            Ok((1, 2, 10))
        );
        assert_eq!(
            realize(evidence, 10, |_, _, _| Err::<(), _>("out of range")),
            Err(Evidence::Rejected {
                position: 2,
                reason: "out of range"
            })
        );
        let blocked: Evidence<u64, u64, &'static str> = Evidence::Changed {
            position: 2,
            expected: 1,
            observed: 1,
        };
        assert_eq!(
            realize(blocked.clone(), 10, |_, _, _| Ok::<_, &'static str>(())),
            Err(blocked)
        );
    }
}
