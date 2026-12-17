//! 身份空间中的一阶编辑意图。

use super::warp::Interval;

/// `after_id == None` 表示序列最前端；split 首子继承父 ID。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Op<Id> {
    Insert {
        id: Id,
        after_id: Option<Id>,
    },
    Delete {
        id: Id,
    },
    Split {
        id: Id,
        children: Vec<Id>,
    },
    Merge {
        ids: Vec<Id>,
        into: Id,
    },
    Move {
        id: Id,
        after_id: Option<Id>,
    },
    Retime {
        id: Id,
        old_span: Box<Interval>,
        new_span: Box<Interval>,
    },
}
