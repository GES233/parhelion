//! 精确的抽象音高与精确投影。
//!
//! - `Pitch::Midi` 保存精确半音坐标，整数 MIDI 音号直接落在该坐标上。
//! - `Pitch::Ratio` 保存相对参考音的精确频率比。
//! - 无法在精确域内完成的 Hz/MIDI 换算由宿主在边界完成，不进入这一层。

use num_bigint::BigInt;
use num_traits::Zero;

use crate::temporal::coord::{Coord, div_int};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PitchError {
    NonPositiveRatio(Coord),
    ZeroDivisions,
}

/// 精确的抽象音高。构造器不锁定律制；非法输入由 [`Pitch::of_ratio`] 与
/// [`Pitch::of_edo`] 显式拒绝。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Pitch {
    Midi(Coord),
    Ratio(Coord),
}

/// 抽象音高的精确投影：MIDI 半音坐标或相对参考音的频率比。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PitchProjection {
    Midi(Coord),
    FrequencyRatio(Coord),
}

impl From<i8> for Pitch {
    fn from(value: i8) -> Self {
        Self::Midi(Coord::from_integer(BigInt::from(value)))
    }
}

impl From<i16> for Pitch {
    fn from(value: i16) -> Self {
        Self::Midi(Coord::from_integer(BigInt::from(value)))
    }
}

impl From<i32> for Pitch {
    fn from(value: i32) -> Self {
        Self::Midi(Coord::from_integer(BigInt::from(value)))
    }
}

impl From<i64> for Pitch {
    fn from(value: i64) -> Self {
        Self::Midi(Coord::from_integer(BigInt::from(value)))
    }
}

impl From<isize> for Pitch {
    fn from(value: isize) -> Self {
        Self::Midi(Coord::from_integer(BigInt::from(value)))
    }
}

impl From<u8> for Pitch {
    fn from(value: u8) -> Self {
        Self::Midi(Coord::from_integer(BigInt::from(value)))
    }
}

impl From<u16> for Pitch {
    fn from(value: u16) -> Self {
        Self::Midi(Coord::from_integer(BigInt::from(value)))
    }
}

impl From<u32> for Pitch {
    fn from(value: u32) -> Self {
        Self::Midi(Coord::from_integer(BigInt::from(value)))
    }
}

impl From<u64> for Pitch {
    fn from(value: u64) -> Self {
        Self::Midi(Coord::from_integer(BigInt::from(value)))
    }
}

impl From<usize> for Pitch {
    fn from(value: usize) -> Self {
        Self::Midi(Coord::from_integer(BigInt::from(value)))
    }
}

impl Pitch {
    /// 相对 1/1 的有理频率比；零和负数显式拒绝。
    pub fn of_ratio(value: Coord) -> Result<Self, PitchError> {
        if value > Coord::zero() {
            Ok(Self::Ratio(value))
        } else {
            Err(PitchError::NonPositiveRatio(value))
        }
    }

    /// N 等分八度中的第 `step` 步，投影为精确的 12ET 半音坐标 `12 * step / N`。
    pub fn of_edo(divisions: u64, step: BigInt) -> Result<Self, PitchError> {
        if divisions == 0 {
            return Err(PitchError::ZeroDivisions);
        }
        Ok(Self::Midi(div_int(
            BigInt::from(12) * step,
            BigInt::from(divisions),
        )))
    }

    /// 以音分给出的音高，投影为半音坐标 `cents / 100`。
    pub fn of_cents(cents: Coord) -> Self {
        Self::Midi(cents / BigInt::from(100))
    }

    /// 抽象音高的精确投影；这是声明式的 MIDI pitch or frequency 分派。
    pub fn exact(&self) -> PitchProjection {
        match self {
            Self::Midi(semitones) => PitchProjection::Midi(semitones.clone()),
            Self::Ratio(ratio) => PitchProjection::FrequencyRatio(ratio.clone()),
        }
    }

    /// 仅在精确等于 MIDI 半音坐标时返回值；纯律比例需由宿主近似。
    pub fn to_midi(&self) -> Option<Coord> {
        match self {
            Self::Midi(semitones) => Some(semitones.clone()),
            Self::Ratio(_) => None,
        }
    }

    /// 仅在精确等于频率比时返回值；MIDI 半音坐标需由宿主近似。
    pub fn to_frequency_ratio(&self) -> Option<Coord> {
        match self {
            Self::Midi(_) => None,
            Self::Ratio(ratio) => Some(ratio.clone()),
        }
    }
}

impl PitchProjection {
    pub fn to_midi(&self) -> Option<Coord> {
        match self {
            Self::Midi(semitones) => Some(semitones.clone()),
            Self::FrequencyRatio(_) => None,
        }
    }

    pub fn to_frequency_ratio(&self) -> Option<Coord> {
        match self {
            Self::Midi(_) => None,
            Self::FrequencyRatio(ratio) => Some(ratio.clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn coord(num: i64, den: i64) -> Coord {
        div_int(BigInt::from(num), BigInt::from(den))
    }

    #[test]
    fn edo_steps_are_exact_semitone_coordinates() {
        assert_eq!(
            Pitch::of_edo(31, BigInt::from(5)),
            Ok(Pitch::Midi(coord(60, 31)))
        );
        assert_eq!(
            Pitch::of_edo(0, BigInt::from(1)),
            Err(PitchError::ZeroDivisions)
        );
    }

    #[test]
    fn exact_projections_never_cross_domains() {
        let midi = Pitch::Midi(coord(19, 2));
        let ratio = Pitch::Ratio(coord(3, 2));
        assert_eq!(midi.exact(), PitchProjection::Midi(coord(19, 2)));
        assert_eq!(ratio.exact(), PitchProjection::FrequencyRatio(coord(3, 2)));
        assert_eq!(ratio.to_midi(), None);
        assert_eq!(midi.to_frequency_ratio(), None);
        assert_eq!(midi.to_midi(), Some(coord(19, 2)));
        assert_eq!(ratio.to_frequency_ratio(), Some(coord(3, 2)));
    }

    #[test]
    fn ratios_must_be_positive() {
        assert_eq!(
            Pitch::of_ratio(coord(-3, 2)),
            Err(PitchError::NonPositiveRatio(coord(-3, 2)))
        );
        assert_eq!(
            Pitch::of_ratio(coord(0, 1)),
            Err(PitchError::NonPositiveRatio(coord(0, 1)))
        );
    }
}
