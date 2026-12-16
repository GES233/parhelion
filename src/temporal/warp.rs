//! 分段严格线性映射、偏复合、形式逆与区间覆盖。

use super::coord::Coord;

pub type Interval = (Coord, Coord);

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Piece {
    pub old_start: Coord,
    pub old_stop: Coord,
    pub new_start: Coord,
    pub new_stop: Coord,
}

impl Piece {
    pub fn valid(&self) -> bool {
        self.old_start < self.old_stop && self.new_start < self.new_stop
    }

    /// 段内精确插值；调用方负责提供合法段。
    pub fn eval(&self, value: &Coord) -> Coord {
        &self.new_start
            + (value - &self.old_start) * (&self.new_stop - &self.new_start)
                / (&self.old_stop - &self.old_start)
    }

    /// 在严格单段上把新坐标反解回旧坐标。
    pub fn eval_inverse(&self, value: &Coord) -> Coord {
        &self.old_start
            + (value - &self.new_start) * (&self.old_stop - &self.old_start)
                / (&self.new_stop - &self.new_start)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Warp {
    Identity,
    Pieces(Vec<Piece>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AssemblyError {
    InvalidSegment,
    SegmentsOverlap,
    NonMonotone,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Coverage {
    Ok(Interval),
    Clip {
        covered: Vec<Interval>,
        lost: Vec<Interval>,
    },
    Undefined,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IntervalError {
    InvalidInterval,
}

/// 稳定的旧定义域起点排序；相同起点保持输入顺序。
fn sort_pieces(pieces: &[Piece]) -> Vec<Piece> {
    let mut sorted = Vec::with_capacity(pieces.len());
    for piece in pieces {
        let position = sorted
            .iter()
            .position(|other: &Piece| piece.old_start < other.old_start)
            .unwrap_or(sorted.len());
        sorted.insert(position, piece.clone());
    }
    sorted
}

impl Warp {
    pub fn valid(&self) -> bool {
        match self {
            Self::Identity => true,
            Self::Pieces(pieces) => {
                pieces.iter().all(Piece::valid)
                    && pieces.windows(2).all(|pair| {
                        let [left, right] = pair else {
                            unreachable!("windows(2) always yields two pieces")
                        };
                        left.old_start <= right.old_start
                            && left.old_stop <= right.old_start
                            && left.new_stop <= right.new_start
                    })
            }
        }
    }

    /// 点传输。共享端点由第一段获胜，未覆盖区域返回 `None`。
    pub fn eval_at(&self, value: &Coord) -> Option<Coord> {
        match self {
            Self::Identity => Some(value.clone()),
            Self::Pieces(pieces) => pieces
                .iter()
                .find(|piece| piece.old_start <= *value && *value <= piece.old_stop)
                .map(|piece| piece.eval(value)),
        }
    }

    /// 偏复合：`outer.compose(inner)` 先走 `inner`，再走 `outer`。
    /// 仅保留长度非零的定义域交集，孤立相切点会被丢弃。
    pub fn compose(outer: &Self, inner: &Self) -> Self {
        match (outer, inner) {
            (Self::Identity, _) => inner.clone(),
            (_, Self::Identity) => outer.clone(),
            (Self::Pieces(outer_pieces), Self::Pieces(inner_pieces)) => {
                let mut composed = Vec::new();
                for inner_piece in inner_pieces {
                    for outer_piece in outer_pieces {
                        let lo = inner_piece
                            .new_start
                            .clone()
                            .max(outer_piece.old_start.clone());
                        let hi = inner_piece
                            .new_stop
                            .clone()
                            .min(outer_piece.old_stop.clone());
                        if lo < hi {
                            composed.push(Piece {
                                old_start: inner_piece.eval_inverse(&lo),
                                old_stop: inner_piece.eval_inverse(&hi),
                                new_start: outer_piece.eval(&lo),
                                new_stop: outer_piece.eval(&hi),
                            });
                        }
                    }
                }
                Self::Pieces(sort_pieces(&composed))
            }
        }
    }

    /// 形式逆：交换新旧坐标，不填补原像之间的空隙。
    pub fn invert(&self) -> Self {
        match self {
            Self::Identity => Self::Identity,
            Self::Pieces(pieces) => {
                let inverted = pieces
                    .iter()
                    .map(|piece| Piece {
                        old_start: piece.new_start.clone(),
                        old_stop: piece.new_stop.clone(),
                        new_start: piece.old_start.clone(),
                        new_stop: piece.old_stop.clone(),
                    })
                    .collect::<Vec<_>>();
                Self::Pieces(sort_pieces(&inverted))
            }
        }
    }

    pub fn from_segments(segments: &[(Interval, Interval)]) -> Result<Self, AssemblyError> {
        let mut pieces = Vec::with_capacity(segments.len());
        for ((old_start, old_stop), (new_start, new_stop)) in segments {
            if old_start >= old_stop || new_start >= new_stop {
                return Err(AssemblyError::InvalidSegment);
            }
            pieces.push(Piece {
                old_start: old_start.clone(),
                old_stop: old_stop.clone(),
                new_start: new_start.clone(),
                new_stop: new_stop.clone(),
            });
        }

        let pieces = sort_pieces(&pieces);
        for pair in pieces.windows(2) {
            let [left, right] = pair else {
                unreachable!("windows(2) always yields two pieces")
            };
            if right.old_start < left.old_stop {
                return Err(AssemblyError::SegmentsOverlap);
            }
            if right.new_start < left.new_stop {
                return Err(AssemblyError::NonMonotone);
            }
        }
        Ok(Self::Pieces(pieces))
    }

    pub fn from_span(old_span: &Interval, new_span: &Interval) -> Result<Self, AssemblyError> {
        Self::from_segments(&[(old_span.clone(), new_span.clone())])
    }

    /// 区间传输：完整覆盖、部分覆盖和完全丢失分别返回 Ok、Clip、Undefined。
    pub fn map_interval(&self, start: &Coord, stop: &Coord) -> Result<Coverage, IntervalError> {
        if stop < start {
            return Err(IntervalError::InvalidInterval);
        }
        match self {
            Self::Identity => Ok(Coverage::Ok((start.clone(), stop.clone()))),
            Self::Pieces(pieces) => {
                let fragments = Fragment::collect(pieces, start, stop);
                let Some(first) = fragments.first() else {
                    return Ok(Coverage::Undefined);
                };

                let lost = gaps(&fragments, start, stop);
                if lost.is_empty() {
                    let last = if start == stop {
                        first
                    } else {
                        fragments.last().unwrap_or(first)
                    };
                    Ok(Coverage::Ok((
                        first.piece.eval(start),
                        last.piece.eval(stop),
                    )))
                } else {
                    let covered = fragments
                        .iter()
                        .map(|fragment| {
                            (
                                fragment.piece.eval(&fragment.lo),
                                fragment.piece.eval(&fragment.hi),
                            )
                        })
                        .collect();
                    Ok(Coverage::Clip { covered, lost })
                }
            }
        }
    }
}

struct Fragment<'a> {
    lo: Coord,
    hi: Coord,
    piece: &'a Piece,
}

impl<'a> Fragment<'a> {
    fn collect(pieces: &'a [Piece], start: &Coord, stop: &Coord) -> Vec<Self> {
        pieces
            .iter()
            .filter_map(|piece| {
                let lo = piece.old_start.clone().max(start.clone());
                let hi = piece.old_stop.clone().min(stop.clone());
                if lo <= hi && (start == stop || lo < hi) {
                    Some(Self { lo, hi, piece })
                } else {
                    None
                }
            })
            .collect()
    }
}

fn gaps(fragments: &[Fragment<'_>], start: &Coord, stop: &Coord) -> Vec<Interval> {
    let mut lost = Vec::new();
    let mut cursor = start.clone();
    for fragment in fragments {
        if cursor < fragment.lo {
            lost.push((cursor.clone(), fragment.lo.clone()));
        }
        cursor = cursor.max(fragment.hi.clone());
    }
    if cursor < *stop {
        lost.push((cursor, stop.clone()));
    }
    lost
}

#[cfg(test)]
mod tests {
    use super::*;
    use num_bigint::BigInt;
    use num_rational::Ratio;

    fn coord(value: i64) -> Coord {
        Ratio::from_integer(BigInt::from(value))
    }

    fn piece(old_start: i64, old_stop: i64, new_start: i64, new_stop: i64) -> Piece {
        Piece {
            old_start: coord(old_start),
            old_stop: coord(old_stop),
            new_start: coord(new_start),
            new_stop: coord(new_stop),
        }
    }

    #[test]
    fn equal_sort_keys_keep_input_order() {
        let first = piece(0, 1, 10, 11);
        let second = piece(0, 2, 20, 22);
        let sorted = sort_pieces(&[first.clone(), second.clone()]);
        assert_eq!(sorted, vec![first, second]);
    }

    #[test]
    fn shared_point_uses_the_first_piece() {
        let warp = Warp::Pieces(vec![piece(0, 1, 0, 2), piece(1, 3, 5, 7)]);
        assert_eq!(warp.eval_at(&coord(1)), Some(coord(2)));
    }

    #[test]
    fn tangent_composition_has_no_piece() {
        let inner = Warp::Pieces(vec![piece(0, 1, 0, 1)]);
        let outer = Warp::Pieces(vec![piece(1, 2, 10, 20)]);
        assert_eq!(Warp::compose(&outer, &inner), Warp::Pieces(vec![]));
        assert_eq!(Warp::compose(&outer, &inner).eval_at(&coord(1)), None);
    }

    #[test]
    fn endpoint_only_contact_is_not_interval_coverage() {
        let warp = Warp::Pieces(vec![piece(0, 1, 0, 2), piece(1, 3, 5, 7)]);
        assert_eq!(
            warp.map_interval(&coord(-1), &coord(0)),
            Ok(Coverage::Undefined)
        );
    }
}
