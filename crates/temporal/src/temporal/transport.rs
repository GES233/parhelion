//! 沿版本日志运输锚身份，并用显式 provider 折叠 Metric Warp。

use super::{
    anchor::{Anchor, Metric, Ordinal, Relative},
    op::Op,
    space::{Entry, LogError, Space, Version},
    warp::{Coverage, Interval, Warp},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Error<Id, ProviderError> {
    FutureVersion(Version),
    LogTruncated,
    UnknownRef(Id),
    Provider(ProviderError),
    WarpProviderRequired,
    InvalidInterval,
    InvalidLog,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum UndefinedReason<Id> {
    Deleted(Id),
    BoundaryMerged,
    AdjacencyBroken,
    OutsideWarp,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TransportResult<Id, CoordTag> {
    Ok(Anchor<Id, CoordTag>),
    Clip {
        covered: Vec<Metric<CoordTag>>,
        lost: Vec<Interval>,
    },
    Ambiguous(Vec<Anchor<Id, CoordTag>>),
    Undefined(UndefinedReason<Id>),
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum CoreResult<Value, Id> {
    Ok(Value),
    Undefined(UndefinedReason<Id>),
}

fn remap_error<Id, ProviderError>(error: LogError) -> Error<Id, ProviderError> {
    match error {
        LogError::FutureVersion(version) => Error::FutureVersion(version),
        LogError::LogTruncated => Error::LogTruncated,
    }
}

fn first_missing<'a, Id: Eq>(ids: &[Id], refs: &'a [Id]) -> Option<&'a Id> {
    refs.iter().find(|reference| !ids.contains(reference))
}

fn first_late_ref<'a, Id: Eq>(refs: &[Id], late: &'a [Id]) -> Option<&'a Id> {
    late.iter().find(|id| refs.contains(id))
}

fn index_of<Id: Eq>(id: &Id, ids: &[Id]) -> usize {
    ids.iter()
        .position(|candidate| candidate == id)
        .unwrap_or(0)
}

fn consecutive<Id: Eq>(refs: &[Id], ids: &[Id]) -> bool {
    let mut indices = refs
        .iter()
        .map(|reference| index_of(reference, ids))
        .collect::<Vec<_>>();
    indices.sort_unstable();
    let Some(first) = indices.first().copied() else {
        return true;
    };
    indices
        .iter()
        .enumerate()
        .all(|(offset, index)| *index == first + offset)
}

fn merge_refs<Id: Clone + Eq>(merge_ids: &[Id], into: &Id, refs: &[Id]) -> Vec<Id> {
    let mut result = Vec::with_capacity(refs.len());
    let mut done = false;
    for reference in refs {
        if merge_ids.contains(reference) {
            if !done {
                result.push(into.clone());
                done = true;
            }
        } else {
            result.push(reference.clone());
        }
    }
    result
}

fn remap_refs<Id: Clone + Eq, ProviderError>(
    refs: &[Id],
    op: &Op<Id>,
) -> Result<CoreResult<Vec<Id>, Id>, Error<Id, ProviderError>> {
    match op {
        Op::Delete { id } => {
            if refs.contains(id) {
                Ok(CoreResult::Undefined(UndefinedReason::Deleted(id.clone())))
            } else {
                Ok(CoreResult::Ok(refs.to_vec()))
            }
        }
        Op::Insert { id, .. } => {
            if refs.contains(id) {
                Err(Error::UnknownRef(id.clone()))
            } else {
                Ok(CoreResult::Ok(refs.to_vec()))
            }
        }
        Op::Split { id, children } => {
            let Some((first, rest)) = children.split_first() else {
                return Err(Error::InvalidLog);
            };
            if let Some(late) = first_late_ref(refs, rest) {
                return Err(Error::UnknownRef(late.clone()));
            }
            Ok(CoreResult::Ok(
                refs.iter()
                    .map(|reference| {
                        if reference == id {
                            first.clone()
                        } else {
                            reference.clone()
                        }
                    })
                    .collect(),
            ))
        }
        Op::Merge { ids, into } => Ok(CoreResult::Ok(merge_refs(ids, into, refs))),
        Op::Move { .. } | Op::Retime { .. } => Ok(CoreResult::Ok(refs.to_vec())),
    }
}

fn remap_all<Id: Clone + Eq, ProviderError>(
    refs: &[Id],
    ops: &[Op<Id>],
) -> Result<CoreResult<Vec<Id>, Id>, Error<Id, ProviderError>> {
    let mut refs = refs.to_vec();
    for op in ops {
        match remap_refs(&refs, op)? {
            CoreResult::Ok(remapped) => refs = remapped,
            CoreResult::Undefined(reason) => return Ok(CoreResult::Undefined(reason)),
        }
    }
    Ok(CoreResult::Ok(refs))
}

fn finish_ordinal<Id: Clone + Eq, ProviderError>(
    anchor: &Ordinal<Id>,
    space: &Space<Id>,
    refs: Vec<Id>,
) -> Result<CoreResult<Ordinal<Id>, Id>, Error<Id, ProviderError>> {
    if let Some(missing) = first_missing(&space.ids, &refs) {
        return Err(Error::UnknownRef(missing.clone()));
    }
    if anchor.adjacent && refs.len() < anchor.refs.len() {
        return Ok(CoreResult::Undefined(UndefinedReason::BoundaryMerged));
    }
    if anchor.adjacent && !consecutive(&refs, &space.ids) {
        return Ok(CoreResult::Undefined(UndefinedReason::AdjacencyBroken));
    }
    Ok(CoreResult::Ok(Ordinal {
        refs,
        adjacent: anchor.adjacent,
        at_version: space.version,
    }))
}

fn transport_ordinal_core<Id: Clone + Eq, ProviderError>(
    anchor: &Ordinal<Id>,
    space: &Space<Id>,
) -> Result<CoreResult<Ordinal<Id>, Id>, Error<Id, ProviderError>> {
    let entries = space.log_from(anchor.at_version).map_err(remap_error)?;
    let ops = entries
        .iter()
        .flat_map(|(_, ops)| ops.iter().cloned())
        .collect::<Vec<_>>();
    match remap_all(&anchor.refs, &ops)? {
        CoreResult::Undefined(reason) => Ok(CoreResult::Undefined(reason)),
        CoreResult::Ok(refs) => finish_ordinal(anchor, space, refs),
    }
}

fn ordinal_result<Id, CoordTag, ProviderError>(
    result: Result<CoreResult<Ordinal<Id>, Id>, Error<Id, ProviderError>>,
) -> Result<TransportResult<Id, CoordTag>, Error<Id, ProviderError>> {
    match result? {
        CoreResult::Undefined(reason) => Ok(TransportResult::Undefined(reason)),
        CoreResult::Ok(ordinal) => Ok(TransportResult::Ok(Anchor::Ordinal(ordinal))),
    }
}

fn transport_relative_core<Id: Clone + Eq, ProviderError>(
    anchor: &Relative<Id>,
    space: &Space<Id>,
) -> Result<CoreResult<Relative<Id>, Id>, Error<Id, ProviderError>> {
    let probe = Ordinal {
        refs: vec![anchor.reference.clone()],
        adjacent: false,
        at_version: anchor.at_version,
    };
    match transport_ordinal_core(&probe, space)? {
        CoreResult::Undefined(reason) => Ok(CoreResult::Undefined(reason)),
        CoreResult::Ok(ordinal) => {
            let [reference] = ordinal.refs.as_slice() else {
                return Err(Error::InvalidLog);
            };
            Ok(CoreResult::Ok(Relative {
                reference: reference.clone(),
                from_offset: anchor.from_offset.clone(),
                to_offset: anchor.to_offset.clone(),
                at_version: ordinal.at_version,
            }))
        }
    }
}

fn relative_result<Id, CoordTag, ProviderError>(
    result: Result<CoreResult<Relative<Id>, Id>, Error<Id, ProviderError>>,
) -> Result<TransportResult<Id, CoordTag>, Error<Id, ProviderError>> {
    match result? {
        CoreResult::Undefined(reason) => Ok(TransportResult::Undefined(reason)),
        CoreResult::Ok(relative) => Ok(TransportResult::Ok(Anchor::Relative(relative))),
    }
}

/// oldest-first 折叠；每条 entry 的新 Warp 是外层，已有累计 Warp 是内层。
pub fn fold_warp<Id: Clone + Eq, CoordTag, ProviderError, F>(
    coord: &CoordTag,
    space: &Space<Id>,
    from_version: Version,
    mut provider: F,
) -> Result<Warp, Error<Id, ProviderError>>
where
    F: FnMut(&CoordTag, &Entry<Id>) -> Result<Warp, ProviderError>,
{
    let entries = space.log_from(from_version).map_err(remap_error)?;
    let mut accumulated = Warp::Identity;
    for entry in &entries {
        let warp = provider(coord, entry).map_err(Error::Provider)?;
        accumulated = Warp::compose(&warp, &accumulated);
    }
    Ok(accumulated)
}

fn transport_metric<Id: Clone + Eq, CoordTag: Clone, ProviderError, F>(
    anchor: &Metric<CoordTag>,
    space: &Space<Id>,
    provider: F,
) -> Result<TransportResult<Id, CoordTag>, Error<Id, ProviderError>>
where
    F: FnMut(&CoordTag, &Entry<Id>) -> Result<Warp, ProviderError>,
{
    if anchor.stop < anchor.start {
        return Err(Error::InvalidInterval);
    }
    let total = fold_warp(&anchor.coord, space, anchor.at_version, provider)?;
    match total.map_interval(&anchor.start, &anchor.stop) {
        Err(_) => Err(Error::InvalidInterval),
        Ok(Coverage::Undefined) => Ok(TransportResult::Undefined(UndefinedReason::OutsideWarp)),
        Ok(Coverage::Ok((start, stop))) => Ok(TransportResult::Ok(Anchor::Metric(Metric {
            coord: anchor.coord.clone(),
            start,
            stop,
            at_version: space.version,
        }))),
        Ok(Coverage::Clip { covered, lost }) => Ok(TransportResult::Clip {
            covered: covered
                .into_iter()
                .map(|(start, stop)| Metric {
                    coord: anchor.coord.clone(),
                    start,
                    stop,
                    at_version: space.version,
                })
                .collect(),
            lost,
        }),
    }
}

pub fn transport<Id: Clone + Eq, CoordTag: Clone, ProviderError, F>(
    anchor: &Anchor<Id, CoordTag>,
    space: &Space<Id>,
    provider: F,
) -> Result<TransportResult<Id, CoordTag>, Error<Id, ProviderError>>
where
    F: FnMut(&CoordTag, &Entry<Id>) -> Result<Warp, ProviderError>,
{
    match anchor {
        Anchor::Ordinal(ordinal) => ordinal_result(transport_ordinal_core(ordinal, space)),
        Anchor::Relative(relative) => relative_result(transport_relative_core(relative, space)),
        Anchor::Metric(metric) => transport_metric(metric, space, provider),
    }
}

pub fn transport_no_provider<Id: Clone + Eq, CoordTag: Clone>(
    anchor: &Anchor<Id, CoordTag>,
    space: &Space<Id>,
) -> Result<TransportResult<Id, CoordTag>, Error<Id, ()>> {
    match anchor {
        Anchor::Ordinal(ordinal) => ordinal_result(transport_ordinal_core(ordinal, space)),
        Anchor::Relative(relative) => relative_result(transport_relative_core(relative, space)),
        Anchor::Metric(_) => Err(Error::WarpProviderRequired),
    }
}
