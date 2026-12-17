//! 公共行为契约：意图绑定、适用性检查与顺序执行。
//!
//! 实现可以有不同的内部表示，但成功执行必须符合共同的状态变化关系。

/// 编辑层保存的意图及其签署事实，不是本体状态。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BoundIntent<Intent, Facts> {
    pub intent: Intent,
    pub base: Facts,
}

/// 事实比较结果；摘要碰撞与运行时 probe 不在这个协议中被隐式假定为正确。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CheckResult {
    Accepted,
    BaseChanged,
    Inapplicable,
}

/// 外部声明的适用性语义。
pub trait ApplicabilitySpec<State, Intent> {
    fn applicable(&self, state: &State, intent: &Intent) -> bool;
}

/// 有限事实投影及其判定器。
pub trait DependencyView<State, Intent, Facts> {
    fn project(&self, state: &State, intent: &Intent) -> Facts;
    fn accepts(&self, facts: &Facts, intent: &Intent) -> bool;
}

/// 绑定意图及其签署事实。
pub fn bind<State, Intent, Facts, V>(
    view: &V,
    state: &State,
    intent: Intent,
) -> BoundIntent<Intent, Facts>
where
    V: DependencyView<State, Intent, Facts>,
{
    let base = view.project(state, &intent);
    BoundIntent { intent, base }
}

/// 精确比较事实后判定意图是否适用。
pub fn check<State, Intent, Facts, V>(
    view: &V,
    state: &State,
    bound: &BoundIntent<Intent, Facts>,
) -> CheckResult
where
    Facts: Eq,
    V: DependencyView<State, Intent, Facts>,
{
    let current = view.project(state, &bound.intent);
    if current != bound.base {
        CheckResult::BaseChanged
    } else if view.accepts(&current, &bound.intent) {
        CheckResult::Accepted
    } else {
        CheckResult::Inapplicable
    }
}

/// 可顺序执行的状态变化实现。
pub trait Implementation<State, Action, Error> {
    fn execute(&self, state: &State, action: &Action) -> Result<State, Error>;
}

/// 顺序执行；失败不返回伪装为成功的最终状态。
pub fn execute_all<State, Action, Error, I>(
    implementation: &I,
    state: &State,
    actions: &[Action],
) -> Result<State, Error>
where
    State: Clone,
    I: Implementation<State, Action, Error>,
{
    let mut current = state.clone();
    for action in actions {
        current = implementation.execute(&current, action)?;
    }
    Ok(current)
}

/// 多步执行也允许以显式闭包形式注入。
pub fn execute_all_with<State: Clone, Action, Error>(
    execute: impl Fn(&State, &Action) -> Result<State, Error>,
    state: &State,
    actions: &[Action],
) -> Result<State, Error> {
    let mut current = state.clone();
    for action in actions {
        current = execute(&current, action)?;
    }
    Ok(current)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct BodyView;

    impl DependencyView<u64, u64, u64> for BodyView {
        fn project(&self, state: &u64, _intent: &u64) -> u64 {
            *state
        }

        fn accepts(&self, facts: &u64, intent: &u64) -> bool {
            intent <= facts
        }
    }

    struct StepImpl;

    impl Implementation<u64, u64, String> for StepImpl {
        fn execute(&self, state: &u64, action: &u64) -> Result<u64, String> {
            if *action < 10 {
                Ok(*state * 10 + *action)
            } else {
                Err("insufficient".to_owned())
            }
        }
    }

    #[test]
    fn bind_check_distinguishes_base_change_from_inapplicable() {
        let view = BodyView;
        let bound = bind(&view, &10, 7);
        assert_eq!(
            bound,
            BoundIntent {
                intent: 7,
                base: 10
            }
        );
        assert_eq!(check(&view, &10, &bound), CheckResult::Accepted);
        assert_eq!(check(&view, &6, &bound), CheckResult::BaseChanged);
        let impossible = bind(&view, &6, 7);
        assert_eq!(check(&view, &6, &impossible), CheckResult::Inapplicable);
    }

    #[test]
    fn execute_all_keeps_action_order_and_propagates_failure() {
        assert_eq!(execute_all(&StepImpl, &0, &[7, 3]), Ok(73));
        assert_eq!(
            execute_all(&StepImpl, &0, &[7, 11, 3]),
            Err("insufficient".to_owned())
        );
        assert_eq!(execute_all(&StepImpl, &0, &[]), Ok(0));
    }
}
