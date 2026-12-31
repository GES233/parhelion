use parhelion_app::{TempoMap, TimelineSnapshot};

use crate::pipeline::LEAD_IN_SEC;

pub(crate) fn i64_tick(tick: u64) -> i64 {
    tick.min(i64::MAX as u64) as i64
}

/// 音频与曲线边界使用的分段速度映射。
///
/// `sec_at_tick` 返回相对本次渲染 `start_tick`、包含 `LEAD_IN_SEC` 的音频秒数；
/// `tick_at_sec` 是其逆映射。`rate` 为试听倍率，工程显示曲线传 1.0。
#[derive(Clone, Debug)]
pub struct RenderTempoMap {
    map: TempoMap,
    start_tick: u64,
    rate: f64,
    base_sec: f64,
}

impl PartialEq for RenderTempoMap {
    fn eq(&self, other: &Self) -> bool {
        self.map == other.map
            && self.start_tick == other.start_tick
            && self.rate.to_bits() == other.rate.to_bits()
    }
}

impl Eq for RenderTempoMap {}

impl RenderTempoMap {
    pub fn from_timeline(
        timeline: &TimelineSnapshot,
        start_tick: u64,
        rate: f64,
        fallback_milli_bpm: u64,
    ) -> Result<Self, String> {
        if !rate.is_finite() || rate <= 0.0 {
            return Err("试听倍率必须为正有限数".to_owned());
        }
        let map = TempoMap::from_timeline(timeline, fallback_milli_bpm)
            .map_err(|error| error.to_string())?;
        let base_sec = map.seconds_at_tick_f64(i64_tick(start_tick));
        Ok(Self {
            map,
            start_tick,
            rate,
            base_sec,
        })
    }

    pub fn constant(tpqn: u64, bpm: f64, start_tick: u64) -> Self {
        let milli = (bpm * 1000.0).round().clamp(1.0, 1_000_000_000.0) as u64;
        let map = TempoMap::from_steps(tpqn.max(1), &[(0, milli)], milli)
            .expect("positive tpqn and milli tempo form a valid step");
        let base_sec = map.seconds_at_tick_f64(i64_tick(start_tick));
        Self {
            map,
            start_tick,
            rate: 1.0,
            base_sec,
        }
    }

    pub fn from_effective_steps(
        tpqn: u64,
        steps: &[(u64, u64)],
        start_tick: u64,
        fallback_bpm: f64,
    ) -> Result<Self, String> {
        let timeline = TimelineSnapshot {
            tpqn,
            tempo_events: steps
                .iter()
                .map(|&(tick, milli_bpm)| parhelion_app::TempoEvent { tick, milli_bpm })
                .collect(),
            time_sigs: Vec::new(),
        };
        let fallback_milli = (fallback_bpm * 1000.0).round().max(1.0) as u64;
        Self::from_timeline(&timeline, start_tick, 1.0, fallback_milli)
    }

    pub fn identity(&self) -> String {
        format!(
            "{:?}|{}|{:016x}",
            self.map,
            self.start_tick,
            self.rate.to_bits()
        )
    }

    pub fn tpqn(&self) -> u64 {
        self.map.tpqn()
    }

    pub fn start_tick(&self) -> u64 {
        self.start_tick
    }

    pub fn sec_at_tick(&self, tick: i64) -> f64 {
        LEAD_IN_SEC + (self.map.seconds_at_tick_f64(tick) - self.base_sec) / self.rate
    }

    pub fn sec_at_tick_f64(&self, tick: f64) -> f64 {
        if tick < i64::MIN as f64 || tick > i64::MAX as f64 {
            return self.sec_at_tick(tick.clamp(i64::MIN as f64, i64::MAX as f64) as i64);
        }
        let floor_tick = tick.floor() as i64;
        let base = self.sec_at_tick(floor_tick);
        let frac = tick - tick.floor();
        base + frac * (self.sec_at_tick(floor_tick + 1) - base)
    }

    pub fn tick_at_sec(&self, sec: f64) -> f64 {
        self.map
            .tick_at_seconds_f64((sec - LEAD_IN_SEC) * self.rate + self.base_sec)
    }

    pub fn effective_bpm_at(&self, tick: i64) -> f64 {
        self.map.milli_bpm_at(tick) as f64 * self.rate / 1000.0
    }

    pub fn beat_sec_at(&self, tick: i64) -> f64 {
        60.0 / self.effective_bpm_at(tick)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use parhelion_app::TempoEvent;

    #[test]
    fn variable_tempo_note_duration_and_inverse_hold_across_change_point() {
        let timeline = TimelineSnapshot {
            tpqn: 480,
            tempo_events: vec![
                TempoEvent {
                    tick: 0,
                    milli_bpm: 120_000,
                },
                TempoEvent {
                    tick: 9120,
                    milli_bpm: 90_000,
                },
            ],
            time_sigs: vec![(1, (4, 4)), (5, (3, 4))],
        };
        let map = RenderTempoMap::from_timeline(&timeline, 0, 1.0, 112_000).unwrap();
        let note_sec = map.sec_at_tick(9600) - map.sec_at_tick(8640);
        assert!((note_sec - 7.0 / 6.0).abs() < 1e-12, "note_sec={note_sec}");
        let mid_tick = 9000.0;
        let roundtrip = map.tick_at_sec(map.sec_at_tick_f64(mid_tick));
        assert!((roundtrip - mid_tick).abs() < 1e-6, "roundtrip={roundtrip}");
        assert!((map.effective_bpm_at(8640) - 120.0).abs() < 1e-12);
        assert!((map.effective_bpm_at(9120) - 90.0).abs() < 1e-12);
    }
}
