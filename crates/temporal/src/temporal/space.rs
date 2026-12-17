//! 线性身份空间、原子操作批次与版本日志。

use super::{op::Op, warp::Interval};

pub type Version = u64;
pub type Entry<Id> = (Version, Vec<Op<Id>>);

/// `seen` 永久保留所有出现过的 ID，包括已删除 ID 的墓碑。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Space<Id> {
    pub ids: Vec<Id>,
    pub version: Version,
    pub log: Vec<Entry<Id>>,
    pub base_version: Version,
    pub seen: Vec<Id>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SpaceError<Id> {
    DuplicateIds,
    DuplicateId(Id),
    IdReused(Id),
    UnknownId(Id),
    SplitTrivial,
    SplitIdentity,
    SplitDuplicateChildren,
    MergeTrivial,
    MergeInto,
    MergeDuplicateIds,
    MergeNotAdjacent,
    MoveSelf,
    InvalidSpan,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LogError {
    FutureVersion(Version),
    LogTruncated,
}

fn contains<Id: PartialEq>(ids: &[Id], id: &Id) -> bool {
    ids.iter().any(|candidate| candidate == id)
}

fn no_duplicates<Id: PartialEq>(ids: &[Id]) -> bool {
    ids.iter()
        .enumerate()
        .all(|(index, id)| !contains(&ids[index + 1..], id))
}

fn delete_first<Id: Clone + PartialEq>(ids: &[Id], id: &Id) -> Vec<Id> {
    let mut result = Vec::with_capacity(ids.len());
    let mut deleted = false;
    for candidate in ids {
        if !deleted && candidate == id {
            deleted = true;
        } else {
            result.push(candidate.clone());
        }
    }
    result
}

fn insert_after<Id: Clone + PartialEq>(ids: &[Id], after_id: Option<&Id>, id: &Id) -> Vec<Id> {
    let Some(anchor) = after_id else {
        let mut result = Vec::with_capacity(ids.len() + 1);
        result.push(id.clone());
        result.extend(ids.iter().cloned());
        return result;
    };

    let mut result = Vec::with_capacity(ids.len() + 1);
    for candidate in ids {
        result.push(candidate.clone());
        if candidate == anchor {
            result.push(id.clone());
        }
    }
    result
}

fn find_seen<'a, Id: PartialEq>(seen: &[Id], ids: &'a [Id]) -> Option<&'a Id> {
    ids.iter().find(|id| contains(seen, id))
}

fn find_unknown<'a, Id: PartialEq>(ids: &[Id], requested: &'a [Id]) -> Option<&'a Id> {
    requested.iter().find(|id| !contains(ids, id))
}

fn adjacent_run<Id: PartialEq>(ids: &[Id], run: &[Id]) -> bool {
    !run.is_empty() && ids.windows(run.len()).any(|window| window == run)
}

fn valid_span(span: &Interval) -> bool {
    span.0 < span.1
}

fn apply_one<Id: Clone + Eq>(
    ids: &[Id],
    seen: &[Id],
    op: &Op<Id>,
) -> Result<(Vec<Id>, Vec<Id>), SpaceError<Id>> {
    match op {
        Op::Insert { id, after_id } => {
            if contains(seen, id) {
                return Err(if contains(ids, id) {
                    SpaceError::DuplicateId(id.clone())
                } else {
                    SpaceError::IdReused(id.clone())
                });
            }
            if let Some(anchor) = after_id {
                if !contains(ids, anchor) {
                    return Err(SpaceError::UnknownId(anchor.clone()));
                }
            }
            let mut seen = seen.to_vec();
            seen.push(id.clone());
            Ok((insert_after(ids, after_id.as_ref(), id), seen))
        }
        Op::Delete { id } => {
            if !contains(ids, id) {
                return Err(SpaceError::UnknownId(id.clone()));
            }
            Ok((delete_first(ids, id), seen.to_vec()))
        }
        Op::Split { id, children } => {
            if !contains(ids, id) {
                return Err(SpaceError::UnknownId(id.clone()));
            }
            if children.len() < 2 {
                return Err(SpaceError::SplitTrivial);
            }
            if children.first() != Some(id) {
                return Err(SpaceError::SplitIdentity);
            }
            if !no_duplicates(children) {
                return Err(SpaceError::SplitDuplicateChildren);
            }
            let rest = &children[1..];
            if let Some(reused) = find_seen(seen, rest) {
                return Err(SpaceError::IdReused(reused.clone()));
            }

            let mut ids2 = Vec::new();
            for candidate in ids {
                if candidate == id {
                    ids2.extend(children.iter().cloned());
                } else {
                    ids2.push(candidate.clone());
                }
            }
            let mut seen = seen.to_vec();
            seen.extend(rest.iter().cloned());
            Ok((ids2, seen))
        }
        Op::Merge {
            ids: merge_ids,
            into,
        } => {
            if merge_ids.len() < 2 {
                return Err(SpaceError::MergeTrivial);
            }
            if merge_ids.first() != Some(into) {
                return Err(SpaceError::MergeInto);
            }
            if !no_duplicates(merge_ids) {
                return Err(SpaceError::MergeDuplicateIds);
            }
            if let Some(unknown) = find_unknown(ids, merge_ids) {
                return Err(SpaceError::UnknownId(unknown.clone()));
            }
            if !adjacent_run(ids, merge_ids) {
                return Err(SpaceError::MergeNotAdjacent);
            }

            let mut ids2 = ids.to_vec();
            for id in &merge_ids[1..] {
                ids2 = delete_first(&ids2, id);
            }
            Ok((ids2, seen.to_vec()))
        }
        Op::Move { id, after_id } => {
            if !contains(ids, id) {
                return Err(SpaceError::UnknownId(id.clone()));
            }
            if after_id.as_ref() == Some(id) {
                return Err(SpaceError::MoveSelf);
            }
            if let Some(anchor) = after_id {
                if !contains(ids, anchor) {
                    return Err(SpaceError::UnknownId(anchor.clone()));
                }
            }
            let remaining = delete_first(ids, id);
            Ok((
                insert_after(&remaining, after_id.as_ref(), id),
                seen.to_vec(),
            ))
        }
        Op::Retime {
            id,
            old_span,
            new_span,
        } => {
            if !contains(ids, id) {
                return Err(SpaceError::UnknownId(id.clone()));
            }
            if !valid_span(old_span) || !valid_span(new_span) {
                return Err(SpaceError::InvalidSpan);
            }
            Ok((ids.to_vec(), seen.to_vec()))
        }
    }
}

impl<Id: Clone + Eq> Space<Id> {
    pub fn new(ids: Vec<Id>) -> Result<Self, SpaceError<Id>> {
        if !no_duplicates(&ids) {
            return Err(SpaceError::DuplicateIds);
        }
        Ok(Self {
            seen: ids.clone(),
            ids,
            version: 0,
            log: Vec::new(),
            base_version: 0,
        })
    }

    /// 原子应用批次；空批次原样返回，非空成功批次只提交一条日志。
    pub fn apply_batch(&self, ops: &[Op<Id>]) -> Result<Self, SpaceError<Id>> {
        if ops.is_empty() {
            return Ok(self.clone());
        }

        let mut ids = self.ids.clone();
        let mut seen = self.seen.clone();
        for op in ops {
            (ids, seen) = apply_one(&ids, &seen, op)?;
        }

        let version = self.version + 1;
        let mut result = self.clone();
        result.ids = ids;
        result.seen = seen;
        result.version = version;
        result.log.push((version, ops.to_vec()));
        Ok(result)
    }

    pub fn apply_op(&self, op: &Op<Id>) -> Result<Self, SpaceError<Id>> {
        self.apply_batch(std::slice::from_ref(op))
    }

    pub fn member(&self, id: &Id) -> bool {
        contains(&self.ids, id)
    }

    pub fn log_from(&self, from_version: Version) -> Result<Vec<Entry<Id>>, LogError> {
        if from_version > self.version {
            return Err(LogError::FutureVersion(from_version));
        }
        if from_version < self.base_version {
            return Err(LogError::LogTruncated);
        }
        Ok(self
            .log
            .iter()
            .filter(|(version, _)| *version > from_version)
            .cloned()
            .collect())
    }

    pub fn truncate(&self, oldest_live_version: Version) -> Self {
        let version = oldest_live_version.max(self.base_version).min(self.version);
        let mut result = self.clone();
        result.base_version = version;
        result
            .log
            .retain(|(entry_version, _)| *entry_version > version);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use num_bigint::BigInt;
    use num_rational::Ratio;

    fn coord(value: i64) -> super::super::coord::Coord {
        Ratio::from_integer(BigInt::from(value))
    }

    fn retime(id: &'static str) -> Op<&'static str> {
        Op::Retime {
            id,
            old_span: Box::new((coord(0), coord(1))),
            new_span: Box::new((coord(0), coord(2))),
        }
    }

    #[test]
    fn failed_batch_does_not_commit_partial_work() {
        let original = Space::new(vec!["a", "b"]).unwrap();
        let ops = [
            Op::Insert {
                id: "c",
                after_id: Some("a"),
            },
            Op::Delete { id: "ghost" },
        ];
        assert_eq!(
            original.apply_batch(&ops),
            Err(SpaceError::UnknownId("ghost"))
        );
        assert_eq!(original, Space::new(vec!["a", "b"]).unwrap());
    }

    #[test]
    fn successful_batch_commits_one_version_and_one_raw_entry() {
        let original = Space::new(vec!["a", "b"]).unwrap();
        let ops = [
            Op::Insert {
                id: "c",
                after_id: Some("b"),
            },
            Op::Move {
                id: "a",
                after_id: Some("b"),
            },
        ];
        let result = original.apply_batch(&ops).unwrap();
        assert_eq!(result.ids, ["b", "a", "c"]);
        assert_eq!(result.version, 1);
        assert_eq!(result.log, [(1, ops.to_vec())]);
    }

    #[test]
    fn log_horizon_clamps_and_future_errors_take_precedence() {
        let first = Space::new(vec!["a", "b"])
            .unwrap()
            .apply_op(&retime("a"))
            .unwrap();
        let second = first.apply_op(&retime("b")).unwrap();
        let truncated = second.truncate(1);
        assert_eq!(truncated.log_from(3), Err(LogError::FutureVersion(3)));
        assert_eq!(truncated.log_from(0), Err(LogError::LogTruncated));
        assert_eq!(second.truncate(99).base_version, 2);
        assert!(second.truncate(99).log.is_empty());
        assert_eq!(truncated.truncate(0).base_version, 1);
        assert_eq!(truncated.truncate(0).log.len(), 1);
    }
}
