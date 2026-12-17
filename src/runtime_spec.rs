//! 轻量纯状态机：渲染任务、混音路由、全局旋钮门禁与轨道 globals 同步。
//!
//! 本模块只建模纯值语义，不持有渲染进程、音频设备或任何宿主状态。

use num_bigint::BigInt;
use num_traits::{One, Zero};

use crate::{history::NodeId, temporal::coord::Coord};

fn one() -> Coord {
    Coord::from_integer(BigInt::one())
}

// ============================================================
// 1. RenderJob 五态纯值状态机
// ============================================================

/// 渲染任务的五种状态；`completed` / `failed` / `cancelled` 为终态。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RenderJobStatus {
    Queued,
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl RenderJobStatus {
    /// 终态拒绝一切后续状态转移。
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

/// 渲染任务领域值：钉住提交时的 `sourcePin`。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RenderJob<Artifact, Error> {
    pub id: String,
    pub project_id: String,
    pub source_pin: NodeId,
    pub status: RenderJobStatus,
    pub artifact: Option<Artifact>,
    pub error: Option<Error>,
}

/// 渲染任务构造与状态转移错误。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RenderJobError {
    EmptyJobId,
    EmptyProjectId,
    MissingArtifact,
    MissingFailureReason,
    InvalidTransition(RenderJobStatus, RenderJobStatus),
}

impl<Artifact, Error> RenderJob<Artifact, Error> {
    /// 结构不变量：标识非空，且产物/错误字段与状态严格对应。
    pub fn is_valid(&self) -> bool {
        if self.id.is_empty() || self.project_id.is_empty() {
            return false;
        }
        match self.status {
            RenderJobStatus::Queued | RenderJobStatus::Running | RenderJobStatus::Cancelled => {
                self.artifact.is_none() && self.error.is_none()
            }
            RenderJobStatus::Completed => self.artifact.is_some() && self.error.is_none(),
            RenderJobStatus::Failed => self.artifact.is_none() && self.error.is_some(),
        }
    }
}

impl<Artifact, Error> RenderJob<Artifact, Error> {
    /// 创建钉住 `sourcePin` 的排队中渲染任务。
    pub fn new(id: String, project_id: String, source_pin: NodeId) -> Result<Self, RenderJobError> {
        if id.is_empty() {
            return Err(RenderJobError::EmptyJobId);
        }
        if project_id.is_empty() {
            return Err(RenderJobError::EmptyProjectId);
        }
        Ok(Self {
            id,
            project_id,
            source_pin,
            status: RenderJobStatus::Queued,
            artifact: None,
            error: None,
        })
    }
}

impl<Artifact: Clone, Error: Clone> RenderJob<Artifact, Error> {
    /// 把排队中任务转移为运行中。
    pub fn start(&self) -> Result<Self, RenderJobError> {
        match self.status {
            RenderJobStatus::Queued => Ok(Self {
                status: RenderJobStatus::Running,
                ..self.clone()
            }),
            status => Err(RenderJobError::InvalidTransition(
                status,
                RenderJobStatus::Running,
            )),
        }
    }

    /// 用渲染制品完成运行中任务（缺少制品时拒绝）。
    pub fn complete(&self, artifact: Option<Artifact>) -> Result<Self, RenderJobError> {
        match self.status {
            RenderJobStatus::Running => match artifact {
                Some(artifact) => Ok(Self {
                    status: RenderJobStatus::Completed,
                    artifact: Some(artifact),
                    error: None,
                    ..self.clone()
                }),
                None => Err(RenderJobError::MissingArtifact),
            },
            status => Err(RenderJobError::InvalidTransition(
                status,
                RenderJobStatus::Completed,
            )),
        }
    }

    /// 用失败原因终止运行中任务（缺少原因时拒绝）。
    pub fn fail(&self, reason: Option<Error>) -> Result<Self, RenderJobError> {
        match self.status {
            RenderJobStatus::Running => match reason {
                Some(reason) => Ok(Self {
                    status: RenderJobStatus::Failed,
                    artifact: None,
                    error: Some(reason),
                    ..self.clone()
                }),
                None => Err(RenderJobError::MissingFailureReason),
            },
            status => Err(RenderJobError::InvalidTransition(
                status,
                RenderJobStatus::Failed,
            )),
        }
    }

    /// 协作取消排队中或运行中任务；终态不可再次取消。
    pub fn cancel(&self) -> Result<Self, RenderJobError> {
        match self.status {
            RenderJobStatus::Queued | RenderJobStatus::Running => Ok(Self {
                status: RenderJobStatus::Cancelled,
                ..self.clone()
            }),
            status => Err(RenderJobError::InvalidTransition(
                status,
                RenderJobStatus::Cancelled,
            )),
        }
    }
}

// ============================================================
// 2. Mix 配置校验与 solo/mute 路由
// ============================================================

/// 轨道持久化 mix 配置。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TrackMix {
    pub gain: Coord,
    pub pan: Coord,
    pub mute: bool,
    pub solo: bool,
}

impl Default for TrackMix {
    fn default() -> Self {
        Self {
            gain: one(),
            pan: Coord::zero(),
            mute: false,
            solo: false,
        }
    }
}

impl TrackMix {
    /// 合法域：`gain >= 0` 且 `-1 <= pan <= 1`。
    pub fn validate(&self) -> bool {
        let zero = Coord::zero();
        let one = one();
        let minus_one = -one.clone();
        zero <= self.gain && minus_one <= self.pan && self.pan <= one
    }
}

/// 参与 solo/mute 路由的抽象轨道条目（载荷对路由完全不透明）。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RoutableTrack<Payload> {
    pub track_id: String,
    pub mix: TrackMix,
    pub payload: Payload,
}

/// 仅修改载荷而不触碰 `trackId` 与 `mix`。
pub fn map_payload<A, B>(track: RoutableTrack<A>, f: impl FnOnce(A) -> B) -> RoutableTrack<B> {
    RoutableTrack {
        track_id: track.track_id,
        mix: track.mix,
        payload: f(track.payload),
    }
}

/// 按 `trackId` 升序稳定排序（相等 `trackId` 保留原顺序）。
pub fn sort_by_track_id<Payload: Clone>(
    tracks: &[RoutableTrack<Payload>],
) -> Vec<RoutableTrack<Payload>> {
    let mut sorted = tracks.to_vec();
    sorted.sort_by(|left, right| left.track_id.cmp(&right.track_id));
    sorted
}

/// 单条轨道在已知是否存在 solo 轨时的发声判定。
pub fn is_audible<Payload>(has_solo: bool, track: &RoutableTrack<Payload>) -> bool {
    !track.mix.mute && (!has_solo || track.mix.solo)
}

/// `MixPipeline.audible_tracks/1` 纯投影：先排序，再按 solo/mute 过滤。
pub fn audible_tracks<Payload: Clone>(
    tracks: &[RoutableTrack<Payload>],
) -> Vec<RoutableTrack<Payload>> {
    let sorted = sort_by_track_id(tracks);
    let has_solo = sorted.iter().any(|track| track.mix.solo);
    sorted
        .into_iter()
        .filter(|track| is_audible(has_solo, track))
        .collect()
}

// ============================================================
// 3. Globals 门禁与轨道 Extras 同步
// ============================================================

/// 全局旋钮值：精确有理数或符号枚举值。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GlobalValue {
    Num(Coord),
    Sym(String),
}

/// 引擎能力声明中的单键规格。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GlobalSpec {
    Range(Coord, Coord),
    Enum(Vec<String>),
}

/// Globals 门禁失败原因。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GlobalReason {
    UnknownGlobal,
    NotANumber,
    OutOfRange(Coord, Coord),
    NotInEnum(Vec<String>),
}

/// 单条 globals 门禁失败记录。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GlobalEntry {
    pub key: String,
    pub reason: GlobalReason,
}

/// Globals 门禁总裁决（无短路聚合，单条一票否决）。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GlobalsVerdict {
    Passed,
    Vetoed(Vec<GlobalEntry>),
}

/// 校验单个值是否符合声明的 `GlobalSpec`。
// 错误值保留完整越界范围与枚举列表，便于上层直接报告；不为缩减 Err 尺寸而丢失证据。
#[allow(clippy::result_large_err)]
pub fn conform(spec: &GlobalSpec, value: &GlobalValue) -> Result<(), GlobalReason> {
    match (spec, value) {
        (GlobalSpec::Range(lo, hi), GlobalValue::Num(x)) => {
            if lo <= x && x <= hi {
                Ok(())
            } else {
                Err(GlobalReason::OutOfRange(lo.clone(), hi.clone()))
            }
        }
        (GlobalSpec::Range(_, _), GlobalValue::Sym(_)) => Err(GlobalReason::NotANumber),
        (GlobalSpec::Enum(allowed), GlobalValue::Sym(symbol)) => {
            if allowed.contains(symbol) {
                Ok(())
            } else {
                Err(GlobalReason::NotInEnum(allowed.clone()))
            }
        }
        (GlobalSpec::Enum(allowed), GlobalValue::Num(_)) => {
            Err(GlobalReason::NotInEnum(allowed.clone()))
        }
    }
}

fn lookup_assoc<'a, V>(table: &'a [(String, V)], key: &str) -> Option<&'a V> {
    table
        .iter()
        .find(|(candidate, _)| candidate == key)
        .map(|(_, value)| value)
}

/// 校验单条 `(key, val)`；通过返回 `none`，失败返回 `some entry`。
pub fn check_global(
    declared: &[(String, GlobalSpec)],
    key: &str,
    value: &GlobalValue,
) -> Option<GlobalEntry> {
    match lookup_assoc(declared, key) {
        None => Some(GlobalEntry {
            key: key.to_owned(),
            reason: GlobalReason::UnknownGlobal,
        }),
        Some(spec) => match conform(spec, value) {
            Ok(()) => None,
            Err(reason) => Some(GlobalEntry {
                key: key.to_owned(),
                reason,
            }),
        },
    }
}

/// 无短路聚合全部不合法 globals 条目，保持输入顺序。
pub fn validate_globals(
    declared: &[(String, GlobalSpec)],
    globals: &[(String, GlobalValue)],
) -> Vec<GlobalEntry> {
    globals
        .iter()
        .filter_map(|(key, value)| check_global(declared, key, value))
        .collect()
}

/// Globals 门禁总入口：空错误表放行，非空一票否决。
pub fn run_gate(
    declared: &[(String, GlobalSpec)],
    globals: &[(String, GlobalValue)],
) -> GlobalsVerdict {
    let entries = validate_globals(declared, globals);
    if entries.is_empty() {
        GlobalsVerdict::Passed
    } else {
        GlobalsVerdict::Vetoed(entries)
    }
}

/// 轨道 `extras[:neume]` 命名空间结构。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct NeumeExtras {
    pub globals: Option<Vec<(String, GlobalValue)>>,
    pub voicebank: Option<String>,
    pub mix: Option<TrackMix>,
}

fn put_assoc<V: Clone>(table: &[(String, V)], key: &str, value: V) -> Vec<(String, V)> {
    let mut result = table.to_vec();
    if let Some(slot) = result.iter_mut().find(|(candidate, _)| candidate == key) {
        slot.1 = value;
    } else {
        result.push((key.to_owned(), value));
    }
    result
}

fn remove_assoc<V: Clone>(table: &[(String, V)], key: &str) -> Vec<(String, V)> {
    table
        .iter()
        .filter(|(candidate, _)| candidate != key)
        .cloned()
        .collect()
}

/// key 合并：`some v` 覆盖写入，`none` 删除该键。
pub fn merge_knobs(
    current: &[(String, GlobalValue)],
    updates: &[(String, Option<GlobalValue>)],
) -> Vec<(String, GlobalValue)> {
    let mut result = current.to_vec();
    for (key, update) in updates {
        result = match update {
            None => remove_assoc(&result, key),
            Some(value) => put_assoc(&result, key, value.clone()),
        };
    }
    result
}

/// 读取轨道当前挂载的 globals（缺失时为空列表）。
pub fn mounted_globals(ns: Option<&NeumeExtras>) -> Vec<(String, GlobalValue)> {
    ns.and_then(|extras| extras.globals.clone())
        .unwrap_or_default()
}

/// 写回 `extras[:neume][:globals]`：空 globals 摘除字段，空命名空间不留壳。
pub fn put_ns_globals(
    ns: Option<NeumeExtras>,
    globals: &[(String, GlobalValue)],
) -> Option<NeumeExtras> {
    let mut updated = ns.unwrap_or_default();
    updated.globals = if globals.is_empty() {
        None
    } else {
        Some(globals.to_vec())
    };
    if updated.globals.is_none() && updated.voicebank.is_none() && updated.mix.is_none() {
        None
    } else {
        Some(updated)
    }
}

/// 更新轨道 globals 并决定是否产生历史边。
///
/// 规范化写回后与原 `ns` 相同返回 `none`；有变化返回 `some nextNs`
/// （其中 `some none` 表示把整个命名空间清空，同样是有效变化）。
pub fn update_globals_edge(
    ns: &Option<NeumeExtras>,
    updates: &[(String, Option<GlobalValue>)],
) -> Option<Option<NeumeExtras>> {
    let merged = merge_knobs(&mounted_globals(ns.as_ref()), updates);
    let next_ns = put_ns_globals(ns.clone(), &merged);
    if next_ns == *ns { None } else { Some(next_ns) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(num: i64, den: i64) -> Coord {
        let minus_one = -BigInt::one();
        if den < 0 {
            Coord::from_integer(BigInt::from(num) * minus_one) / Coord::from_integer((-den).into())
        } else {
            Coord::from_integer(num.into()) / Coord::from_integer(den.into())
        }
    }

    fn job() -> RenderJob<String, String> {
        RenderJob::new("j1".to_owned(), "p1".to_owned(), 7).unwrap()
    }

    fn mix(track_id: &str, mute: bool, solo: bool, payload: &str) -> RoutableTrack<String> {
        RoutableTrack {
            track_id: track_id.to_owned(),
            mix: TrackMix {
                mute,
                solo,
                ..TrackMix::default()
            },
            payload: payload.to_owned(),
        }
    }

    #[test]
    fn render_job_transitions_preserve_source_pin_and_validity() {
        let queued = job();
        assert!(queued.is_valid());
        assert_eq!(queued.status, RenderJobStatus::Queued);

        let running = queued.start().unwrap();
        assert_eq!(running.status, RenderJobStatus::Running);
        assert_eq!(running.source_pin, 7);
        assert!(running.is_valid());

        let completed = running.complete(Some("wav1".to_owned())).unwrap();
        assert_eq!(completed.status, RenderJobStatus::Completed);
        assert_eq!(completed.artifact.as_deref(), Some("wav1"));
        assert_eq!(completed.error, None);
        assert_eq!(completed.source_pin, 7);
        assert!(completed.is_valid());

        let failed = running.fail(Some("boom".to_owned())).unwrap();
        assert_eq!(failed.status, RenderJobStatus::Failed);
        assert_eq!(failed.artifact, None);
        assert_eq!(failed.error.as_deref(), Some("boom"));
        assert!(failed.is_valid());
    }

    #[test]
    fn render_job_rejects_empty_identifiers_and_missing_payloads() {
        assert_eq!(
            RenderJob::<String, String>::new(String::new(), "p1".to_owned(), 1),
            Err(RenderJobError::EmptyJobId)
        );
        assert_eq!(
            RenderJob::<String, String>::new("j1".to_owned(), String::new(), 1),
            Err(RenderJobError::EmptyProjectId)
        );
        assert_eq!(
            job().complete(Some("wav".to_owned())),
            Err(RenderJobError::InvalidTransition(
                RenderJobStatus::Queued,
                RenderJobStatus::Completed
            ))
        );
        let running = job().start().unwrap();
        assert_eq!(running.complete(None), Err(RenderJobError::MissingArtifact));
        assert_eq!(
            running.fail(None),
            Err(RenderJobError::MissingFailureReason)
        );
    }

    #[test]
    fn terminal_render_jobs_reject_every_transition() {
        let running = job().start().unwrap();
        let terminals = [
            running.complete(Some("wav".to_owned())).unwrap(),
            running.fail(Some("boom".to_owned())).unwrap(),
            job().cancel().unwrap(),
        ];
        for terminal in terminals {
            assert!(terminal.status.is_terminal());
            assert_eq!(
                terminal.start(),
                Err(RenderJobError::InvalidTransition(
                    terminal.status,
                    RenderJobStatus::Running
                ))
            );
            assert_eq!(
                terminal.complete(Some("late".to_owned())),
                Err(RenderJobError::InvalidTransition(
                    terminal.status,
                    RenderJobStatus::Completed
                ))
            );
            assert_eq!(
                terminal.fail(Some("late".to_owned())),
                Err(RenderJobError::InvalidTransition(
                    terminal.status,
                    RenderJobStatus::Failed
                ))
            );
            assert_eq!(
                terminal.cancel(),
                Err(RenderJobError::InvalidTransition(
                    terminal.status,
                    RenderJobStatus::Cancelled
                ))
            );
        }
    }

    #[test]
    fn queued_job_can_cancel_and_running_job_can_cancel() {
        let cancelled = job().cancel().unwrap();
        assert_eq!(cancelled.status, RenderJobStatus::Cancelled);
        assert!(cancelled.is_valid());
        let running = job().start().unwrap();
        let cancelled_running = running.cancel().unwrap();
        assert_eq!(cancelled_running.status, RenderJobStatus::Cancelled);
        assert_eq!(cancelled_running.artifact, None);
        assert_eq!(cancelled_running.error, None);
    }

    #[test]
    fn track_mix_validate_matches_inclusive_domain() {
        assert!(TrackMix::default().validate());
        let boundaries = TrackMix {
            gain: Coord::zero(),
            pan: c(-1, 1),
            mute: false,
            solo: true,
        };
        assert!(boundaries.validate());
        assert!(
            TrackMix {
                gain: c(1, 2),
                pan: c(1, 1),
                ..TrackMix::default()
            }
            .validate()
        );
        assert!(
            !TrackMix {
                gain: c(-1, 10),
                ..TrackMix::default()
            }
            .validate()
        );
        assert!(
            !TrackMix {
                pan: c(3, 2),
                ..TrackMix::default()
            }
            .validate()
        );
        assert!(
            !TrackMix {
                pan: c(-3, 2),
                ..TrackMix::default()
            }
            .validate()
        );
    }

    #[test]
    fn audible_tracks_sort_filters_and_keeps_mute_above_solo() {
        let tracks = vec![
            mix("track_c", false, false, "notes_c"),
            mix("track_a", true, false, "notes_a"),
            mix("track_b", false, false, "notes_b"),
        ];
        let audible = audible_tracks(&tracks);
        assert_eq!(
            audible
                .iter()
                .map(|track| track.track_id.as_str())
                .collect::<Vec<_>>(),
            vec!["track_b", "track_c"]
        );

        let with_solo = vec![
            mix("track_c", false, false, "notes_c"),
            mix("track_a", true, true, "notes_a"),
            mix("track_b", false, true, "notes_b"),
        ];
        let audible = audible_tracks(&with_solo);
        assert_eq!(
            audible
                .iter()
                .map(|track| track.track_id.as_str())
                .collect::<Vec<_>>(),
            vec!["track_b"]
        );
    }

    #[test]
    fn muted_solo_still_activates_solo_routing_and_can_silence_everything() {
        let tracks = vec![mix("a", true, true, "a"), mix("b", false, false, "b")];
        assert!(audible_tracks(&tracks).is_empty());
        let all_muted_solo = vec![mix("a", true, true, "a"), mix("c", false, false, "c")];
        assert!(audible_tracks(&all_muted_solo).is_empty());
    }

    #[test]
    fn sort_by_track_id_is_stable_and_payload_edit_does_not_change_routing() {
        let tracks = vec![
            mix("b", false, false, "first-b"),
            mix("a", false, false, "a"),
            mix("b", false, false, "second-b"),
        ];
        let sorted = sort_by_track_id(&tracks);
        assert_eq!(sorted[0].track_id, "a");
        assert_eq!(sorted[1].payload, "first-b");
        assert_eq!(sorted[2].payload, "second-b");

        let expected = audible_tracks(&tracks);
        let edited = tracks
            .iter()
            .cloned()
            .map(|track| map_payload(track, |payload| format!("{payload}_edited")))
            .collect::<Vec<_>>();
        let after = audible_tracks(&edited);
        assert_eq!(
            after
                .iter()
                .map(|track| track.track_id.clone())
                .collect::<Vec<_>>(),
            expected
                .iter()
                .map(|track| track.track_id.clone())
                .collect::<Vec<_>>()
        );
        assert_eq!(after[0].payload, "a_edited");
        assert_eq!(after[1].payload, "first-b_edited");
        assert_eq!(after[2].payload, "second-b_edited");
    }

    fn declared() -> Vec<(String, GlobalSpec)> {
        vec![
            (
                "energy".to_owned(),
                GlobalSpec::Range(Coord::zero(), c(2, 1)),
            ),
            (
                "voicing".to_owned(),
                GlobalSpec::Range(Coord::zero(), c(2, 1)),
            ),
            (
                "mode".to_owned(),
                GlobalSpec::Enum(vec!["stock".to_owned(), "fp".to_owned()]),
            ),
        ]
    }

    #[test]
    fn gate_aggregates_every_error_without_short_circuit() {
        let globals = vec![
            ("ghost".to_owned(), GlobalValue::Num(c(1, 1))),
            ("energy".to_owned(), GlobalValue::Num(c(5, 2))),
            ("voicing".to_owned(), GlobalValue::Sym("loud".to_owned())),
            ("mode".to_owned(), GlobalValue::Sym("gpu".to_owned())),
        ];
        assert_eq!(
            run_gate(&declared(), &globals),
            GlobalsVerdict::Vetoed(vec![
                GlobalEntry {
                    key: "ghost".to_owned(),
                    reason: GlobalReason::UnknownGlobal,
                },
                GlobalEntry {
                    key: "energy".to_owned(),
                    reason: GlobalReason::OutOfRange(Coord::zero(), c(2, 1)),
                },
                GlobalEntry {
                    key: "voicing".to_owned(),
                    reason: GlobalReason::NotANumber,
                },
                GlobalEntry {
                    key: "mode".to_owned(),
                    reason: GlobalReason::NotInEnum(vec!["stock".to_owned(), "fp".to_owned()]),
                },
            ])
        );
    }

    #[test]
    fn gate_accepts_valid_values_and_empty_declared_vetoes_any_knob() {
        let globals = vec![
            ("energy".to_owned(), GlobalValue::Num(c(3, 2))),
            ("mode".to_owned(), GlobalValue::Sym("fp".to_owned())),
        ];
        assert_eq!(run_gate(&declared(), &globals), GlobalsVerdict::Passed);
        assert_eq!(run_gate(&declared(), &[]), GlobalsVerdict::Passed);
        assert_eq!(
            run_gate(&[], &[("energy".to_owned(), GlobalValue::Num(c(1, 1)))]),
            GlobalsVerdict::Vetoed(vec![GlobalEntry {
                key: "energy".to_owned(),
                reason: GlobalReason::UnknownGlobal,
            }])
        );
    }

    #[test]
    fn enum_rejects_numbers_as_not_in_enum_and_range_rejects_symbols_as_not_a_number() {
        let spec = GlobalSpec::Enum(vec!["stock".to_owned()]);
        assert_eq!(
            conform(&spec, &GlobalValue::Num(c(1, 1))),
            Err(GlobalReason::NotInEnum(vec!["stock".to_owned()]))
        );
        let range = GlobalSpec::Range(Coord::zero(), c(1, 1));
        assert_eq!(
            conform(&range, &GlobalValue::Sym("one".to_owned())),
            Err(GlobalReason::NotANumber)
        );
    }

    #[test]
    fn merge_knobs_sets_overwrites_deletes_and_preserves_order() {
        let current = vec![
            ("energy".to_owned(), GlobalValue::Num(c(1, 1))),
            ("voicing".to_owned(), GlobalValue::Num(c(1, 1))),
        ];
        let updates = vec![
            ("energy".to_owned(), Some(GlobalValue::Num(c(3, 2)))),
            ("voicing".to_owned(), None),
            ("breathiness".to_owned(), Some(GlobalValue::Num(c(1, 2)))),
        ];
        assert_eq!(
            merge_knobs(&current, &updates),
            vec![
                ("energy".to_owned(), GlobalValue::Num(c(3, 2))),
                ("breathiness".to_owned(), GlobalValue::Num(c(1, 2))),
            ]
        );
        let duplicates = vec![
            ("x".to_owned(), GlobalValue::Num(c(1, 1))),
            ("x".to_owned(), GlobalValue::Num(c(2, 1))),
        ];
        assert_eq!(merge_knobs(&duplicates, &[("x".to_owned(), None)]), vec![]);
    }

    #[test]
    fn put_ns_globals_drops_empty_shell_but_keeps_other_fields() {
        let only_globals = NeumeExtras {
            globals: Some(vec![("energy".to_owned(), GlobalValue::Num(c(1, 1)))]),
            ..NeumeExtras::default()
        };
        assert_eq!(put_ns_globals(Some(only_globals), &[]), None);

        let with_voicebank = NeumeExtras {
            globals: Some(vec![("energy".to_owned(), GlobalValue::Num(c(1, 1)))]),
            voicebank: Some("vb/asaritsu".to_owned()),
            mix: None,
        };
        assert_eq!(
            put_ns_globals(Some(with_voicebank.clone()), &[]),
            Some(NeumeExtras {
                globals: None,
                voicebank: Some("vb/asaritsu".to_owned()),
                mix: None,
            })
        );
        assert_eq!(put_ns_globals(None, &[]), None);
        assert_eq!(
            put_ns_globals(
                Some(with_voicebank),
                &[("energy".to_owned(), GlobalValue::Num(c(3, 2)))]
            ),
            Some(NeumeExtras {
                globals: Some(vec![("energy".to_owned(), GlobalValue::Num(c(3, 2)))]),
                voicebank: Some("vb/asaritsu".to_owned()),
                mix: None,
            })
        );
    }

    #[test]
    fn update_globals_edge_only_reports_effective_changes() {
        let ns = Some(NeumeExtras {
            globals: Some(vec![("energy".to_owned(), GlobalValue::Num(c(1, 1)))]),
            voicebank: None,
            mix: None,
        });
        assert_eq!(
            update_globals_edge(
                &ns,
                &[("energy".to_owned(), Some(GlobalValue::Num(c(1, 1))))]
            ),
            None
        );
        assert_eq!(
            update_globals_edge(
                &None,
                &[("energy".to_owned(), Some(GlobalValue::Num(c(3, 2))))]
            ),
            Some(Some(NeumeExtras {
                globals: Some(vec![("energy".to_owned(), GlobalValue::Num(c(3, 2)))]),
                voicebank: None,
                mix: None,
            }))
        );
        assert_eq!(
            update_globals_edge(&ns, &[("energy".to_owned(), None)]),
            Some(None)
        );
        assert_eq!(
            update_globals_edge(&None, &[("energy".to_owned(), None)]),
            None
        );
        let with_voicebank = Some(NeumeExtras {
            globals: Some(vec![("energy".to_owned(), GlobalValue::Num(c(1, 1)))]),
            voicebank: Some("vb/asaritsu".to_owned()),
            mix: None,
        });
        assert_eq!(
            update_globals_edge(&with_voicebank, &[("energy".to_owned(), None)]),
            Some(Some(NeumeExtras {
                globals: None,
                voicebank: Some("vb/asaritsu".to_owned()),
                mix: None,
            }))
        );
    }
}
