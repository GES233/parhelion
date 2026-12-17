//! 精确有理数坐标。浮点数不属于这一层。

use num_bigint::BigInt;
use num_rational::Ratio;
use num_traits::{One, Zero};

/// 规范形式的有理数：最简分子/分母，分母始终为正。
pub type Coord = Ratio<BigInt>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CoordError {
    ZeroDenominator,
}

/// 与 Lean `Rat.divInt` 一致； Lean 的零除约定返回零。
pub fn div_int(num: BigInt, den: BigInt) -> Coord {
    if den.is_zero() {
        Coord::zero()
    } else {
        Ratio::new(num, den)
    }
}

/// 从分子、分母构造坐标，在公开边界显式拒绝零分母。
pub fn of_fraction(num: BigInt, den: BigInt) -> Result<Coord, CoordError> {
    if den.is_zero() {
        Err(CoordError::ZeroDenominator)
    } else {
        Ok(Ratio::new(num, den))
    }
}

pub fn add(lhs: &Coord, rhs: &Coord) -> Coord {
    lhs + rhs
}

pub fn mul(lhs: &Coord, rhs: &Coord) -> Coord {
    lhs * rhs
}

/// 与 Lean 有理数除法一致；零除返回零。
pub fn div(lhs: &Coord, rhs: &Coord) -> Coord {
    if rhs.is_zero() {
        Coord::zero()
    } else {
        lhs / rhs
    }
}

/// 统一的文本形式：整数或 `num/den`。
pub fn wire(value: &Coord) -> String {
    if value.denom().is_one() {
        value.numer().to_string()
    } else {
        format!("{}/{}", value.numer(), value.denom())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fraction_is_canonical() {
        let value = of_fraction(BigInt::from(6), BigInt::from(-8)).unwrap();
        assert_eq!(value.numer(), &BigInt::from(-3));
        assert_eq!(value.denom(), &BigInt::from(4));
        assert_eq!(wire(&value), "-3/4");
    }

    #[test]
    fn zero_denominator_is_a_tagged_error() {
        assert_eq!(
            of_fraction(BigInt::from(1), BigInt::from(0)),
            Err(CoordError::ZeroDenominator)
        );
    }

    #[test]
    fn zero_has_one_canonical_form() {
        let value = div_int(BigInt::from(0), BigInt::from(-7));
        assert!(value.is_zero());
        assert!(value.denom().is_one());
        assert_eq!(wire(&value), "0");
    }
}
