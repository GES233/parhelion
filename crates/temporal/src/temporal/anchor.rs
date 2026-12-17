//! Ordinal、Metric 与 Relative 锚及其封闭代数。

use super::{coord::Coord, space::Version, warp::Interval};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Ordinal<Id> {
    pub refs: Vec<Id>,
    pub adjacent: bool,
    pub at_version: Version,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Metric<CoordTag> {
    pub coord: CoordTag,
    pub start: Coord,
    pub stop: Coord,
    pub at_version: Version,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Relative<Id> {
    pub reference: Id,
    pub from_offset: Coord,
    pub to_offset: Coord,
    pub at_version: Version,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Anchor<Id, CoordTag> {
    Ordinal(Ordinal<Id>),
    Metric(Metric<CoordTag>),
    Relative(Relative<Id>),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProjectError<Id> {
    UnknownId(Id),
    InvalidInterval,
}

impl<Id: Clone> Relative<Id> {
    /// 宿主 stop 不参与投影；偏移是绝对量，不随宿主伸缩。
    pub fn project<CoordTag, F>(
        &self,
        coord: CoordTag,
        span_of: F,
    ) -> Result<Metric<CoordTag>, ProjectError<Id>>
    where
        F: FnOnce(&Id) -> Option<Interval>,
    {
        let Some((start, _stop)) = span_of(&self.reference) else {
            return Err(ProjectError::UnknownId(self.reference.clone()));
        };
        let projected_start = &start + &self.from_offset;
        let projected_stop = &start + &self.to_offset;
        if projected_stop < projected_start {
            return Err(ProjectError::InvalidInterval);
        }
        Ok(Metric {
            coord,
            start: projected_start,
            stop: projected_stop,
            at_version: self.at_version,
        })
    }
}
