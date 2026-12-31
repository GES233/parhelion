//! 工程时间轴：速度阶梯与拍号事件的编辑用例、精确 tick/秒与小节映射、历史变更摘要。

use std::collections::BTreeMap;

use num_bigint::BigInt;
use num_traits::{ToPrimitive, Zero};
use parhelion::editing::warp_provider::{TempoStep, check_tempo_steps};
use parhelion::editing::workspace::valid_time_sigs;
use parhelion::pin_lifecycle::SvsCommand;
use parhelion::temporal::coord::Coord;

use crate::{
    AppError, EditOutcome, HistoryPin, SvsSession, TimeSig, TimeSigEvent, map_workspace_error,
    score_edit::{tempo_batch_at, tempo_remove_batch},
};

fn int_coord(value: i64) -> Coord {
    Coord::from_integer(BigInt::from(value))
}

fn u64_coord(value: u64) -> Coord {
    Coord::from_integer(BigInt::from(value))
}

fn sec_per_tick(milli_bpm: u64, tpqn: u64) -> Coord {
    int_coord(60_000) / (u64_coord(milli_bpm) * u64_coord(tpqn))
}

fn to_f64(value: &Coord) -> f64 {
    value.to_f64().unwrap_or(0.0)
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct TempoSegment {
    start_tick: i64,
    start_sec: Coord,
    milli_bpm: u64,
}

/// 分段恒速下的精确 tick ↔ 秒映射（从 tick 0 起算的绝对秒，不含任何宿主前导空白）。
///
/// 阶梯必须满足内核 `check_tempo_steps`：首项 tick 为 0、`milli_bpm > 0`、tick 严格递增。
/// `steps` 为空时用 `fallback_milli_bpm` 构造 tick 0 单段；低于 tick 0 的位置按首段斜率线性外推。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TempoMap {
    tpqn: u64,
    segments: Vec<TempoSegment>,
}

impl TempoMap {
    pub fn from_steps(
        tpqn: u64,
        steps: &[TempoStep],
        fallback_milli_bpm: u64,
    ) -> Result<Self, AppError> {
        if tpqn == 0 || fallback_milli_bpm == 0 {
            return Err(AppError::Rejected(
                "invalid tpqn or fallback tempo".to_owned(),
            ));
        }
        let normalized: Vec<TempoStep> = if steps.is_empty() {
            vec![(0, fallback_milli_bpm)]
        } else {
            check_tempo_steps(Some(steps))
                .map_err(|error| AppError::Rejected(format!("{error:?}")))?;
            steps.to_vec()
        };
        let mut segments: Vec<TempoSegment> = Vec::with_capacity(normalized.len());
        for (tick, milli_bpm) in normalized {
            if tick > i64::MAX as u64 {
                return Err(AppError::Rejected(
                    "tempo tick exceeds i64 range".to_owned(),
                ));
            }
            let start_tick = tick as i64;
            let start_sec = match segments.last() {
                None => Coord::zero(),
                Some(prev) => {
                    let span = BigInt::from(start_tick) - BigInt::from(prev.start_tick);
                    &prev.start_sec + sec_per_tick(prev.milli_bpm, tpqn) * Coord::from_integer(span)
                }
            };
            segments.push(TempoSegment {
                start_tick,
                start_sec,
                milli_bpm,
            });
        }
        Ok(Self { tpqn, segments })
    }

    pub fn from_timeline(
        timeline: &crate::TimelineSnapshot,
        fallback_milli_bpm: u64,
    ) -> Result<Self, AppError> {
        let steps: Vec<TempoStep> = timeline
            .tempo_events
            .iter()
            .map(|event| (event.tick, event.milli_bpm))
            .collect();
        Self::from_steps(timeline.tpqn, &steps, fallback_milli_bpm)
    }

    pub fn tpqn(&self) -> u64 {
        self.tpqn
    }

    fn segment_index(&self, tick: i64) -> usize {
        self.segments
            .partition_point(|segment| segment.start_tick <= tick)
            .saturating_sub(1)
    }

    pub fn milli_bpm_at(&self, tick: i64) -> u64 {
        self.segments[self.segment_index(tick)].milli_bpm
    }

    pub fn seconds_at_tick(&self, tick: i64) -> Coord {
        let segment = &self.segments[self.segment_index(tick)];
        let delta = BigInt::from(tick) - BigInt::from(segment.start_tick);
        &segment.start_sec + sec_per_tick(segment.milli_bpm, self.tpqn) * Coord::from_integer(delta)
    }

    pub fn tick_at_seconds(&self, seconds: &Coord) -> Coord {
        let index = self
            .segments
            .partition_point(|segment| &segment.start_sec <= seconds)
            .saturating_sub(1);
        let segment = &self.segments[index];
        let delta_sec = seconds - &segment.start_sec;
        int_coord(segment.start_tick) + delta_sec / sec_per_tick(segment.milli_bpm, self.tpqn)
    }

    pub fn seconds_at_tick_f64(&self, tick: i64) -> f64 {
        to_f64(&self.seconds_at_tick(tick))
    }

    pub fn tick_at_seconds_f64(&self, seconds: f64) -> f64 {
        let index = self
            .segments
            .partition_point(|segment| to_f64(&segment.start_sec) <= seconds)
            .saturating_sub(1);
        let segment = &self.segments[index];
        let ticks_per_sec = (segment.milli_bpm as f64 * self.tpqn as f64) / 60_000.0;
        segment.start_tick as f64 + (seconds - to_f64(&segment.start_sec)) * ticks_per_sec
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeterPosition {
    pub bar: u64,
    pub beat: u64,
    pub fraction: f64,
}

fn bar_ticks(tpqn: u64, sig: TimeSig) -> Coord {
    u64_coord(tpqn) * int_coord(4) * u64_coord(sig.0) / u64_coord(sig.1)
}

fn beat_ticks(tpqn: u64, sig: TimeSig) -> Coord {
    u64_coord(tpqn) * int_coord(4) / u64_coord(sig.1)
}

/// 按拍号事件计算小节起点与小节内位置的精确映射。小节号从 1 开始，第一小节固定在 tick 0。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MeterMap {
    tpqn: u64,
    events: Vec<TimeSigEvent>,
    bar_starts: Vec<Coord>,
}

impl MeterMap {
    pub fn new(tpqn: u64, time_sigs: &[TimeSigEvent]) -> Result<Self, AppError> {
        if tpqn == 0 {
            return Err(AppError::Rejected("tpqn must be positive".to_owned()));
        }
        let events: Vec<TimeSigEvent> = if time_sigs.is_empty() {
            vec![(1, (4, 4))]
        } else {
            if !valid_time_sigs(time_sigs) {
                return Err(map_workspace_error(
                    parhelion::editing::workspace::WorkspaceError::InvalidTimeSigs,
                ));
            }
            time_sigs.to_vec()
        };
        let mut bar_starts = Vec::with_capacity(events.len());
        bar_starts.push(Coord::zero());
        for i in 1..events.len() {
            let (prev_bar, prev_sig) = events[i - 1];
            let (bar, _) = events[i];
            let bars = u64_coord(bar - prev_bar);
            let start = &bar_starts[i - 1] + bar_ticks(tpqn, prev_sig) * bars;
            bar_starts.push(start);
        }
        Ok(Self {
            tpqn,
            events,
            bar_starts,
        })
    }

    pub fn events(&self) -> &[TimeSigEvent] {
        &self.events
    }

    fn segment_index_for_bar(&self, bar: u64) -> usize {
        self.events
            .partition_point(|(at_bar, _)| *at_bar <= bar)
            .saturating_sub(1)
    }

    pub fn sig_at_bar(&self, bar: u64) -> TimeSig {
        self.events[self.segment_index_for_bar(bar)].1
    }

    pub fn bar_start_tick(&self, bar: u64) -> Coord {
        let index = self.segment_index_for_bar(bar);
        let (base_bar, sig) = self.events[index];
        let delta = BigInt::from(bar) - BigInt::from(base_bar);
        &self.bar_starts[index] + bar_ticks(self.tpqn, sig) * Coord::from_integer(delta)
    }

    pub fn bar_start_tick_f64(&self, bar: u64) -> f64 {
        to_f64(&self.bar_start_tick(bar))
    }

    pub fn position_at_tick_f64(&self, tick: f64) -> MeterPosition {
        if !tick.is_finite() || tick <= 0.0 {
            return MeterPosition {
                bar: 1,
                beat: 1,
                fraction: 0.0,
            };
        }
        let bar = self.bar_at_tick(&int_coord(tick.floor() as i64));
        let bar_start = self.bar_start_tick_f64(bar);
        let sig = self.sig_at_bar(bar);
        let beat_len = to_f64(&beat_ticks(self.tpqn, sig));
        let beat_pos = ((tick - bar_start).max(0.0)) / beat_len;
        let beat_index = beat_pos.floor() as u64;
        MeterPosition {
            bar,
            beat: beat_index.saturating_add(1).min(sig.0),
            fraction: (beat_pos - beat_index as f64).clamp(0.0, 1.0),
        }
    }

    pub fn bar_at_tick(&self, tick: &Coord) -> u64 {
        let index = self
            .bar_starts
            .partition_point(|start| start <= tick)
            .saturating_sub(1);
        let steps = (tick - &self.bar_starts[index]) / bar_ticks(self.tpqn, self.events[index].1);
        let bars = (steps.numer() / steps.denom()).to_u64().unwrap_or(0);
        self.events[index].0.saturating_add(bars).max(1)
    }

    pub fn position_at_tick(&self, tick: &Coord) -> MeterPosition {
        let bar = self.bar_at_tick(tick);
        let sig = self.sig_at_bar(bar);
        let bar_start = self.bar_start_tick(bar);
        let len = beat_ticks(self.tpqn, sig);
        let local = if tick > &bar_start {
            tick - &bar_start
        } else {
            Coord::zero()
        };
        let beat_pos = local / &len;
        let beat_index = (beat_pos.numer() / beat_pos.denom()).to_u64().unwrap_or(0);
        let fraction = to_f64(&(beat_pos - u64_coord(beat_index))).clamp(0.0, 1.0);
        MeterPosition {
            bar,
            beat: beat_index.saturating_add(1).min(sig.0),
            fraction,
        }
    }

    /// 可见范围内的网格/标尺线 `(tick, is_bar, bar_no)`，按 tick 升序。
    pub fn lines_in_range(
        &self,
        from_tick: f64,
        to_tick: f64,
        include_beats: bool,
        max_lines: usize,
    ) -> Vec<(f64, bool, u64)> {
        if from_tick > to_tick || max_lines == 0 {
            return Vec::new();
        }
        let mut bar = self.bar_at_tick(&int_coord(from_tick as i64)).max(1);
        let mut out = Vec::new();
        while out.len() < max_lines {
            let start = self.bar_start_tick(bar);
            let start_f = to_f64(&start);
            if start_f > to_tick {
                break;
            }
            if start_f >= from_tick {
                out.push((start_f, true, bar));
            }
            let sig = self.sig_at_bar(bar);
            let step = beat_ticks(self.tpqn, sig);
            if include_beats {
                for k in 1..sig.0 {
                    if out.len() >= max_lines {
                        break;
                    }
                    let beat_at = to_f64(&(&start + u64_coord(k) * &step));
                    if beat_at > to_tick {
                        break;
                    }
                    if beat_at >= from_tick {
                        out.push((beat_at, false, bar));
                    }
                }
            }
            bar = bar.saturating_add(1);
        }
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out.dedup_by(|a, b| a.0 == b.0);
        out
    }
}

/// 某历史节点相对其父节点的时间轴事件差异（位置与变更前后的值）。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TimelineEventChange {
    Tempo {
        tick: u64,
        before_milli_bpm: Option<u64>,
        after_milli_bpm: Option<u64>,
    },
    TimeSig {
        bar: u64,
        before: Option<TimeSig>,
        after: Option<TimeSig>,
    },
}

impl SvsSession {
    /// 在任意 tick 写入速度事件（120 BPM = 120_000）。非空阶梯必须保留 tick 0 首项。
    pub fn set_tempo_at_milli_bpm(
        &mut self,
        expected: HistoryPin,
        tick: u64,
        milli_bpm: u64,
    ) -> Result<EditOutcome, AppError> {
        self.ensure_current(expected)?;
        let current = self.history.present.current_tempo_steps();
        let mut next = current.clone();
        next.retain(|(at, _)| *at != tick);
        next.push((tick, milli_bpm));
        next.sort_by_key(|(at, _)| *at);
        check_tempo_steps(Some(&next)).map_err(|error| AppError::Rejected(format!("{error:?}")))?;
        if next == current {
            return Ok(EditOutcome {
                history_pin: expected,
                changed: false,
            });
        }
        let command = tempo_batch_at(&self.history.present, tick, milli_bpm)?;
        self.submit(expected, command, "set_tempo")
    }

    /// 删除非零 tick 的速度事件；tick 0 初始速度不可删除。不存在的事件幂等返回 `changed: false`。
    pub fn remove_tempo_at(
        &mut self,
        expected: HistoryPin,
        tick: u64,
    ) -> Result<EditOutcome, AppError> {
        self.ensure_current(expected)?;
        if tick == 0 {
            return Err(AppError::Rejected(
                "tick 0 tempo event cannot be removed".to_owned(),
            ));
        }
        let Some(command) = tempo_remove_batch(&self.history.present, tick)? else {
            return Ok(EditOutcome {
                history_pin: expected,
                changed: false,
            });
        };
        self.submit(expected, command, "set_tempo")
    }

    /// 整体替换拍号事件列表，沿用内核校验：非空、第 1 小节起始、小节号严格递增、分子分母为正。
    pub fn set_time_sigs(
        &mut self,
        expected: HistoryPin,
        events: Vec<TimeSigEvent>,
    ) -> Result<EditOutcome, AppError> {
        self.ensure_current(expected)?;
        if !valid_time_sigs(&events) {
            return Err(AppError::Rejected("InvalidTimeSigs".to_owned()));
        }
        self.submit(
            expected,
            SvsCommand::SetTimeSigs {
                events,
                label: "set_time_sigs".to_owned(),
            },
            "set_time_sigs",
        )
    }

    /// 设置某小节的拍号（不存在则插入，存在则修改）。第 1 小节拍号也可通过此方法修改。
    pub fn set_time_sig_at_bar(
        &mut self,
        expected: HistoryPin,
        bar: u64,
        sig: TimeSig,
    ) -> Result<EditOutcome, AppError> {
        if bar == 0 || sig.0 == 0 || sig.1 == 0 {
            return Err(AppError::Rejected("invalid time signature".to_owned()));
        }
        let mut events = self.history.present.time_sigs.clone();
        if let Some(entry) = events.iter_mut().find(|(at_bar, _)| *at_bar == bar) {
            entry.1 = sig;
        } else {
            events.push((bar, sig));
            events.sort_by_key(|(at_bar, _)| *at_bar);
        }
        self.set_time_sigs(expected, events)
    }

    /// 删除非首小节的拍号事件（恢复沿用前一小节拍号）；第 1 小节拍号不可删除。
    pub fn remove_time_sig_at_bar(
        &mut self,
        expected: HistoryPin,
        bar: u64,
    ) -> Result<EditOutcome, AppError> {
        self.ensure_current(expected)?;
        if bar <= 1 {
            return Err(AppError::Rejected(
                "bar 1 time signature cannot be removed".to_owned(),
            ));
        }
        let events: Vec<TimeSigEvent> = self
            .history
            .present
            .time_sigs
            .iter()
            .copied()
            .filter(|(at_bar, _)| *at_bar != bar)
            .collect();
        if events.len() == self.history.present.time_sigs.len() {
            return Ok(EditOutcome {
                history_pin: expected,
                changed: false,
            });
        }
        self.set_time_sigs(expected, events)
    }

    /// 查询历史节点相对其父节点的速度与拍号变更明细（只读，不移动游标）。
    pub fn timeline_changes_at(
        &self,
        pin: HistoryPin,
    ) -> Result<Vec<TimelineEventChange>, AppError> {
        let Some((_, node)) = self.history.nodes.iter().find(|(id, _)| *id == pin.value()) else {
            return Err(AppError::Rejected("历史节点不存在".to_owned()));
        };
        let Some(parent) = node.parent else {
            return Ok(Vec::new());
        };
        let after = self.snapshot_at(pin)?.timeline;
        let before = self.snapshot_at(HistoryPin::new(parent))?.timeline;

        let before_tempo: BTreeMap<u64, u64> = before
            .tempo_events
            .iter()
            .map(|event| (event.tick, event.milli_bpm))
            .collect();
        let after_tempo: BTreeMap<u64, u64> = after
            .tempo_events
            .iter()
            .map(|event| (event.tick, event.milli_bpm))
            .collect();
        let tempo_ticks: BTreeMap<u64, ()> = before_tempo
            .keys()
            .chain(after_tempo.keys())
            .map(|tick| (*tick, ()))
            .collect();
        let mut changes = Vec::new();
        for tick in tempo_ticks.keys() {
            let b = before_tempo.get(tick).copied();
            let a = after_tempo.get(tick).copied();
            if b != a {
                changes.push(TimelineEventChange::Tempo {
                    tick: *tick,
                    before_milli_bpm: b,
                    after_milli_bpm: a,
                });
            }
        }

        let before_sigs: BTreeMap<u64, TimeSig> = before.time_sigs.iter().copied().collect();
        let after_sigs: BTreeMap<u64, TimeSig> = after.time_sigs.iter().copied().collect();
        let sig_bars: BTreeMap<u64, ()> = before_sigs
            .keys()
            .chain(after_sigs.keys())
            .map(|bar| (*bar, ()))
            .collect();
        for bar in sig_bars.keys() {
            let b = before_sigs.get(bar).copied();
            let a = after_sigs.get(bar).copied();
            if b != a {
                changes.push(TimelineEventChange::TimeSig {
                    bar: *bar,
                    before: b,
                    after: a,
                });
            }
        }
        Ok(changes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tempo_map_piecewise_exact_and_inverse() {
        let map = TempoMap::from_steps(480, &[(0, 120_000), (9120, 90_000)], 112_000).unwrap();
        assert_eq!(map.seconds_at_tick(0), int_coord(0));
        assert_eq!(map.seconds_at_tick(1920), int_coord(2));
        assert_eq!(map.seconds_at_tick(9120), int_coord(19) / int_coord(2));
        let span = map.seconds_at_tick(9600) - map.seconds_at_tick(8640);
        assert_eq!(
            span,
            int_coord(1) / int_coord(2) + int_coord(2) / int_coord(3)
        );
        assert_eq!(map.seconds_at_tick(-480), int_coord(-1) / int_coord(2));
        assert_eq!(
            map.tick_at_seconds(&map.seconds_at_tick(9600)),
            int_coord(9600)
        );
        assert_eq!(map.milli_bpm_at(8640), 120_000);
        assert_eq!(map.milli_bpm_at(9120), 90_000);
        for probe in [-480, 0, 960, 8640, 9000, 9600, 20_000] {
            let sec = map.seconds_at_tick_f64(probe);
            assert!((map.tick_at_seconds_f64(sec) - probe as f64).abs() < 1e-7);
        }
        assert!(TempoMap::from_steps(480, &[(480, 120_000)], 112_000).is_err());
        assert!(TempoMap::from_steps(480, &[(0, 0)], 112_000).is_err());
    }

    #[test]
    fn meter_map_handles_three_four_and_rejects_invalid() {
        let map = MeterMap::new(480, &[(1, (4, 4)), (5, (3, 4))]).unwrap();
        assert_eq!(map.bar_start_tick(5), int_coord(7680));
        assert_eq!(map.bar_start_tick(6), int_coord(9120));
        assert_eq!(map.bar_start_tick(7), int_coord(10_560));
        assert_eq!(map.sig_at_bar(4), (4, 4));
        assert_eq!(map.sig_at_bar(5), (3, 4));
        assert_eq!(map.bar_at_tick(&int_coord(10_559)), 6);
        assert_eq!(map.bar_at_tick(&int_coord(10_560)), 7);
        let pos = map.position_at_tick(&int_coord(9120 + 960));
        assert_eq!(pos.bar, 6);
        assert_eq!(pos.beat, 3);
        assert!(MeterMap::new(480, &[]).is_ok());
        assert!(MeterMap::new(480, &[(2, (4, 4))]).is_err());
        assert!(MeterMap::new(480, &[(1, (0, 4))]).is_err());
        assert!(MeterMap::new(480, &[(1, (4, 4)), (1, (3, 4))]).is_err());
    }
}
