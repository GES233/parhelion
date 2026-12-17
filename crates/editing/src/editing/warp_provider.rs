//! 非 ripple 局部 Warp 与精确 tick/frame tempo 复合。

use num_bigint::BigInt;
use num_traits::Zero;

use crate::temporal::{
    anchor::Metric,
    coord::{self, Coord},
    op::Op,
    space::{Entry, Version},
    warp::{AssemblyError, Interval, Piece, Warp},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CoordDomain {
    Tick,
    Frame,
}

pub type TrackSpans<Id> = Vec<(Version, Vec<(Id, Interval)>)>;
pub type TempoStep = (u64, u64);
pub type TempoPair = (Vec<TempoStep>, Vec<TempoStep>);

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WarpConstructionError {
    Assembly(AssemblyError),
    MissingTempoEvents,
    InvalidTempoSteps,
    InvalidFrameRate,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WarpProviderError {
    ConstructionFailed(WarpConstructionError),
    WarpProviderRequired,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WarpIntent {
    Hole(Interval),
    Segment { old: Interval, new: Interval },
}

impl WarpIntent {
    fn old_span(&self) -> &Interval {
        match self {
            Self::Hole(old) | Self::Segment { old, .. } => old,
        }
    }

    fn rank(&self) -> u8 {
        match self {
            Self::Hole(_) => 0,
            Self::Segment { .. } => 1,
        }
    }
}

pub struct FrameContext<F> {
    pub tempo_pair_at: F,
    pub frame_rate: Coord,
    pub tpqn: u64,
}

fn nat(value: u64) -> Coord {
    Coord::from_integer(BigInt::from(value))
}

/// 取版本号不超过 `version` 的最新快照；同版本时后出现的快照获胜。
pub fn spans_at<Id>(track_spans: &TrackSpans<Id>, version: Version) -> &[(Id, Interval)] {
    let mut best: Option<(Version, &[(Id, Interval)])> = None;
    for (candidate_version, spans) in track_spans {
        if *candidate_version <= version
            && best
                .as_ref()
                .is_none_or(|(best_version, _)| candidate_version >= best_version)
        {
            best = Some((*candidate_version, spans));
        }
    }
    best.map_or(&[], |(_, spans)| spans)
}

fn intent<Id: Eq>(old_spans: &[(Id, Interval)], op: &Op<Id>) -> Vec<WarpIntent> {
    match op {
        Op::Retime {
            old_span, new_span, ..
        } => {
            if old_span.0 >= old_span.1 {
                Vec::new()
            } else if new_span.0 >= new_span.1 {
                vec![WarpIntent::Hole((**old_span).clone())]
            } else {
                vec![WarpIntent::Segment {
                    old: (**old_span).clone(),
                    new: (**new_span).clone(),
                }]
            }
        }
        Op::Delete { id } => old_spans
            .iter()
            .find(|(candidate, _)| candidate == id)
            .map(|(_, span)| vec![WarpIntent::Hole(span.clone())])
            .unwrap_or_default(),
        Op::Insert { .. } | Op::Split { .. } | Op::Merge { .. } | Op::Move { .. } => Vec::new(),
    }
}

pub fn batch_intents<Id: Eq>(
    track_spans: &TrackSpans<Id>,
    version: Version,
    ops: &[Op<Id>],
) -> Vec<WarpIntent> {
    let old_spans = if version == 0 {
        &[][..]
    } else {
        spans_at(track_spans, version - 1)
    };
    let mut result = Vec::new();
    for item in ops.iter().flat_map(|op| intent(old_spans, op)) {
        if !result.contains(&item) {
            result.push(item);
        }
    }
    result
}

pub fn domain<Id, CoordTag>(
    track_spans: &TrackSpans<Id>,
    anchors: &[Metric<CoordTag>],
    intents: &[WarpIntent],
) -> Interval {
    let mut lower = Coord::zero();
    let mut upper = Coord::zero();
    let mut include = |value: &Coord| {
        lower = lower.clone().min(value.clone());
        upper = upper.clone().max(value.clone());
    };

    for (_, spans) in track_spans {
        for (_, (start, stop)) in spans {
            include(start);
            include(stop);
        }
    }
    for anchor in anchors {
        include(&anchor.start);
        include(&anchor.stop);
    }
    for intent in intents {
        let old = intent.old_span();
        include(&old.0);
        include(&old.1);
        if let WarpIntent::Segment { new, .. } = intent {
            include(&new.0);
            include(&new.1);
        }
    }
    (lower, upper)
}

pub fn sort_intents(intents: &[WarpIntent]) -> Vec<WarpIntent> {
    let mut result = intents.to_vec();
    result.sort_by(|left, right| {
        let left_old = left.old_span();
        let right_old = right.old_span();
        left_old
            .0
            .cmp(&right_old.0)
            .then_with(|| left_old.1.cmp(&right_old.1))
            .then_with(|| left.rank().cmp(&right.rank()))
    });
    result
}

pub fn merge_overlaps(intents: &[WarpIntent]) -> Vec<WarpIntent> {
    let mut result: Vec<WarpIntent> = Vec::new();
    for item in sort_intents(intents) {
        let item_old = item.old_span();
        if let Some(previous) = result.last_mut() {
            let previous_old = previous.old_span();
            if item_old.0 < previous_old.1 {
                *previous = WarpIntent::Hole((
                    previous_old.0.clone().min(item_old.0.clone()),
                    previous_old.1.clone().max(item_old.1.clone()),
                ));
                continue;
            }
        }
        result.push(item);
    }
    result
}

fn push_gap(pieces: &mut Vec<Piece>, cursor: &Coord, stop: &Coord) {
    if cursor < stop {
        pieces.push(Piece {
            old_start: cursor.clone(),
            old_stop: stop.clone(),
            new_start: cursor.clone(),
            new_stop: stop.clone(),
        });
    }
}

pub fn tile(affected: &[WarpIntent], lower: &Coord, upper: &Coord) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut cursor = lower.clone();
    for intent in affected {
        let old = intent.old_span();
        push_gap(&mut pieces, &cursor, &old.0);
        if let WarpIntent::Segment { new, .. } = intent {
            pieces.push(Piece {
                old_start: old.0.clone(),
                old_stop: old.1.clone(),
                new_start: new.0.clone(),
                new_stop: new.1.clone(),
            });
        }
        cursor = old.1.clone();
    }
    push_gap(&mut pieces, &cursor, upper);
    pieces
}

pub fn enforce_monotone(pieces: &[Piece]) -> Vec<Piece> {
    let mut result = Vec::new();
    let mut watermark: Option<Coord> = None;
    for piece in pieces {
        let Some(current) = watermark.as_ref() else {
            watermark = Some(piece.new_stop.clone());
            result.push(piece.clone());
            continue;
        };
        if current <= &piece.new_start {
            watermark = Some(piece.new_stop.clone());
            result.push(piece.clone());
        } else if piece.old_start == piece.new_start
            && piece.old_stop == piece.new_stop
            && current < &piece.old_stop
        {
            let truncated = Piece {
                old_start: current.clone(),
                old_stop: piece.old_stop.clone(),
                new_start: current.clone(),
                new_stop: piece.old_stop.clone(),
            };
            watermark = Some(piece.old_stop.clone());
            result.push(truncated);
        }
    }
    result
}

pub fn warp_from_intents(
    intents: &[WarpIntent],
    lower: &Coord,
    upper: &Coord,
) -> Result<Warp, WarpConstructionError> {
    let affected = merge_overlaps(intents);
    let pieces = enforce_monotone(&tile(&affected, lower, upper));
    let segments = pieces
        .iter()
        .map(|piece| {
            (
                (piece.old_start.clone(), piece.old_stop.clone()),
                (piece.new_start.clone(), piece.new_stop.clone()),
            )
        })
        .collect::<Vec<_>>();
    Warp::from_segments(&segments).map_err(WarpConstructionError::Assembly)
}

pub fn build_warp<Id: Eq, CoordTag>(
    track_spans: &TrackSpans<Id>,
    anchors: &[Metric<CoordTag>],
    version: Version,
    ops: &[Op<Id>],
) -> Result<Warp, WarpConstructionError> {
    let intents = batch_intents(track_spans, version, ops);
    if intents.is_empty() {
        return Ok(Warp::Identity);
    }
    let (lower, upper) = domain(track_spans, anchors, &intents);
    warp_from_intents(&intents, &lower, &upper)
}

pub fn check_tempo_steps(
    steps: Option<&[TempoStep]>,
) -> Result<Vec<TempoStep>, WarpConstructionError> {
    let Some(steps) = steps else {
        return Err(WarpConstructionError::MissingTempoEvents);
    };
    let Some(((first_tick, _), _)) = steps.split_first() else {
        return Err(WarpConstructionError::MissingTempoEvents);
    };
    if *first_tick != 0
        || steps.iter().any(|(_, milli)| *milli == 0)
        || steps.windows(2).any(|pair| pair[0].0 >= pair[1].0)
    {
        return Err(WarpConstructionError::InvalidTempoSteps);
    }
    Ok(steps.to_vec())
}

pub fn cast_frame_rate(rate: &Coord) -> Result<Coord, WarpConstructionError> {
    if rate > &Coord::zero() {
        Ok(rate.clone())
    } else {
        Err(WarpConstructionError::InvalidFrameRate)
    }
}

pub fn frames_per_tick(milli: u64, fps: &Coord, tpqn: u64) -> Coord {
    coord::div(
        &coord::mul(&nat(60_000), fps),
        &coord::mul(&nat(milli), &nat(tpqn)),
    )
}

pub fn tempo_pieces(
    steps: &[TempoStep],
    fps: &Coord,
    tpqn: u64,
    tick_upper: &Coord,
    frame_current: &Coord,
) -> Vec<Piece> {
    let mut result = Vec::new();
    let mut frame_current = frame_current.clone();
    for (index, (tick_current, milli)) in steps.iter().enumerate() {
        let tick_current = nat(*tick_current);
        let tick_stop = steps.get(index + 1).map_or_else(
            || tick_upper.clone(),
            |(next_tick, _)| nat(*next_tick).min(tick_upper.clone()),
        );
        if tick_current >= tick_stop {
            break;
        }
        let frame_stop =
            &frame_current + frames_per_tick(*milli, fps, tpqn) * (&tick_stop - &tick_current);
        result.push(Piece {
            old_start: tick_current,
            old_stop: tick_stop,
            new_start: frame_current,
            new_stop: frame_stop.clone(),
        });
        frame_current = frame_stop;
    }
    result
}

pub fn tempo_warp(
    steps: &[TempoStep],
    fps: &Coord,
    tpqn: u64,
    tick_upper: &Coord,
) -> Result<Warp, WarpConstructionError> {
    let pieces = tempo_pieces(steps, fps, tpqn, tick_upper, &Coord::zero());
    let segments = pieces
        .iter()
        .map(|piece| {
            (
                (piece.old_start.clone(), piece.old_stop.clone()),
                (piece.new_start.clone(), piece.new_stop.clone()),
            )
        })
        .collect::<Vec<_>>();
    Warp::from_segments(&segments).map_err(WarpConstructionError::Assembly)
}

pub fn tick_preimage_bound(
    anchors: &[Metric<CoordDomain>],
    steps: &[TempoStep],
    fps: &Coord,
    tpqn: u64,
) -> Coord {
    let max_frame = anchors
        .iter()
        .filter(|anchor| anchor.coord == CoordDomain::Frame)
        .fold(Coord::zero(), |current, anchor| {
            current.max(anchor.start.clone()).max(anchor.stop.clone())
        });
    let max_milli = steps
        .iter()
        .fold(0_u64, |current, (_, milli)| current.max(*milli));
    coord::div(
        &coord::mul(&max_frame, &coord::mul(&nat(max_milli), &nat(tpqn))),
        &coord::mul(&nat(60_000), fps),
    )
}

pub fn frame_domain<Id>(
    track_spans: &TrackSpans<Id>,
    anchors: &[Metric<CoordDomain>],
    intents: &[WarpIntent],
    steps_list: &[Vec<TempoStep>],
    fps: &Coord,
    tpqn: u64,
) -> Interval {
    let (lower, mut upper) = domain(track_spans, anchors, intents);
    for steps in steps_list {
        upper = upper.max(tick_preimage_bound(anchors, steps, fps, tpqn));
    }
    (lower, upper)
}

pub fn tempo_shift(
    steps_old: Option<&[TempoStep]>,
    steps_new: Option<&[TempoStep]>,
    frame_rate: &Coord,
    tpqn: u64,
    anchors: &[Metric<CoordDomain>],
) -> Result<Warp, WarpConstructionError> {
    let fps = cast_frame_rate(frame_rate)?;
    let old = check_tempo_steps(steps_old)?;
    let new = check_tempo_steps(steps_new)?;
    if old == new {
        return Ok(Warp::Identity);
    }
    let upper = tick_preimage_bound(anchors, &old, &fps, tpqn)
        .max(tick_preimage_bound(anchors, &new, &fps, tpqn));
    let old_warp = tempo_warp(&old, &fps, tpqn, &upper)?;
    let new_warp = tempo_warp(&new, &fps, tpqn, &upper)?;
    Ok(Warp::compose(&new_warp, &old_warp.invert()))
}

pub fn build_frame_over_tick<Id: Eq, F>(
    track_spans: &TrackSpans<Id>,
    anchors: &[Metric<CoordDomain>],
    context: &FrameContext<F>,
    version: Version,
    ops: &[Op<Id>],
) -> Result<Warp, WarpConstructionError>
where
    F: Fn(Version) -> Option<TempoPair>,
{
    let intents = batch_intents(track_spans, version, ops);
    if intents.is_empty() {
        return Ok(Warp::Identity);
    }
    let (steps_old, steps_new) =
        (context.tempo_pair_at)(version).ok_or(WarpConstructionError::MissingTempoEvents)?;
    let old = check_tempo_steps(Some(&steps_old))?;
    let new = check_tempo_steps(Some(&steps_new))?;
    let fps = cast_frame_rate(&context.frame_rate)?;
    let (lower, upper) = frame_domain(
        track_spans,
        anchors,
        &intents,
        &[old.clone(), new.clone()],
        &fps,
        context.tpqn,
    );
    let tick_warp = warp_from_intents(&intents, &lower, &upper)?;
    let old_warp = tempo_warp(&old, &fps, context.tpqn, &upper)?;
    let new_warp = tempo_warp(&new, &fps, context.tpqn, &upper)?;
    Ok(Warp::compose(
        &new_warp,
        &Warp::compose(&tick_warp, &old_warp.invert()),
    ))
}

fn wrap_provider_error(
    result: Result<Warp, WarpConstructionError>,
) -> Result<Warp, WarpProviderError> {
    result.map_err(WarpProviderError::ConstructionFailed)
}

pub fn tick<'a, Id: Eq>(
    track_spans: &'a TrackSpans<Id>,
    anchors: &'a [Metric<CoordDomain>],
) -> impl FnMut(&CoordDomain, &Entry<Id>) -> Result<Warp, WarpProviderError> + 'a {
    move |_coord, entry| wrap_provider_error(build_warp(track_spans, anchors, entry.0, &entry.1))
}

pub fn frame<'a, Id: Eq>(
    track_spans: &'a TrackSpans<Id>,
    anchors: &'a [Metric<CoordDomain>],
) -> impl FnMut(&CoordDomain, &Entry<Id>) -> Result<Warp, WarpProviderError> + 'a {
    tick(track_spans, anchors)
}

pub fn frame_over_tick<'a, Id: Eq, F>(
    track_spans: &'a TrackSpans<Id>,
    anchors: &'a [Metric<CoordDomain>],
    context: &'a FrameContext<F>,
) -> impl FnMut(&CoordDomain, &Entry<Id>) -> Result<Warp, WarpProviderError> + 'a
where
    F: Fn(Version) -> Option<TempoPair>,
{
    move |_coord, entry| {
        wrap_provider_error(build_frame_over_tick(
            track_spans,
            anchors,
            context,
            entry.0,
            &entry.1,
        ))
    }
}

pub fn supported_coords() -> [CoordDomain; 2] {
    [CoordDomain::Frame, CoordDomain::Tick]
}

pub fn for_coord<'a, Id: Eq, F>(
    coord: CoordDomain,
    track_spans: &'a TrackSpans<Id>,
    anchors: &'a [Metric<CoordDomain>],
    frame_context: Option<&'a FrameContext<F>>,
) -> impl FnMut(&CoordDomain, &Entry<Id>) -> Result<Warp, WarpProviderError> + 'a
where
    F: Fn(Version) -> Option<TempoPair>,
{
    move |requested, entry| match (coord, requested, frame_context) {
        (CoordDomain::Tick, CoordDomain::Frame, None) => {
            Err(WarpProviderError::WarpProviderRequired)
        }
        (CoordDomain::Tick, CoordDomain::Frame, Some(context)) => wrap_provider_error(
            build_frame_over_tick(track_spans, anchors, context, entry.0, &entry.1),
        ),
        _ => wrap_provider_error(build_warp(track_spans, anchors, entry.0, &entry.1)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(start: i64, stop: i64) -> Interval {
        (nat(start as u64), nat(stop as u64))
    }

    #[test]
    fn spans_at_handles_unordered_and_duplicate_versions() {
        let spans = vec![
            (2, vec![("first", span(0, 1))]),
            (1, vec![("older", span(0, 2))]),
            (2, vec![("last", span(0, 3))]),
        ];
        assert_eq!(spans_at(&spans, 0), &[]);
        assert_eq!(spans_at(&spans, 1)[0].0, "older");
        assert_eq!(spans_at(&spans, 2)[0].0, "last");
    }

    #[test]
    fn tempo_shift_validates_frame_rate_before_tempo_steps() {
        assert_eq!(
            tempo_shift(None, None, &Coord::zero(), 480, &[]),
            Err(WarpConstructionError::InvalidFrameRate)
        );
        assert_eq!(
            tempo_shift(Some(&[]), None, &nat(100), 480, &[]),
            Err(WarpConstructionError::MissingTempoEvents)
        );
    }

    #[test]
    fn empty_frame_over_tick_batch_does_not_read_tempo_context() {
        let spans = TrackSpans::<&str>::new();
        let context = FrameContext {
            tempo_pair_at: |_| panic!("empty batch must not request tempo"),
            frame_rate: Coord::zero(),
            tpqn: 0,
        };
        assert_eq!(
            build_frame_over_tick(&spans, &[], &context, 1, &[]),
            Ok(Warp::Identity)
        );
    }
}
