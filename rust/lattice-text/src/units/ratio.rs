use std::cmp::Ordering;

use crate::numeric::{Decimal, Rounding};

/// An exact fraction for unit factors that no decimal can hold, such as 5/9.
///
/// Every operation returns `None` instead of overflowing or rounding. Amounts that are read from
/// text or reported back are [`Decimal`] values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Ratio {
    num: i128,
    den: i128,
}

fn gcd(a: u128, b: u128) -> u128 {
    let (mut a, mut b) = (a, b);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

impl Ratio {
    pub const ZERO: Self = Self { num: 0, den: 1 };
    pub const ONE: Self = Self { num: 1, den: 1 };

    pub fn new(num: i128, den: i128) -> Option<Self> {
        if den == 0 {
            return None;
        }
        let divisor = i128::try_from(gcd(num.unsigned_abs(), den.unsigned_abs())).ok()?;
        let (num, den) = (num.checked_div(divisor)?, den.checked_div(divisor)?);
        if den < 0 {
            Some(Self {
                num: num.checked_neg()?,
                den: den.checked_neg()?,
            })
        } else {
            Some(Self { num, den })
        }
    }

    pub const fn integer(value: i128) -> Self {
        Self { num: value, den: 1 }
    }

    pub fn power_of_ten(exponent: i32) -> Option<Self> {
        let scale = 10i128.checked_pow(exponent.unsigned_abs())?;
        if exponent < 0 {
            Self::new(1, scale)
        } else {
            Self::new(scale, 1)
        }
    }

    pub fn is_zero(self) -> bool {
        self.num == 0
    }

    pub fn is_integer(self) -> bool {
        self.den == 1
    }

    pub fn whole(self) -> Option<i128> {
        self.is_integer().then_some(self.num)
    }

    pub fn abs(self) -> Option<Self> {
        Some(Self {
            num: self.num.checked_abs()?,
            den: self.den,
        })
    }

    pub fn neg(self) -> Option<Self> {
        Some(Self {
            num: self.num.checked_neg()?,
            den: self.den,
        })
    }

    pub fn add(self, other: Self) -> Option<Self> {
        let divisor =
            i128::try_from(gcd(self.den.unsigned_abs(), other.den.unsigned_abs())).ok()?;
        let left = self.num.checked_mul(other.den / divisor)?;
        let right = other.num.checked_mul(self.den / divisor)?;
        Self::new(
            left.checked_add(right)?,
            self.den.checked_mul(other.den / divisor)?,
        )
    }

    pub fn sub(self, other: Self) -> Option<Self> {
        self.add(other.neg()?)
    }

    pub fn mul(self, other: Self) -> Option<Self> {
        let left = Self::new(self.num, other.den)?;
        let right = Self::new(other.num, self.den)?;
        Self::new(
            left.num.checked_mul(right.num)?,
            left.den.checked_mul(right.den)?,
        )
    }

    pub fn div(self, other: Self) -> Option<Self> {
        self.mul(Self::new(other.den, other.num)?)
    }

    pub fn pow(self, exponent: i32) -> Option<Self> {
        let power = Self {
            num: self.num.checked_pow(exponent.unsigned_abs())?,
            den: self.den.checked_pow(exponent.unsigned_abs())?,
        };
        if exponent < 0 {
            Self::ONE.div(power)
        } else {
            Some(power)
        }
    }

    pub fn compare(self, other: Self) -> Option<Ordering> {
        Some(self.sub(other)?.num.cmp(&0))
    }

    /// The nearest decimal with at most `places` fraction digits, rounded once.
    pub fn to_decimal(self, places: u32, rounding: Rounding) -> Option<Decimal> {
        Decimal::new(self.num, 0).checked_div(Decimal::new(self.den, 0), places, rounding)
    }
}

impl TryFrom<Decimal> for Ratio {
    type Error = ();

    fn try_from(value: Decimal) -> Result<Self, ()> {
        let scale = 10i128.checked_pow(value.scale()).ok_or(())?;
        Self::new(value.mantissa(), scale).ok_or(())
    }
}
