//! The numeric casts of drawing, with why each is safe, so that call
//! sites need none. A float cast with `as` saturates at the bounds of its
//! target and turns NaN into 0. Counts and sizes turned into `f32` stay
//! far below 2^24, past which it no longer holds every integer.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]

/// A count or index as `f32`.
#[must_use]
#[inline]
pub const fn f32_from_usize(n: usize) -> f32 {
    n as f32
}

/// A size in pixels as `f32`.
#[must_use]
#[inline]
pub const fn f32_from_u32(n: u32) -> f32 {
    n as f32
}

/// A pixel position as `f32`.
#[must_use]
#[inline]
pub const fn f32_from_i32(n: i32) -> f32 {
    n as f32
}

/// A count or share of one as `f32`.
#[must_use]
#[inline]
pub const fn f32_from_u64(n: u64) -> f32 {
    n as f32
}

/// A weight or share as `f32`.
#[must_use]
#[inline]
pub const fn f32_from_f64_weight(value: f64) -> f32 {
    value as f32
}

/// A count or index as `f64`, exact below 2^53.
#[must_use]
#[inline]
pub const fn f64_from_usize(n: usize) -> f64 {
    n as f64
}

/// A window coordinate or scale from the platform as `f32`.
#[must_use]
#[inline]
pub const fn f32_from_f64(value: f64) -> f32 {
    value as f32
}

/// `value` cut toward zero to a count: 0 when negative or NaN.
#[must_use]
#[inline]
pub const fn usize_from_f32(value: f32) -> usize {
    value as usize
}

/// `value` cut toward zero to a count: 0 when negative or NaN.
#[must_use]
#[inline]
pub const fn usize_from_f64(value: f64) -> usize {
    value as usize
}

/// `value` cut toward zero to a pixel size: 0 when negative or NaN.
#[must_use]
#[inline]
pub const fn u32_from_f32(value: f32) -> u32 {
    value as u32
}

/// `value` cut toward zero to a pixel size: 0 when negative or NaN.
#[must_use]
#[inline]
pub const fn u32_from_f64(value: f64) -> u32 {
    value as u32
}

/// `value` cut toward zero to a pixel position.
#[must_use]
#[inline]
pub const fn i32_from_f32(value: f32) -> i32 {
    value as i32
}

/// `value` cut toward zero to a cell or pixel position.
#[must_use]
#[inline]
pub const fn i64_from_f32(value: f32) -> i64 {
    value as i64
}

/// `value` cut toward zero to a color channel: 0 below, 255 above.
#[must_use]
#[inline]
pub const fn u8_from_f32(value: f32) -> u8 {
    value as u8
}

/// An offset in cells or lines as `f32`.
#[must_use]
#[inline]
pub const fn f32_from_isize(n: isize) -> f32 {
    n as f32
}

/// A cell or pixel position as `f32`.
#[must_use]
#[inline]
pub const fn f32_from_i64(n: i64) -> f32 {
    n as f32
}

/// `value` cut toward zero to an offset in cells or lines.
#[must_use]
#[inline]
pub const fn isize_from_f32(value: f32) -> isize {
    value as isize
}

/// `value` cut toward zero to a small size: 0 when negative or NaN.
#[must_use]
#[inline]
pub const fn u16_from_f32(value: f32) -> u16 {
    value as u16
}

/// `value` as IEEE 754 binary16 bits, rounded to nearest even.
#[must_use]
pub fn f16_bits(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exponent = ((bits >> 23) & 0xff) as i32;
    let mantissa = bits & 0x7f_ffff;
    if exponent == 0xff {
        let nan = if mantissa == 0 { 0 } else { 0x200 };
        return sign | 0x7c00 | nan;
    }
    let half_exponent = exponent - 127 + 15;
    if half_exponent >= 0x1f {
        return sign | 0x7c00;
    }
    let (half, rest, halfway) = if half_exponent <= 0 {
        if half_exponent < -10 {
            return sign;
        }
        let full = mantissa | 0x80_0000;
        let shift = (14 - half_exponent) as u32;
        (full >> shift, full & ((1 << shift) - 1), 1 << (shift - 1))
    } else {
        (
            ((half_exponent as u32) << 10) | (mantissa >> 13),
            mantissa & 0x1fff,
            0x1000,
        )
    };
    let up = rest > halfway || (rest == halfway && half & 1 == 1);
    sign | (half + u32::from(up)) as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_are_exact_below_2_pow_24_in_f32_and_2_pow_53_in_f64() {
        let below = (1 << 24) - 1;
        assert_eq!(f32_from_usize(below), 16_777_215.0);
        assert_eq!(f32_from_u32(below as u32), 16_777_215.0);
        assert_eq!(f32_from_u64(below as u64), 16_777_215.0);
        assert_eq!(f32_from_usize((1 << 24) + 1), 16_777_216.0);
        assert_eq!(f64_from_usize((1 << 53) - 1), 9_007_199_254_740_991.0);
        assert_eq!(f64_from_usize((1 << 53) + 1), 9_007_199_254_740_992.0);
    }

    #[test]
    fn signed_positions_keep_their_sign() {
        assert_eq!(f32_from_i32(-1_234), -1_234.0);
        assert_eq!(f32_from_isize(-7), -7.0);
        assert_eq!(f32_from_i64(-(1 << 20)), -1_048_576.0);
        assert_eq!(f32_from_i32(i32::MIN), -2_147_483_648.0);
    }

    #[test]
    fn f64_to_f32_rounds_to_nearest_and_overflows_to_infinity() {
        assert_eq!(f32_from_f64(0.1), 0.1_f32);
        assert_eq!(f32_from_f64(-2.5), -2.5);
        assert_eq!(f32_from_f64(1e300), f32::INFINITY);
        assert_eq!(f32_from_f64_weight(-1e300), f32::NEG_INFINITY);
        assert!(f32_from_f64(f64::NAN).is_nan());
    }

    #[test]
    fn unsigned_cuts_toward_zero_and_saturate() {
        assert_eq!(usize_from_f32(2.99), 2);
        assert_eq!(usize_from_f32(-0.5), 0);
        assert_eq!(usize_from_f32(-1e9), 0);
        assert_eq!(usize_from_f32(f32::NAN), 0);
        assert_eq!(usize_from_f32(f32::INFINITY), usize::MAX);
        assert_eq!(usize_from_f64(1e3 - 0.001), 999);
        assert_eq!(usize_from_f64(-3.0), 0);
        assert_eq!(usize_from_f64(f64::NAN), 0);
        assert_eq!(usize_from_f64(1e300), usize::MAX);
        assert_eq!(u32_from_f32(640.7), 640);
        assert_eq!(u32_from_f32(-640.7), 0);
        assert_eq!(u32_from_f32(f32::NAN), 0);
        assert_eq!(u32_from_f32(1e10), u32::MAX);
        assert_eq!(u32_from_f64(480.9), 480);
        assert_eq!(u32_from_f64(-1.0), 0);
        assert_eq!(u32_from_f64(f64::NAN), 0);
        assert_eq!(u32_from_f64(1e10), u32::MAX);
        assert_eq!(u16_from_f32(65_535.9), u16::MAX);
        assert_eq!(u16_from_f32(70_000.0), u16::MAX);
        assert_eq!(u16_from_f32(12.5), 12);
        assert_eq!(u16_from_f32(-12.5), 0);
        assert_eq!(u16_from_f32(f32::NAN), 0);
    }

    #[test]
    fn signed_cuts_toward_zero_and_saturate() {
        assert_eq!(i32_from_f32(-2.99), -2);
        assert_eq!(i32_from_f32(2.99), 2);
        assert_eq!(i32_from_f32(f32::NAN), 0);
        assert_eq!(i32_from_f32(1e10), i32::MAX);
        assert_eq!(i32_from_f32(-1e10), i32::MIN);
        assert_eq!(i64_from_f32(-7.5), -7);
        assert_eq!(i64_from_f32(f32::NAN), 0);
        assert_eq!(i64_from_f32(f32::INFINITY), i64::MAX);
        assert_eq!(i64_from_f32(f32::NEG_INFINITY), i64::MIN);
        assert_eq!(isize_from_f32(-3.9), -3);
        assert_eq!(isize_from_f32(f32::NAN), 0);
        assert_eq!(isize_from_f32(-1e30), isize::MIN);
    }

    #[test]
    fn color_channels_clamp_to_0_and_255() {
        assert_eq!(u8_from_f32(127.9), 127);
        assert_eq!(u8_from_f32(255.0), 255);
        assert_eq!(u8_from_f32(255.9), 255);
        assert_eq!(u8_from_f32(300.0), 255);
        assert_eq!(u8_from_f32(-0.1), 0);
        assert_eq!(u8_from_f32(-300.0), 0);
        assert_eq!(u8_from_f32(f32::NAN), 0);
    }
}
