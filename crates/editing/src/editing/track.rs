//! 轨道聚合、永久 Patch 身份墓碑与沿 Space 的 Patch 运输。

use num_traits::{One, ToPrimitive, Zero};

use super::warp_provider::{
    CoordDomain, TempoStep, TrackSpans, WarpConstructionError, WarpProviderError,
};
use crate::temporal::{
    anchor::{Anchor, Metric},
    coord::Coord,
    space::{Entry, Space, Version},
    transport::{self, Error as TransportError, TransportResult},
    warp::{Coverage, Interval, Warp},
};

pub type TrackId = String;
pub type ElemId = String;
pub type PatchId = String;
pub type PatchRef = (TrackId, PatchId);

pub type TrackWarpProvider<'a> =
    dyn FnMut(&CoordDomain, &Entry<ElemId>) -> Result<Warp, WarpProviderError> + 'a;

/// 通用关联表查找；首个匹配键获胜。
pub fn lookup_assoc<'a, K: PartialEq, V>(table: &'a [(K, V)], key: &K) -> Option<&'a V> {
    table
        .iter()
        .find(|(candidate, _)| candidate == key)
        .map(|(_, value)| value)
}

/// 更新首个匹配键；不存在时追加，保留关联表原有顺序。
pub fn put_assoc<K: Clone + PartialEq, V: Clone>(
    table: &[(K, V)],
    key: K,
    value: V,
) -> Vec<(K, V)> {
    let mut result = table.to_vec();
    if let Some((current_key, current_value)) =
        result.iter_mut().find(|(candidate, _)| *candidate == key)
    {
        *current_key = key;
        *current_value = value;
    } else {
        result.push((key, value));
    }
    result
}

/// 删除所有匹配键，保留其余条目顺序。
pub fn remove_assoc<K: Clone + PartialEq, V: Clone>(table: &[(K, V)], key: &K) -> Vec<(K, V)> {
    table
        .iter()
        .filter(|(candidate, _)| candidate != key)
        .cloned()
        .collect()
}

pub fn unique_keys<K: PartialEq>(keys: &[K]) -> bool {
    keys.iter()
        .enumerate()
        .all(|(index, key)| !keys[index + 1..].contains(key))
}

/// 返回列表中首个在后续位置再次出现的键。
pub fn first_duplicate<K: PartialEq>(keys: &[K]) -> Option<&K> {
    keys.iter()
        .enumerate()
        .find(|(index, key)| keys[index + 1..].contains(key))
        .map(|(_, key)| key)
}

pub fn same_key_set<K: PartialEq>(xs: &[K], ys: &[K]) -> bool {
    xs.iter().all(|key| ys.contains(key)) && ys.iter().all(|key| xs.contains(key))
}

/// 取版本号不超过 `version` 的最新记录；同版本时后出现的记录获胜。
pub fn latest_at<T>(table: &[(Version, T)], version: Version) -> Option<(Version, &T)> {
    let mut best: Option<(Version, &T)> = None;
    for (candidate_version, value) in table {
        if *candidate_version <= version
            && best
                .as_ref()
                .is_none_or(|(best_version, _)| candidate_version >= best_version)
        {
            best = Some((*candidate_version, value));
        }
    }
    best
}

/// 取最大版本号记录；同版本时后出现的记录获胜。
pub fn latest_entry<T>(table: &[(Version, T)]) -> Option<(Version, &T)> {
    let mut best: Option<(Version, &T)> = None;
    for (candidate_version, value) in table {
        if best
            .as_ref()
            .is_none_or(|(best_version, _)| candidate_version >= best_version)
        {
            best = Some((*candidate_version, value));
        }
    }
    best
}

/// 保留 `cut` 之后的所有条目，并把 `cut` 处最新基线移到表头。
pub fn truncate_versioned<T: Clone>(table: &[(Version, T)], cut: Version) -> Vec<(Version, T)> {
    let kept = table
        .iter()
        .filter(|(version, _)| *version > cut)
        .cloned()
        .collect::<Vec<_>>();
    match latest_at(table, cut) {
        None => kept,
        Some((version, value)) => {
            let mut result = Vec::with_capacity(kept.len() + 1);
            result.push((version, value.clone()));
            result.extend(kept);
            result
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TrackKind {
    Vocal,
    Tempo,
    Audio,
}

impl TrackKind {
    pub fn coord_domain(self) -> CoordDomain {
        match self {
            Self::Vocal | Self::Tempo => CoordDomain::Tick,
            Self::Audio => CoordDomain::Frame,
        }
    }

    pub fn supports_tempo_derive(self) -> bool {
        matches!(self, Self::Tempo)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TrackElement<V> {
    Content(V),
    Tempo(u64),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EditPatch<Payload> {
    pub id: Option<PatchId>,
    pub track_id: TrackId,
    pub anchor: Anchor<ElemId, CoordDomain>,
    pub channel: String,
    pub base_digest: String,
    pub anchor_version: u64,
    pub payload: Payload,
}

impl<Payload> EditPatch<Payload> {
    pub fn new(
        id: Option<PatchId>,
        track_id: TrackId,
        anchor: Anchor<ElemId, CoordDomain>,
        payload: Payload,
    ) -> Self {
        Self {
            id,
            track_id,
            anchor,
            channel: "default".to_owned(),
            base_digest: String::new(),
            anchor_version: 1,
            payload,
        }
    }
}

impl<Payload> EditPatch<Payload> {
    /// Patch 的持久 ID；尚未挂载时为零长度字符串。
    pub fn pid(&self) -> String {
        self.id.clone().unwrap_or_default()
    }

    /// 取锚点指向的稳定元素 ID；Metric 锚没有单一元素身份。
    pub fn note_id(&self) -> String {
        match &self.anchor {
            Anchor::Ordinal(ordinal) => ordinal.refs.first().cloned().unwrap_or_default(),
            Anchor::Relative(relative) => relative.reference.clone(),
            Anchor::Metric(_) => String::new(),
        }
    }

    /// 锚点是否已对齐到给定版本且所有引用仍然存活。
    pub fn aligned_in(&self, space: &Space<String>) -> bool {
        match &self.anchor {
            Anchor::Ordinal(ordinal) => {
                ordinal.at_version == space.version
                    && ordinal.refs.iter().all(|id| space.ids.contains(id))
            }
            Anchor::Relative(relative) => {
                relative.at_version == space.version && space.ids.contains(&relative.reference)
            }
            Anchor::Metric(metric) => metric.at_version == space.version,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DeadReason {
    TransportResult(Box<TransportResult<ElemId, CoordDomain>>),
    TransportError(TransportError<ElemId, WarpProviderError>),
    EchoMapResult(Box<Coverage>),
    EchoWarpFailed(WarpConstructionError),
    Discarded(String),
}

pub type DeadPatches<Payload> = Vec<(EditPatch<Payload>, DeadReason)>;
pub type TransportedPatches<Payload> = (Vec<EditPatch<Payload>>, DeadPatches<Payload>);

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Delta<T> {
    Upsert(T),
    Delete,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SideChanges<V, Payload> {
    pub elements: Vec<(ElemId, Delta<TrackElement<V>>)>,
    pub span_snapshot: Vec<(ElemId, Delta<Interval>)>,
    pub patches_remove: Vec<PatchId>,
    pub patches_add: Vec<EditPatch<Payload>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TrackError {
    DuplicateTrackIds,
    ElementsTableMismatch,
    SpansTableMismatch,
    InvalidTrackSpan { id: ElemId, span: Box<Interval> },
    MissingPatchId,
    DuplicatePatchId(PatchId),
    PatchTrackMismatch { expected: TrackId, actual: TrackId },
    UnregisteredPatchId(PatchId),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Track<V, Meta, Extras, Payload> {
    pub id: TrackId,
    pub kind: TrackKind,
    pub name: Option<String>,
    pub metadata: Meta,
    pub extras: Extras,
    pub space: Space<ElemId>,
    pub spans_by_version: TrackSpans<ElemId>,
    pub version_clock: Vec<(Version, Version)>,
    pub elements_by_id: Vec<(ElemId, TrackElement<V>)>,
    pub patches: Vec<EditPatch<Payload>>,
    pub dead_patches: Vec<(EditPatch<Payload>, DeadReason)>,
    /// 永久身份墓碑：坟场排空和旁表移除均不得清除。
    pub seen_patch_ids: Vec<PatchId>,
}

pub fn apply_deltas<T: Clone>(
    table: &[(ElemId, T)],
    deltas: &[(ElemId, Delta<T>)],
) -> Vec<(ElemId, T)> {
    let mut result = table.to_vec();
    for (id, delta) in deltas {
        result = match delta {
            Delta::Upsert(value) => put_assoc(&result, id.clone(), value.clone()),
            Delta::Delete => remove_assoc(&result, id),
        };
    }
    result
}

pub fn valid_span(span: &Interval) -> bool {
    Coord::zero() <= span.0 && span.0 < span.1
}

pub fn check_spans(spans: &[(ElemId, Interval)]) -> Result<(), TrackError> {
    for (id, span) in spans {
        if !valid_span(span) {
            return Err(TrackError::InvalidTrackSpan {
                id: id.clone(),
                span: Box::new(span.clone()),
            });
        }
    }
    Ok(())
}

/// 校验新 Patch 的 ID、轨道归属和批内唯一性。
pub fn validate_new_patches<Payload>(
    track_id: &TrackId,
    seen: &[PatchId],
    patches: &[EditPatch<Payload>],
) -> Result<(), TrackError> {
    for (index, patch) in patches.iter().enumerate() {
        let Some(patch_id) = patch.id.as_ref() else {
            return Err(TrackError::MissingPatchId);
        };
        if patch.track_id != *track_id {
            return Err(TrackError::PatchTrackMismatch {
                expected: track_id.clone(),
                actual: patch.track_id.clone(),
            });
        }
        if seen.contains(patch_id)
            || patches[index + 1..]
                .iter()
                .any(|other| other.id.as_ref() == Some(patch_id))
        {
            return Err(TrackError::DuplicatePatchId(patch_id.clone()));
        }
    }
    Ok(())
}

/// 校验已入库 Patch 的归属、唯一性和永久墓碑登记。
pub fn validate_stored_patches<Payload>(
    track_id: &TrackId,
    seen: &[PatchId],
    patches: &[EditPatch<Payload>],
) -> Result<(), TrackError> {
    for (index, patch) in patches.iter().enumerate() {
        let Some(patch_id) = patch.id.as_ref() else {
            return Err(TrackError::MissingPatchId);
        };
        if patch.track_id != *track_id {
            return Err(TrackError::PatchTrackMismatch {
                expected: track_id.clone(),
                actual: patch.track_id.clone(),
            });
        }
        if patches[index + 1..]
            .iter()
            .any(|other| other.id.as_ref() == Some(patch_id))
        {
            return Err(TrackError::DuplicatePatchId(patch_id.clone()));
        }
        if !seen.contains(patch_id) {
            return Err(TrackError::UnregisteredPatchId(patch_id.clone()));
        }
    }
    Ok(())
}

pub fn metric_anchors<Payload>(patches: &[EditPatch<Payload>]) -> Vec<Metric<CoordDomain>> {
    patches
        .iter()
        .filter_map(|patch| match &patch.anchor {
            Anchor::Metric(metric) => Some(metric.clone()),
            Anchor::Ordinal(_) | Anchor::Relative(_) => None,
        })
        .collect()
}

/// 单条 Patch 沿轨道 Space 运输；非 Metric 锚不需要 provider。
pub fn transport_one<Payload>(
    patch: &EditPatch<Payload>,
    space: &Space<ElemId>,
    provider: Option<&mut TrackWarpProvider<'_>>,
) -> Result<TransportResult<ElemId, CoordDomain>, TransportError<ElemId, WarpProviderError>> {
    match (&patch.anchor, provider) {
        (Anchor::Metric(_), None) => Err(TransportError::WarpProviderRequired),
        (_, Some(provider)) if matches!(patch.anchor, Anchor::Metric(_)) => {
            transport::transport(&patch.anchor, space, provider)
        }
        _ => transport::transport(&patch.anchor, space, |_, _| {
            Err(WarpProviderError::WarpProviderRequired)
        }),
    }
}

/// 把非负整数坐标转回自然数 tick。
pub fn coord_to_tick(coord: &Coord) -> Option<u64> {
    if coord.denom().is_one() {
        coord.numer().to_u64()
    } else {
        None
    }
}

fn sort_tempo_steps(steps: &[TempoStep]) -> Vec<TempoStep> {
    let mut sorted = Vec::with_capacity(steps.len());
    for step in steps {
        let position = sorted
            .iter()
            .position(|other: &TempoStep| step.0 < other.0)
            .unwrap_or(sorted.len());
        sorted.insert(position, *step);
    }
    sorted
}

impl<V, Meta, Extras, Payload> Track<V, Meta, Extras, Payload> {
    /// 构造空轨道：Space、快照、时钟、元素表和 Patch 表均为空。
    pub fn new(id: TrackId, kind: TrackKind, metadata: Meta, extras: Extras) -> Self {
        Self {
            id,
            kind,
            name: None,
            metadata,
            extras,
            space: Space {
                ids: Vec::new(),
                seen: Vec::new(),
                version: 0,
                log: Vec::new(),
                base_version: 0,
            },
            spans_by_version: Vec::new(),
            version_clock: Vec::new(),
            elements_by_id: Vec::new(),
            patches: Vec::new(),
            dead_patches: Vec::new(),
            seen_patch_ids: Vec::new(),
        }
    }

    pub fn coord_domain(&self) -> CoordDomain {
        self.kind.coord_domain()
    }

    /// 最新快照可能落后于 Space 版本，因为 Move-only 批次不写快照。
    pub fn latest_spans(&self) -> &[(ElemId, Interval)] {
        latest_entry(&self.spans_by_version).map_or(&[], |(_, spans)| spans)
    }

    pub fn spans_at(&self, version: Version) -> &[(ElemId, Interval)] {
        super::warp_provider::spans_at(&self.spans_by_version, version)
    }

    pub fn edit_version_at(&self, version: Version) -> Option<Version> {
        latest_at(&self.version_clock, version).map(|(_, edit_version)| *edit_version)
    }

    /// 纯内容编辑不递增 Space 版本，也不覆写已有 clock 条目。
    pub fn record_clock(
        &self,
        new_space_version: Version,
        new_edit_version: Version,
    ) -> Vec<(Version, Version)> {
        if new_space_version == self.space.version {
            self.version_clock.clone()
        } else {
            put_assoc(&self.version_clock, new_space_version, new_edit_version)
        }
    }

    /// 校验三表键集和最新区间表，不检查 Patch 身份。
    pub fn validate_state(&self) -> Result<(), TrackError> {
        let live_ids = self.space.ids.iter().collect::<Vec<_>>();
        let elem_ids = self
            .elements_by_id
            .iter()
            .map(|(id, _)| id)
            .collect::<Vec<_>>();
        let span_list = self.latest_spans();
        let span_ids = span_list.iter().map(|(id, _)| id).collect::<Vec<_>>();
        if !unique_keys(&live_ids) {
            Err(TrackError::DuplicateTrackIds)
        } else if !unique_keys(&elem_ids) || !same_key_set(&live_ids, &elem_ids) {
            Err(TrackError::ElementsTableMismatch)
        } else if !unique_keys(&span_ids) || !same_key_set(&live_ids, &span_ids) {
            Err(TrackError::SpansTableMismatch)
        } else {
            check_spans(span_list)
        }
    }

    /// 当前状态的精确 tempo 阶梯；相同 tick 保持最新区间表中的顺序。
    pub fn current_tempo_steps(&self) -> Vec<TempoStep> {
        let raw = self
            .latest_spans()
            .iter()
            .filter_map(|(id, (start, _stop))| {
                match (coord_to_tick(start), lookup_assoc(&self.elements_by_id, id)) {
                    (Some(tick), Some(TrackElement::Tempo(milli))) => Some((tick, *milli)),
                    _ => None,
                }
            })
            .collect::<Vec<_>>();
        sort_tempo_steps(&raw)
    }
}

impl<V: Clone, Meta: Clone, Extras: Clone, Payload: Clone> Track<V, Meta, Extras, Payload> {
    /// 同步元素、区间快照和写前 Patch 移除；不在此处挂载 patches_add。
    pub fn sync(&self, new_space_version: Version, changes: &SideChanges<V, Payload>) -> Self {
        let mut result = self.clone();
        if !changes.elements.is_empty() {
            result.elements_by_id = apply_deltas(&self.elements_by_id, &changes.elements);
        }
        if !changes.span_snapshot.is_empty() {
            let next_spans = apply_deltas(self.latest_spans(), &changes.span_snapshot);
            result.spans_by_version =
                put_assoc(&self.spans_by_version, new_space_version, next_spans);
        }
        if !changes.patches_remove.is_empty() {
            result.patches.retain(|patch| match &patch.id {
                Some(patch_id) => !changes.patches_remove.contains(patch_id),
                None => true,
            });
        }
        result
    }

    /// 预登记永久 Patch ID；校验失败时不返回任何部分写入状态。
    pub fn reserve_patches(&self, patches: &[EditPatch<Payload>]) -> Result<Self, TrackError> {
        validate_new_patches(&self.id, &self.seen_patch_ids, patches)?;
        let mut result = self.clone();
        result
            .seen_patch_ids
            .extend(patches.iter().filter_map(|patch| patch.id.clone()));
        Ok(result)
    }

    /// 校验存活和坟场 Patch 的归属、ID 唯一性及永久登记。
    pub fn validate_identity_state(&self) -> Result<(), TrackError> {
        if let Some(patch_id) = first_duplicate(&self.seen_patch_ids) {
            return Err(TrackError::DuplicatePatchId(patch_id.clone()));
        }
        let mut stored = self.patches.clone();
        stored.extend(self.dead_patches.iter().map(|(patch, _)| patch.clone()));
        validate_stored_patches(&self.id, &self.seen_patch_ids, &stored)
    }

    pub fn validate_full_state(&self) -> Result<(), TrackError> {
        self.validate_state()?;
        self.validate_identity_state()
    }

    /// 精确划分存活与死亡 Patch，两个列表分别保持原输入顺序。
    pub fn transport_patches(
        &self,
        mut provider: Option<&mut TrackWarpProvider<'_>>,
    ) -> TransportedPatches<Payload> {
        let mut survivors = Vec::new();
        let mut dead = Vec::new();
        for patch in &self.patches {
            match transport_one(patch, &self.space, provider.as_deref_mut()) {
                Ok(TransportResult::Ok(anchor)) => survivors.push(EditPatch {
                    anchor,
                    ..patch.clone()
                }),
                Ok(result) => {
                    dead.push((patch.clone(), DeadReason::TransportResult(Box::new(result))))
                }
                Err(error) => dead.push((patch.clone(), DeadReason::TransportError(error))),
            }
        }
        (survivors, dead)
    }

    /// 同步截断 Space、区间快照和版本时钟，后两者保留最新基线。
    pub fn truncate(&self, oldest_live_version: Version) -> Self {
        Self {
            space: self.space.truncate(oldest_live_version),
            spans_by_version: truncate_versioned(&self.spans_by_version, oldest_live_version),
            version_clock: truncate_versioned(&self.version_clock, oldest_live_version),
            ..self.clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use num_bigint::BigInt;
    use num_rational::Ratio;

    use super::*;
    use crate::temporal::{anchor::Ordinal, op::Op, transport::UndefinedReason};

    fn coord(value: i64) -> Coord {
        Coord::from_integer(BigInt::from(value))
    }

    fn ordinal_patch(id: &str, reference: &str, at_version: Version) -> EditPatch<()> {
        EditPatch::new(
            Some(id.to_owned()),
            "track".to_owned(),
            Anchor::Ordinal(Ordinal {
                refs: vec![reference.to_owned()],
                adjacent: false,
                at_version,
            }),
            (),
        )
    }

    #[test]
    fn versioned_tables_choose_latest_duplicate_and_keep_baseline() {
        let table = vec![
            (2, "first"),
            (1, "older"),
            (2, "last"),
            (4, "future"),
            (3, "third"),
        ];
        assert_eq!(latest_at(&table, 0), None);
        assert_eq!(latest_at(&table, 2), Some((2, &"last")));
        assert_eq!(latest_entry(&table), Some((4, &"future")));
        assert_eq!(
            truncate_versioned(&table, 2),
            vec![(2, "last"), (4, "future"), (3, "third")]
        );
        assert_eq!(truncate_versioned(&table, 4), vec![(4, "future")]);
    }

    #[test]
    fn patch_identity_tombstones_survive_patch_removal() {
        let track = Track::<(), (), (), ()>::new("track".to_owned(), TrackKind::Vocal, (), ());
        let live = ordinal_patch("live", "a", 0);
        let dead = ordinal_patch("dead", "b", 0);
        let reserved = track
            .reserve_patches(&[live.clone(), dead.clone()])
            .unwrap();
        let mut stored = reserved.clone();
        stored.patches.push(live.clone());
        stored
            .dead_patches
            .push((dead, DeadReason::Discarded("test".to_owned())));
        assert_eq!(stored.validate_identity_state(), Ok(()));

        stored.patches.clear();
        stored.dead_patches.clear();
        assert_eq!(stored.validate_identity_state(), Ok(()));
        assert_eq!(stored.seen_patch_ids, ["live", "dead"]);
        let before = stored.clone();
        assert_eq!(
            stored.reserve_patches(std::slice::from_ref(&live)),
            Err(TrackError::DuplicatePatchId("live".to_owned()))
        );
        assert_eq!(stored, before);

        let mut unregistered = track;
        unregistered.patches.push(live);
        assert_eq!(
            unregistered.validate_identity_state(),
            Err(TrackError::UnregisteredPatchId("live".to_owned()))
        );
    }

    #[test]
    fn transport_conserves_patch_order_and_death_reasons() {
        let space = Space::new(vec!["a".to_owned(), "gone".to_owned(), "b".to_owned()])
            .unwrap()
            .apply_op(&Op::Delete {
                id: "gone".to_owned(),
            })
            .unwrap();
        let metric = EditPatch::new(
            Some("metric".to_owned()),
            "track".to_owned(),
            Anchor::Metric(Metric {
                coord: CoordDomain::Tick,
                start: coord(0),
                stop: coord(1),
                at_version: 0,
            }),
            (),
        );
        let track = Track {
            space: space.clone(),
            patches: vec![
                ordinal_patch("first", "a", 0),
                ordinal_patch("deleted", "gone", 0),
                metric,
                ordinal_patch("last", "b", 0),
            ],
            ..Track::<(), (), (), ()>::new("track".to_owned(), TrackKind::Vocal, (), ())
        };
        let (survivors, dead) = track.transport_patches(None);
        assert_eq!(survivors.len() + dead.len(), track.patches.len());
        assert_eq!(
            survivors
                .iter()
                .map(|patch| patch.id.as_deref())
                .collect::<Vec<_>>(),
            [Some("first"), Some("last")]
        );
        assert!(survivors.iter().all(|patch| match &patch.anchor {
            Anchor::Ordinal(ordinal) => ordinal.at_version == space.version,
            _ => false,
        }));
        assert_eq!(
            dead.iter()
                .map(|(patch, _)| patch.id.as_deref())
                .collect::<Vec<_>>(),
            [Some("deleted"), Some("metric")]
        );
        assert_eq!(
            dead[0].1,
            DeadReason::TransportResult(Box::new(TransportResult::Undefined(
                UndefinedReason::Deleted("gone".to_owned())
            )))
        );
        assert_eq!(
            dead[1].1,
            DeadReason::TransportError(TransportError::WarpProviderRequired)
        );
    }

    #[test]
    fn current_tempo_steps_filters_coordinates_and_stably_sorts() {
        let mut track = Track::<(), (), (), ()>::new("track".to_owned(), TrackKind::Tempo, (), ());
        track.spans_by_version = vec![(
            1,
            vec![
                ("late".to_owned(), (coord(4), coord(5))),
                ("first".to_owned(), (coord(1), coord(2))),
                ("second".to_owned(), (coord(1), coord(3))),
                (
                    "fraction".to_owned(),
                    (Ratio::new(BigInt::from(1), BigInt::from(2)), coord(2)),
                ),
                ("negative".to_owned(), (coord(-1), coord(2))),
            ],
        )];
        track.elements_by_id = vec![
            ("late".to_owned(), TrackElement::Tempo(120_000)),
            ("first".to_owned(), TrackElement::Tempo(100_000)),
            ("second".to_owned(), TrackElement::Tempo(110_000)),
            ("fraction".to_owned(), TrackElement::Tempo(90_000)),
            ("negative".to_owned(), TrackElement::Tempo(80_000)),
        ];
        assert_eq!(
            track.current_tempo_steps(),
            [(1, 100_000), (1, 110_000), (4, 120_000)]
        );
    }
}
