//! The f32 numeric functions of `trame::math` (INTERFACE.md 7).

mod fma;
pub use fma::mul_add;

mod slice;
pub use slice::*;

mod wide;
pub use wide::*;

/// `e^x`, defined by this code on every backend: there is no backend-specific version, so every
/// backend returns the same bits. It is `math::f64::exp` of the widened argument rounded once to
/// f32, so the error is under 1 ulp over the whole f32 range (see the `wide` module comment).
/// Overflow gives `+inf` (from about 88.73 up), underflow gives a subnormal or `0.0` (to `0.0`
/// below about -103.97), `exp(-0.0)` is `1.0`, and `exp(NaN)` is NaN.
#[inline]
pub fn exp(x: f32) -> f32 {
    super::f64::exp(f64::from(x)) as f32
}

/// The larger of `a` and `b`, as `math::f64::max`: a NaN argument yields the other, and equal zeros
/// give the one with its sign bit clear. Bit-exact on every platform.
#[inline]
pub fn max(a: f32, b: f32) -> f32 {
    if a.is_nan() {
        return b;
    }
    if b.is_nan() {
        return a;
    }
    if a > b {
        a
    } else if b > a {
        b
    } else if b.is_sign_negative() {
        a
    } else {
        b
    }
}

/// The smaller of `a` and `b`, as `math::f64::min`: a NaN argument yields the other, and equal zeros
/// give the one with its sign bit set. Bit-exact on every platform.
#[inline]
pub fn min(a: f32, b: f32) -> f32 {
    if a.is_nan() {
        return b;
    }
    if b.is_nan() {
        return a;
    }
    if a < b {
        a
    } else if b < a {
        b
    } else if a.is_sign_negative() {
        a
    } else {
        b
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod fma_tests;
