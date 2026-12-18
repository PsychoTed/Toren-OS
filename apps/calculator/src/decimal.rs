// SPDX-License-Identifier: MIT OR Apache-2.0
//! Decimal numbers for the calculator: an integer and a count of decimal
//! places, so 0.1 + 0.2 is 0.3 and not 0.30000000000000004.
//!
//! A result keeps at most [`DIGITS`] significant digits, rounded half
//! away from zero as on a desk calculator; a result with more digits
//! before the point than that is an overflow.

use core::cmp::Ordering;
use core::fmt;

/// Significant digits a number keeps (what the display shows).
pub const DIGITS: u32 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    DivideByZero,
    Overflow,
}

/// `mantissa / 10^scale`, always normalised: no trailing zeros after the
/// point, at most [`DIGITS`] significant digits, zero has scale 0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Decimal {
    mantissa: i128,
    scale: u32,
}

const fn pow10(n: u32) -> i128 {
    10i128.pow(n)
}

fn digits(mut n: i128) -> u32 {
    let mut count = 1;
    while n.unsigned_abs() >= 10 {
        n /= 10;
        count += 1;
    }
    count
}

/// `n / 10^places`, rounded half away from zero.
fn round_off(n: i128, places: u32) -> i128 {
    if places == 0 {
        return n;
    }
    if places > 38 {
        return 0;
    }
    let divisor = pow10(places);
    let (quotient, remainder) = (n / divisor, n % divisor);
    if remainder.unsigned_abs() * 2 >= divisor.unsigned_abs() {
        quotient + n.signum()
    } else {
        quotient
    }
}

impl Decimal {
    pub const ZERO: Self = Self {
        mantissa: 0,
        scale: 0,
    };

    /// Normalise a raw value: round to [`DIGITS`] significant digits, then
    /// drop trailing zeros.
    fn new(mut mantissa: i128, mut scale: u32) -> Result<Self, Fault> {
        let excess = digits(mantissa).saturating_sub(DIGITS);
        if excess > 0 {
            if excess > scale {
                return Err(Fault::Overflow);
            }
            mantissa = round_off(mantissa, excess);
            scale -= excess;
            // Rounding 9.99… up can add a digit.
            if digits(mantissa) > DIGITS {
                if scale == 0 {
                    return Err(Fault::Overflow);
                }
                mantissa = round_off(mantissa, 1);
                scale -= 1;
            }
        }
        while scale > 0 && mantissa % 10 == 0 {
            mantissa /= 10;
            scale -= 1;
        }
        if mantissa == 0 {
            scale = 0;
        }
        Ok(Self { mantissa, scale })
    }

    /// Both mantissas at the larger scale.
    fn aligned(self, other: Self) -> (i128, i128, u32) {
        let scale = self.scale.max(other.scale);
        (
            self.mantissa * pow10(scale - self.scale),
            other.mantissa * pow10(scale - other.scale),
            scale,
        )
    }

    pub fn add(self, other: Self) -> Result<Self, Fault> {
        let (a, b, scale) = self.aligned(other);
        Self::new(a + b, scale)
    }

    pub fn sub(self, other: Self) -> Result<Self, Fault> {
        self.add(other.neg())
    }

    pub fn mul(self, other: Self) -> Result<Self, Fault> {
        // At most 16 + 16 digits: far inside i128.
        Self::new(self.mantissa * other.mantissa, self.scale + other.scale)
    }

    /// Long division, one digit at a time, to one digit past what is kept
    /// (so [`Self::new`] rounds it).
    pub fn div(self, other: Self) -> Result<Self, Fault> {
        if other.mantissa == 0 {
            return Err(Fault::DivideByZero);
        }
        let (a, b, _) = self.aligned(other);
        let negative = (a < 0) != (b < 0);
        let (a, b) = (a.unsigned_abs(), b.unsigned_abs());
        let mut quotient = a / b;
        let mut remainder = a % b;
        let mut scale = 0;
        // A quotient that already has too many digits is an overflow in
        // `new`; otherwise add fraction digits until the precision is met.
        while remainder != 0 && quotient < 10u128.pow(DIGITS + 1) && scale < 38 {
            remainder *= 10;
            quotient = quotient * 10 + remainder / b;
            remainder %= b;
            scale += 1;
        }
        let quotient = i128::try_from(quotient).map_err(|_| Fault::Overflow)?;
        Self::new(if negative { -quotient } else { quotient }, scale)
    }

    pub fn neg(self) -> Self {
        Self {
            mantissa: -self.mantissa,
            scale: self.scale,
        }
    }

    /// Parse what the user typed: optional `-`, digits, optional `.` and
    /// digits (a trailing `.` is allowed while typing).
    pub fn parse(text: &str) -> Option<Self> {
        let (negative, text) = match text.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
        if whole.is_empty()
            || !whole
                .bytes()
                .chain(fraction.bytes())
                .all(|b| b.is_ascii_digit())
            || whole.len() + fraction.len() > 38
        {
            return None;
        }
        let mut mantissa = 0i128;
        for b in whole.bytes().chain(fraction.bytes()) {
            mantissa = mantissa * 10 + i128::from(b - b'0');
        }
        let value = Self::new(mantissa, fraction.len() as u32).ok()?;
        Some(if negative { value.neg() } else { value })
    }
}

impl PartialOrd for Decimal {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Decimal {
    fn cmp(&self, other: &Self) -> Ordering {
        let (a, b, _) = self.aligned(*other);
        a.cmp(&b)
    }
}

/// Rust's format: `-` and `.`; the view localises the separator.
impl fmt::Display for Decimal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.mantissa < 0 {
            f.write_str("-")?;
        }
        let magnitude = self.mantissa.unsigned_abs();
        if self.scale == 0 {
            return write!(f, "{magnitude}");
        }
        let divisor = 10u128.pow(self.scale);
        write!(
            f,
            "{}.{:0width$}",
            magnitude / divisor,
            magnitude % divisor,
            width = self.scale as usize
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    fn d(text: &str) -> Decimal {
        Decimal::parse(text).unwrap()
    }

    #[test]
    fn exact_decimal_sums() {
        assert_eq!(d("0.1").add(d("0.2")).unwrap(), d("0.3"));
        assert_eq!(d("0.1").add(d("0.2")).unwrap().to_string(), "0.3");
        assert_eq!(d("1.10").to_string(), "1.1");
        assert_eq!(d("5").sub(d("7.5")).unwrap().to_string(), "-2.5");
        assert_eq!(d("-0").to_string(), "0");
    }

    #[test]
    fn products_and_quotients() {
        assert_eq!(d("1.5").mul(d("-4")).unwrap().to_string(), "-6");
        assert_eq!(d("7").div(d("2")).unwrap().to_string(), "3.5");
        assert_eq!(
            d("1").div(d("3")).unwrap().to_string(),
            "0.3333333333333333"
        );
        assert_eq!(
            d("2").div(d("3")).unwrap().to_string(),
            "0.6666666666666667"
        );
        assert_eq!(d("-10").div(d("4")).unwrap().to_string(), "-2.5");
        assert_eq!(d("0.001").div(d("0.1")).unwrap().to_string(), "0.01");
        assert_eq!(d("1").div(d("0")), Err(Fault::DivideByZero));
    }

    #[test]
    fn sixteen_significant_digits_then_overflow() {
        let max = d("9999999999999999");
        assert_eq!(max.to_string(), "9999999999999999");
        assert_eq!(max.add(d("1")), Err(Fault::Overflow));
        assert_eq!(max.mul(max), Err(Fault::Overflow));
        // Rounding that carries into a new digit.
        assert_eq!(d("999999999999999.95").to_string(), "1000000000000000");
        assert_eq!(d("0.1234567890123456789").to_string(), "0.1234567890123457");
        assert_eq!(
            d("1").div(d("9999999999999999")).unwrap().to_string(),
            "0.0000000000000001"
        );
    }

    #[test]
    fn parse_rejects_what_was_not_typed() {
        assert_eq!(Decimal::parse("12."), Some(d("12")));
        for bad in ["", ".5", "1.2.3", "1e5", "--1", "+1"] {
            assert_eq!(Decimal::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn ordering_ignores_scale() {
        assert!(d("0.5") < d("1"));
        assert!(d("-2.25") < d("-2.2"));
    }
}
