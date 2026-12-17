//! 无音符概念的有限资源主体示例。
//!
//! capacity / drive 只是可验证的离散资源约束，不是呼吸生理学模型。

use crate::generic::protocol::{DependencyView, Implementation};

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Body {
    pub capacity: u64,
    pub drive: u64,
}

pub type Intent = u64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    InsufficientCapacity,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ExplicitState {
    pub body: Body,
    pub annotation: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AllocatedState {
    pub remaining: u64,
    pub active: u64,
}

pub fn decode(state: &AllocatedState) -> Body {
    Body {
        capacity: state.remaining + state.active,
        drive: state.active,
    }
}

pub fn explicit_step(state: &ExplicitState, request: Intent) -> Result<ExplicitState, Failure> {
    if request <= state.body.capacity {
        Ok(ExplicitState {
            body: Body {
                capacity: state.body.capacity,
                drive: request,
            },
            annotation: state.annotation.clone(),
        })
    } else {
        Err(Failure::InsufficientCapacity)
    }
}

pub fn allocated_step(state: &AllocatedState, request: Intent) -> Result<AllocatedState, Failure> {
    let capacity = state.remaining + state.active;
    if request <= capacity {
        Ok(AllocatedState {
            remaining: capacity - request,
            active: request,
        })
    } else {
        Err(Failure::InsufficientCapacity)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ExplicitImpl;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AllocatedImpl;

impl Implementation<ExplicitState, Intent, Failure> for ExplicitImpl {
    fn execute(&self, state: &ExplicitState, action: &Intent) -> Result<ExplicitState, Failure> {
        explicit_step(state, *action)
    }
}

impl Implementation<AllocatedState, Intent, Failure> for AllocatedImpl {
    fn execute(&self, state: &AllocatedState, action: &Intent) -> Result<AllocatedState, Failure> {
        allocated_step(state, *action)
    }
}

/// 输出能力只观察资源分配，不宣称生成声音或验证真实声学。
pub fn explicit_observe(state: &ExplicitState) -> Result<u64, Failure> {
    Ok(state.body.drive)
}

pub fn allocated_observe(state: &AllocatedState) -> Result<u64, Failure> {
    Ok(state.active)
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct BodyDependencyView;

impl DependencyView<Body, Intent, u64> for BodyDependencyView {
    fn project(&self, state: &Body, _intent: &Intent) -> u64 {
        state.capacity
    }

    fn accepts(&self, facts: &u64, intent: &Intent) -> bool {
        intent <= facts
    }
}
