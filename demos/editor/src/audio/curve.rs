//! 音高基底与手调曲线的统一求值。
//!
//! 卷帘上的基底曲线、合成后总音高曲线与送进 Chimera 声道的 F0 全部来自同一个
//! [`PitchIntervention`] 与同一组 `PitchCurve` 采样点：有效手调只取 `check.lowered_*`
//! （逐笔通过严格检查后准入生效的手调），未生效 pin 只画幽灵虚线。

use chimera::phonetics::sing::midi_to_hz;
use parhelion::temporal::coord::Coord;
use parhelion_app::{CurvePoint, LocalPoint, NoteView};

use crate::pipeline::{LEAD_IN_SEC, PitchCurve, PitchEngineKind, TimelineNote};

pub fn hz_to_midi(hz: f64) -> f32 {
    (69.0 + 12.0 * (hz / 440.0).log2()) as f32
}

/// 一段属于单个音符的字内偏移轨道（时间用相对播放起点的秒，偏移值用半音）。
#[derive(Clone, Debug)]
pub struct OffsetTrackSec {
    pub start_sec: f64,
    pub end_sec: f64,
    /// `(time_sec, semitone_offset)`，按 time 递增。
    pub points: Vec<(f64, f32)>,
}

/// 绝对音高覆盖轨道（`ScorePitchV2` lowering 结果，MIDI 值）。
#[derive(Clone, Debug)]
pub struct ScoreTrackSec {
    pub start_sec: f64,
    pub end_sec: f64,
    pub points: Vec<(f64, f32)>,
}

pub fn point_sec(tick: i64, tpqn: u64, bpm: f64, start_tick: u64) -> f64 {
    LEAD_IN_SEC + ((tick as f64 - start_tick as f64) / tpqn as f64) * (60.0 / bpm)
}

pub fn tick_from_point_sec(t_sec: f64, tpqn: u64, bpm: f64, start_tick: u64) -> f64 {
    start_tick as f64 + (t_sec - LEAD_IN_SEC) * tpqn as f64 / (60.0 / bpm)
}

pub fn local_offset_track(start_sec: f64, end_sec: f64, points: &[(f64, f32)]) -> OffsetTrackSec {
    let mut pts = points.to_vec();
    pts.sort_by(|a, b| a.0.total_cmp(&b.0));
    OffsetTrackSec {
        start_sec,
        end_sec,
        points: pts,
    }
}

pub fn build_offset_tracks(
    notes: &[NoteView],
    lowered: &[(String, Vec<CurvePoint>)],
    tpqn: u64,
    bpm: f64,
    start_tick: u64,
) -> Vec<OffsetTrackSec> {
    let mut tracks = Vec::new();
    for (note_id, pts) in lowered {
        let Some(note) = notes.iter().find(|n| &n.id == note_id) else {
            continue;
        };
        if pts.is_empty() {
            continue;
        }
        let mut points: Vec<(f64, f32)> = pts
            .iter()
            .map(|p| {
                (
                    point_sec(p.tick, tpqn, bpm, start_tick),
                    crate::pitch_support::curve_semitone_f32(p),
                )
            })
            .collect();
        points.sort_by(|a, b| a.0.total_cmp(&b.0));
        tracks.push(OffsetTrackSec {
            start_sec: point_sec(note.start_tick as i64, tpqn, bpm, start_tick),
            end_sec: point_sec(note.end_tick as i64, tpqn, bpm, start_tick),
            points,
        });
    }
    tracks
}

pub fn build_score_tracks(
    notes: &[NoteView],
    lowered: &[(String, Vec<CurvePoint>)],
    tpqn: u64,
    bpm: f64,
    start_tick: u64,
) -> Vec<ScoreTrackSec> {
    let mut tracks = Vec::new();
    for (note_id, pts) in lowered {
        let Some(note) = notes.iter().find(|n| &n.id == note_id) else {
            continue;
        };
        if pts.len() < 2 {
            continue;
        }
        let mut points: Vec<(f64, f32)> = pts
            .iter()
            .map(|p| {
                (
                    point_sec(p.tick, tpqn, bpm, start_tick),
                    crate::pitch_support::curve_semitone_f32(p),
                )
            })
            .collect();
        points.sort_by(|a, b| a.0.total_cmp(&b.0));
        tracks.push(ScoreTrackSec {
            start_sec: point_sec(note.start_tick as i64, tpqn, bpm, start_tick),
            end_sec: point_sec(note.end_tick as i64, tpqn, bpm, start_tick),
            points,
        });
    }
    tracks
}

/// 从本地 `(offset_tick, value_milli)` 构造一段偏移轨道（用于未生效手调的幽灵曲线预演）。
pub fn ghost_offset_track(
    note: &NoteView,
    points: &[LocalPoint],
    tpqn: u64,
    bpm: f64,
) -> OffsetTrackSec {
    let start_sec = LEAD_IN_SEC + (note.start_tick as f64 / tpqn as f64) * (60.0 / bpm);
    // 时间域覆盖最远控制点（含越界点），再留 15ms 余量做平滑尾窗；否则越界段 t > end_sec 被算成 0。
    let max_offset_tick = points
        .iter()
        .map(|p| p.offset_tick)
        .max()
        .unwrap_or(0)
        .max(0);
    let domain_ticks = ((note.end_tick - note.start_tick) as i64).max(max_offset_tick) as f64;
    let end_sec = start_sec + (domain_ticks / tpqn as f64) * (60.0 / bpm) + 0.015;
    let pts: Vec<(f64, f32)> = points
        .iter()
        .map(|p| {
            (
                start_sec + (p.offset_tick as f64 / tpqn as f64) * (60.0 / bpm),
                crate::pitch_support::local_semitone_f32(p),
            )
        })
        .collect();
    local_offset_track(start_sec, end_sec, &pts)
}

#[inline]
fn smoothstep(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Fritsch–Carlson 单调三次 Hermite（PCHIP）：精确穿过每个控制点，单调区间不 overshoot。
pub fn pchip_eval(points: &[(f64, f32)], t: f64) -> f32 {
    let n = points.len();
    if n == 0 {
        return 0.0;
    }
    if n == 1 || t <= points[0].0 {
        return points[0].1;
    }
    if t >= points[n - 1].0 {
        return points[n - 1].1;
    }
    let mut h = vec![0.0f64; n - 1];
    let mut d = vec![0.0f64; n - 1];
    for i in 0..n - 1 {
        h[i] = (points[i + 1].0 - points[i].0).max(1e-6);
        d[i] = ((points[i + 1].1 - points[i].1) as f64) / h[i];
    }
    let mut m = vec![0.0f64; n];
    if n == 2 {
        m[0] = d[0];
        m[1] = d[0];
    } else {
        let m0 = ((2.0 * h[0] + h[1]) * d[0] - h[0] * d[1]) / (h[0] + h[1]);
        m[0] = if m0.signum() != d[0].signum() {
            0.0
        } else if d[0].signum() != d[1].signum() && m0.abs() > (3.0 * d[0]).abs() {
            3.0 * d[0]
        } else {
            m0
        };
        for i in 1..n - 1 {
            if d[i - 1] * d[i] <= 0.0 {
                m[i] = 0.0;
            } else {
                let w1 = 2.0 * h[i] + h[i - 1];
                let w2 = h[i] + 2.0 * h[i - 1];
                m[i] = (w1 + w2) / (w1 / d[i - 1] + w2 / d[i]);
            }
        }
        let last = n - 1;
        let mn = ((2.0 * h[last - 1] + h[last - 2]) * d[last - 1] - h[last - 1] * d[last - 2])
            / (h[last - 1] + h[last - 2]);
        m[last] = if mn.signum() != d[last - 1].signum() {
            0.0
        } else if d[last - 1].signum() != d[last - 2].signum()
            && mn.abs() > (3.0 * d[last - 1]).abs()
        {
            3.0 * d[last - 1]
        } else {
            mn
        };
    }
    let idx = points.partition_point(|(pt, _)| *pt < t).max(1).min(n - 1) - 1;
    let (x0, y0) = (points[idx].0, points[idx].1 as f64);
    let (x1, y1) = (points[idx + 1].0, points[idx + 1].1 as f64);
    let span = (x1 - x0).max(1e-6);
    let s = ((t - x0) / span).clamp(0.0, 1.0);
    let s2 = s * s;
    let s3 = s2 * s;
    let h00 = 2.0 * s3 - 3.0 * s2 + 1.0;
    let h10 = s3 - 2.0 * s2 + s;
    let h01 = -2.0 * s3 + 3.0 * s2;
    let h11 = s3 - s2;
    (h00 * y0 + h10 * span * m[idx] + h01 * y1 + h11 * span * m[idx + 1]) as f32
}

/// 将自定义标量曲线 `lowered_curve(channel)` 的 `(乐谱绝对 tick, 精确 Coord 值)` 点列
/// 栅格化为与 `frame_times_sec` 对齐的逐帧采样值。
///
/// - `points` 为空（或映射后无有限时刻点）时逐帧返回 `None`；
/// - 多点先经 `tick_to_sec` 转为秒、按秒排序并对同秒点去重，再复用 [`pchip_eval`] 做单调三次插值；
/// - 单点保持常量；超出首尾点时刻夹紧到端点值；
/// - 精确 `Coord` 只在采样边界转 `f32`，逐帧结果保证有限、无 `NaN`（非有限帧时刻返回 `None`）。
///   本函数不指定时间换算模型，调用方应传入与试听管线一致的 `tick_to_sec`（如经 warp 的映射）。
#[allow(dead_code)] // 宿主/引擎接线端口：当前 Chimera 默认不消费自定义通道，由引擎接入时使用。
pub fn sample_scalar_curve_frames(
    points: &[(i64, Coord)],
    tick_to_sec: &dyn Fn(i64) -> f64,
    frame_times_sec: &[f64],
) -> Vec<Option<f32>> {
    if points.is_empty() {
        return vec![None; frame_times_sec.len()];
    }
    let coord_f64 = |c: &Coord| {
        let n = c.numer().to_string().parse::<f64>().unwrap_or(f64::NAN);
        let d = c.denom().to_string().parse::<f64>().unwrap_or(f64::NAN);
        n / d
    };
    let mut mapped: Vec<(f64, f32)> = points
        .iter()
        .map(|(tick, value)| (tick_to_sec(*tick), coord_f64(value) as f32))
        .filter(|(t, v)| t.is_finite() && v.is_finite())
        .collect();
    mapped.sort_by(|a, b| a.0.total_cmp(&b.0));
    mapped.dedup_by(|a, b| a.0 == b.0);
    if mapped.is_empty() {
        return vec![None; frame_times_sec.len()];
    }
    frame_times_sec
        .iter()
        .map(|&t| {
            if !t.is_finite() {
                return None;
            }
            let v = pchip_eval(&mapped, t);
            v.is_finite().then_some(v)
        })
        .collect()
}

/// 音符内的手调半音偏移：字首平滑渐入、点间 PCHIP 精确过点，末点后保持末点偏移，
/// 最后 60ms（或剩余尾窗）用 smoothstep 平滑收回 0：尾音上挑不塌、音符边界无右极限阶跃、无咔哒。
pub fn offset_value_at(track: &OffsetTrackSec, t: f64) -> f32 {
    if track.points.is_empty() || t <= track.start_sec || t >= track.end_sec {
        return 0.0;
    }
    let first = track.points[0];
    let last = track.points[track.points.len() - 1];
    let release = 0.06f64.min((track.end_sec - track.start_sec).max(0.0) * 0.25);
    if track.points.len() == 1 || (first.0 - last.0).abs() < 1e-6 {
        let mid = first.0.clamp(track.start_sec + 1e-4, track.end_sec - 1e-4);
        if t <= mid {
            let x = (t - track.start_sec) / (mid - track.start_sec).max(1e-4);
            return first.1 * smoothstep(x) as f32;
        }
        let fade_start = (track.end_sec - release).max(mid);
        let x = (t - fade_start) / (track.end_sec - fade_start).max(1e-4);
        return first.1 * (1.0 - smoothstep(x)) as f32;
    }
    if t < first.0 {
        let x = (t - track.start_sec) / (first.0 - track.start_sec).max(1e-4);
        first.1 * smoothstep(x) as f32
    } else if t <= last.0 {
        pchip_eval(&track.points, t)
    } else {
        // 保持平台直到 fade_start，随后 C1 平滑收到 0（若末点已在尾窗内，则从末点直接平滑收回）。
        let fade_start = (track.end_sec - release).clamp(last.0, track.end_sec);
        let x = (t - fade_start) / (track.end_sec - fade_start).max(1e-4);
        last.1 * (1.0 - smoothstep(x)) as f32
    }
}

fn score_override_at(tracks: &[ScoreTrackSec], t: f64) -> Option<f32> {
    for track in tracks {
        if t >= track.start_sec && t <= track.end_sec && !track.points.is_empty() {
            return Some(pchip_eval(&track.points, t));
        }
    }
    None
}

pub struct PitchIntervention {
    offsets: Vec<OffsetTrackSec>,
    scores: Vec<ScoreTrackSec>,
}

impl PitchIntervention {
    pub fn new(offsets: Vec<OffsetTrackSec>, scores: Vec<ScoreTrackSec>) -> Self {
        Self { offsets, scores }
    }

    /// 引擎原生（不外露基底曲线）模式下，按半音偏移折算成 `HumanVoice::bend` 比率。
    pub fn bend_ratio_at(&self, t: f64) -> f64 {
        let mut st = 0.0f64;
        for track in &self.offsets {
            if t >= track.start_sec && t <= track.end_sec {
                st += f64::from(offset_value_at(track, t));
            }
        }
        (2.0f64).powf(st / 12.0)
    }

    pub fn apply(&self, base: &PitchCurve) -> PitchCurve {
        let Some(base_segments) = &base.segments else {
            return base.clone();
        };
        let mut final_segments = Vec::with_capacity(base_segments.len());
        for seg in base_segments {
            let mut out_seg = Vec::with_capacity(seg.len());
            for &(t, hz) in seg {
                let base_midi = f64::from(hz_to_midi(hz));
                let midi = score_override_at(&self.scores, t).map_or(base_midi, f64::from)
                    + f64::from({
                        let mut sum = 0.0f32;
                        for track in &self.offsets {
                            if t >= track.start_sec && t <= track.end_sec {
                                sum += offset_value_at(track, t);
                            }
                        }
                        sum
                    });
                out_seg.push((t, midi_to_hz(midi)));
            }
            final_segments.push(out_seg);
        }
        PitchCurve {
            segments: Some(final_segments),
            hop: base.hop,
        }
    }
}

/// 显示在卷帘上的基底与合成后音高采样，按音符分段（休止与末音之后断线不连）。
#[derive(Clone, Debug, Default)]
pub struct DisplayCurves {
    pub base_segments: Vec<Vec<(f64, f32)>>,
    pub final_segments: Vec<Vec<(f64, f32)>>,
    pub has_effective_human: bool,
}

fn series_lookup(segments: &[Vec<(f64, f32)>], tick: f64) -> Option<f32> {
    for seg in segments {
        if seg.len() < 2 {
            continue;
        }
        let first = seg[0].0;
        let last = seg[seg.len() - 1].0;
        if tick < first || tick > last {
            continue;
        }
        if tick == first {
            return Some(seg[0].1);
        }
        let idx = seg
            .partition_point(|(t, _)| *t < tick)
            .max(1)
            .min(seg.len() - 1);
        let (t0, v0) = seg[idx - 1];
        let (t1, v1) = seg[idx];
        let f = ((tick - t0) / (t1 - t0).max(1e-6)) as f32;
        return Some(v0 + (v1 - v0) * f);
    }
    None
}

impl DisplayCurves {
    pub fn base_at(&self, tick: f64) -> Option<f32> {
        series_lookup(&self.base_segments, tick)
    }

    pub fn final_at(&self, tick: f64) -> Option<f32> {
        series_lookup(&self.final_segments, tick).or_else(|| self.base_at(tick))
    }
}

pub fn sample_display_curves(
    notes: &[NoteView],
    tpqn: u64,
    bpm: f64,
    engine: PitchEngineKind,
    check: &parhelion_app::PinCheckReport,
) -> DisplayCurves {
    if notes.is_empty() {
        return DisplayCurves::default();
    }
    let mut sorted = notes.to_vec();
    sorted.sort_by_key(|n| (n.start_tick, n.id.clone()));
    let beat_sec = 60.0 / bpm;
    let start_tick = 0u64;
    let timeline: Vec<TimelineNote> = sorted
        .iter()
        .map(|n| TimelineNote {
            start_sec: LEAD_IN_SEC + (n.start_tick as f64 / tpqn as f64) * beat_sec,
            end_sec: LEAD_IN_SEC + (n.end_tick as f64 / tpqn as f64) * beat_sec,
            midi: crate::pitch_support::semitone_f64(&n.content.pitch),
        })
        .collect();
    let offsets = build_offset_tracks(&sorted, &check.lowered_pitch_offsets, tpqn, bpm, start_tick);
    let scores = build_score_tracks(&sorted, &check.lowered_score_pitch, tpqn, bpm, start_tick);
    let human_active = !offsets.is_empty() || !scores.is_empty();

    let end_sec = timeline.last().map_or(1.0, |n| n.end_sec) + 0.3;

    let pins = PitchIntervention::new(offsets, scores);
    let base_curve = engine.build().run(&timeline, end_sec).ok();
    let final_curve = base_curve.as_ref().map(|base| pins.apply(base));

    let to_xy = |curve: &PitchCurve| -> Vec<Vec<(f64, f32)>> {
        curve
            .segments
            .as_ref()
            .map(|segs| {
                segs.iter()
                    .map(|seg| {
                        seg.iter()
                            .map(|&(t, hz)| {
                                (
                                    tick_from_point_sec(t, tpqn, bpm, start_tick),
                                    hz_to_midi(hz),
                                )
                            })
                            .collect::<Vec<_>>()
                    })
                    .filter(|s: &Vec<(f64, f32)>| s.len() >= 2)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };

    let base_segments = match base_curve.as_ref().and_then(|c| c.segments.as_ref()) {
        Some(_) => base_curve.as_ref().map(to_xy).unwrap_or_default(),
        None => sorted
            .iter()
            .map(|n| {
                let s = n.start_tick as f64;
                let e = n.end_tick as f64;
                let mut pts = vec![(s, crate::pitch_support::semitone_f32(&n.content.pitch))];
                let mut t = s + 12.0;
                while t < e {
                    pts.push((t, crate::pitch_support::semitone_f32(&n.content.pitch)));
                    t += 12.0;
                }
                pts.push((e, crate::pitch_support::semitone_f32(&n.content.pitch)));
                pts
            })
            .collect(),
    };
    let final_segments = final_curve
        .as_ref()
        .filter(|c| c.segments.is_some())
        .map(to_xy)
        .unwrap_or_else(|| base_segments.clone());

    DisplayCurves {
        base_segments,
        final_segments,
        has_effective_human: human_active,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pchip_passes_through_points_without_overshoot() {
        let pts = vec![(0.0, 0.0f32), (1.0, 0.5), (2.0, 0.6), (3.0, 1.4)];
        for &(x, y) in &pts {
            assert!((pchip_eval(&pts, x) - y).abs() < 1e-5);
        }
        for i in 0..1000 {
            let t = i as f64 * 0.003;
            let v = pchip_eval(&pts, t);
            assert!((-0.01..=1.41).contains(&v), "overshoot at {t}: {v}");
        }
    }

    #[test]
    fn offset_curve_holds_tail_and_releases_without_cliff() {
        let track = OffsetTrackSec {
            start_sec: 0.0,
            end_sec: 1.0,
            points: vec![(0.2, -0.2), (0.5, 0.8), (0.75, 1.2)],
        };
        assert_eq!(offset_value_at(&track, 0.0), 0.0);
        assert_eq!(offset_value_at(&track, 1.0), 0.0);
        assert!(offset_value_at(&track, 1.01) == 0.0);
        assert!((offset_value_at(&track, 0.75) - 1.2).abs() < 1e-5);
        assert!((offset_value_at(&track, 0.85) - 1.2).abs() < 1e-5);
        assert!((offset_value_at(&track, 0.92) - 1.2).abs() < 1e-5);
        assert!(offset_value_at(&track, 0.999999).abs() < 1e-3);
        let mut prev = offset_value_at(&track, 0.93);
        let mut max_step = 0.0f32;
        let mut t = 0.931;
        while t < 1.02 {
            let v = offset_value_at(&track, t);
            assert!(
                v >= -1e-6 && v <= prev + 1e-6,
                "tail release not monotone toward 0 at {t}: {v} > {prev}"
            );
            max_step = max_step.max((prev - v).abs());
            prev = v;
            t += 0.001;
        }
        assert!(max_step < 0.05, "tail step too steep per 1ms: {max_step}");
    }

    #[test]
    fn ghost_track_covers_out_of_range_points_and_boundary_continuous() {
        let note = NoteView {
            id: "oor".to_owned(),
            start_tick: 1200,
            end_tick: 1440,
            content: parhelion_app::NoteContent {
                pitch: 69.into(),
                lyric: Some("窗".to_owned()),
                explicit_phonemes: None,
                melisma_flag: false,
            },
        };
        let pts = vec![
            LocalPoint::from_offset_milli(30, -200),
            LocalPoint::from_offset_milli(180, 500),
            LocalPoint::from_offset_milli(300, 900),
        ];
        let tr = ghost_offset_track(&note, &pts, 480, 112.0);
        for p in &pts {
            let t_sec = tr.start_sec + (p.offset_tick as f64 / 480.0) * (60.0 / 112.0);
            assert!(
                t_sec < tr.end_sec,
                "point time must lie inside ghost domain"
            );
            let v = offset_value_at(&tr, t_sec);
            assert!(
                (v - crate::pitch_support::local_semitone_f32(p)).abs() < 1e-4,
                "out-of-range point flattened: v={v} expected {}",
                crate::pitch_support::local_semitone_f32(p)
            );
        }
        // 原音符右边界处左右极限连续（不再从保持值瞬间跳 0）。
        let end_note = tr.start_sec + (240.0 / 480.0) * (60.0 / 112.0);
        let l = offset_value_at(&tr, end_note - 1e-4);
        let r = offset_value_at(&tr, end_note + 1e-4);
        assert!((l - r).abs() < 0.01, "boundary jump: left={l} right={r}");
    }

    fn c(v: i64, d: i64) -> Coord {
        Coord::new(num_bigint::BigInt::from(v), num_bigint::BigInt::from(d))
    }

    #[test]
    fn scalar_frames_empty_points_returns_none_for_every_frame() {
        let out = sample_scalar_curve_frames(&[], &|t| t as f64 * 0.01, &[0.0, 1.0, 2.5]);
        assert_eq!(out, vec![None, None, None]);
    }

    #[test]
    fn scalar_frames_single_point_holds_constant_everywhere() {
        let pts = vec![(480, c(3, 4))];
        let out = sample_scalar_curve_frames(&pts, &|t| t as f64 / 480.0, &[-1.0, 0.5, 1.0, 9.0]);
        for v in out {
            assert!((v.unwrap() - 0.75).abs() < 1e-6);
        }
    }

    #[test]
    fn scalar_frames_clamps_before_first_and_after_last_point() {
        // 故意乱序给点，验证内部按 tick_to_sec 排序。
        let pts = vec![(960, c(3, 1)), (0, c(-1, 1)), (480, c(1, 1))];
        let map = |t: i64| t as f64 / 480.0; // 0s, 1s, 2s
        let out = sample_scalar_curve_frames(&pts, &map, &[-0.5, 0.0, 2.0, 5.0]);
        assert!((out[0].unwrap() + 1.0).abs() < 1e-6);
        assert!((out[1].unwrap() + 1.0).abs() < 1e-6);
        assert!((out[2].unwrap() - 3.0).abs() < 1e-6);
        assert!((out[3].unwrap() - 3.0).abs() < 1e-6);
    }

    #[test]
    fn scalar_frames_pchip_monotone_through_nodes_and_finite_no_nan() {
        let pts = vec![
            (0, c(0, 1)),
            (480, c(1, 2)),
            (960, c(3, 4)),
            (1440, c(2, 1)),
        ];
        let map = |t: i64| t as f64 / 480.0; // nodes at 0, 1, 2, 3 sec
        let times: Vec<f64> = (0..=300)
            .map(|i| -0.5 + f64::from(i) * (4.0 / 300.0))
            .collect();
        let out = sample_scalar_curve_frames(&pts, &map, &times);
        for v in &out {
            assert!(v.is_some_and(|x| x.is_finite()), "non-finite frame sample");
        }
        // 经过节点时刻附近精确命中节点值（含 0.5/0.75/2.0）。
        for (t, expected) in [(0.0, 0.0), (1.0, 0.5), (2.0, 0.75), (3.0, 2.0)] {
            let got = sample_scalar_curve_frames(&pts, &map, &[t])[0].unwrap();
            assert!(
                (got - expected).abs() < 1e-5,
                "node {t}: {got} != {expected}"
            );
        }
        // 0..=1s 单调不减区间不 overshoot、单调递增。
        let mono_times: Vec<f64> = (0..=200).map(|i| f64::from(i) / 200.0).collect();
        let mono = sample_scalar_curve_frames(&pts, &map, &mono_times);
        for pair in mono.windows(2) {
            assert!(pair[1].unwrap() >= pair[0].unwrap() - 1e-6);
            assert!(pair[0].unwrap() >= -1e-6 && pair[1].unwrap() <= 0.5 + 1e-6);
        }
    }

    #[test]
    fn ghost_track_sample_time_aligned_to_track_domain() {
        let note = NoteView {
            id: "n1".to_owned(),
            start_tick: 1200,
            end_tick: 1680,
            content: parhelion_app::NoteContent {
                pitch: 69.into(),
                lyric: Some("窗".to_owned()),
                explicit_phonemes: None,
                melisma_flag: false,
            },
        };
        let pts = vec![
            LocalPoint::from_offset_milli(24, -150),
            LocalPoint::from_offset_milli(104, 650),
            LocalPoint::from_offset_milli(188, 1250),
        ];
        let tr = ghost_offset_track(&note, &pts, 480, 112.0);
        for p in &pts {
            let t_sec = tr.start_sec + (p.offset_tick as f64 / 480.0) * (60.0 / 112.0);
            let v = offset_value_at(&tr, t_sec);
            assert!(
                (v - crate::pitch_support::local_semitone_f32(p)).abs() < 1e-4,
                "point off curve: {v}"
            );
        }
    }
}
