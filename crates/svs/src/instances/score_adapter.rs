//! 现有 SVS score-region 身份适配。
//!
//! 只覆盖 scoreRegionV1 的身份检查，不冒充完整 payload 可表达性或生命周期。

use crate::{
    generic::protocol::DependencyView,
    pin::{PinNote, ScoreRegionV1, derive_score_region_v1},
};

pub type TrackId = String;
pub type ElemId = String;
pub type Target = (TrackId, ElemId);

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct State {
    pub track: TrackId,
    pub note: PinNote,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScoreDependencyView;

impl DependencyView<State, Target, ScoreRegionV1> for ScoreDependencyView {
    fn project(&self, state: &State, _intent: &Target) -> ScoreRegionV1 {
        derive_score_region_v1(&state.track, &state.note)
    }

    fn accepts(&self, facts: &ScoreRegionV1, target: &Target) -> bool {
        facts.track_id == target.0 && facts.note_id == target.1
    }
}
