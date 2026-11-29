//! Public SIMD slice functions on f32: the lane backend this build has, else the scalar function.
//!
//! Dispatch: under `lanes-avx512` with a CPU that has AVX-512 F, BW, DQ, VL, the AVX-512 lane
//! function; under `lanes-avx2` with AVX2 and FMA, the AVX2 lane function; otherwise the scalar
//! function, element by element. `sum_slice` and `dot_slice` use the same 4-lane canonical order on
//! every backend, so all builds produce identical bits. The lane functions are safe: each checks
//! the CPU's features itself, once, and falls back to the scalar function.

#[cfg(feature = "lanes-avx2")]
use crate::math::lanes::avx2;
#[cfg(feature = "lanes-avx512")]
use crate::math::lanes::avx512;

/// Asserts the slices have the same length, with a message that says which call failed.
macro_rules! same_len {
    ($xs:expr, $($rest:expr),+ $(,)?) => {{
        let n = $xs.len();
        $(assert_eq!($rest.len(), n, "trame: lanes: input and output lengths differ");)+
        n
    }};
}

/// `out[i] = exp(xs[i])`, bit-identical to `trame::math::f32::exp`.
pub fn exp_slice(xs: &[f32], out: &mut [f32]) {
    assert_eq!(xs.len(), out.len(), "trame: lanes: input and output lengths differ");
    #[cfg(feature = "lanes-avx2")]
    if avx2::has_avx2_fma() {
        return avx2::exp_f32_slice(xs, out);
    }
    for (o, &x) in out.iter_mut().zip(xs) {
        *o = super::exp(x);
    }
}

/// `out[i] = ln(xs[i])`, bit-identical to `trame::math::f32::ln`.
pub fn ln_slice(xs: &[f32], out: &mut [f32]) {
    assert_eq!(xs.len(), out.len(), "trame: lanes: input and output lengths differ");
    #[cfg(feature = "lanes-avx2")]
    if avx2::has_avx2_fma() {
        return avx2::ln_f32_slice(xs, out);
    }
    for (o, &x) in out.iter_mut().zip(xs) {
        *o = super::ln(x);
    }
}

/// `out[i] = tanh(xs[i])`, bit-identical to `trame::math::f32::tanh`.
pub fn tanh_slice(xs: &[f32], out: &mut [f32]) {
    assert_eq!(xs.len(), out.len(), "trame: lanes: input and output lengths differ");
    #[cfg(feature = "lanes-avx2")]
    if avx2::has_avx2_fma() {
        return avx2::tanh_f32_slice(xs, out);
    }
    for (o, &x) in out.iter_mut().zip(xs) {
        *o = super::tanh(x);
    }
}

/// `out[i] = sin(xs[i])`, bit-identical to `trame::math::f32::sin`.
pub fn sin_slice(xs: &[f32], out: &mut [f32]) {
    assert_eq!(xs.len(), out.len(), "trame: lanes: input and output lengths differ");
    #[cfg(feature = "lanes-avx2")]
    if avx2::has_avx2_fma() {
        return avx2::sin_f32_slice(xs, out);
    }
    for (o, &x) in out.iter_mut().zip(xs) {
        *o = super::sin(x);
    }
}

/// `out[i] = cos(xs[i])`, bit-identical to `trame::math::f32::cos`.
pub fn cos_slice(xs: &[f32], out: &mut [f32]) {
    assert_eq!(xs.len(), out.len(), "trame: lanes: input and output lengths differ");
    #[cfg(feature = "lanes-avx2")]
    if avx2::has_avx2_fma() {
        return avx2::cos_f32_slice(xs, out);
    }
    for (o, &x) in out.iter_mut().zip(xs) {
        *o = super::cos(x);
    }
}

/// `out[i] = sqrt(xs[i])`, bit-identical to `trame::math::f32::sqrt`.
pub fn sqrt_slice(xs: &[f32], out: &mut [f32]) {
    same_len!(xs, out);
    #[cfg(feature = "lanes-avx512")]
    if avx512::has_avx512() {
        return avx512::sqrt_f32_slice(xs, out);
    }
    #[cfg(feature = "lanes-avx2")]
    if avx2::has_avx2_fma() {
        return avx2::sqrt_f32_slice(xs, out);
    }
    for (o, &x) in out.iter_mut().zip(xs) {
        *o = super::sqrt(x);
    }
}

/// `out[i] = floor(xs[i])`, bit-identical to `trame::math::f32::floor`.
pub fn floor_slice(xs: &[f32], out: &mut [f32]) {
    same_len!(xs, out);
    #[cfg(feature = "lanes-avx512")]
    if avx512::has_avx512() {
        return avx512::floor_f32_slice(xs, out);
    }
    #[cfg(feature = "lanes-avx2")]
    if avx2::has_avx2_fma() {
        return avx2::floor_f32_slice(xs, out);
    }
    for (o, &x) in out.iter_mut().zip(xs) {
        *o = super::floor(x);
    }
}

/// `out[i] = ceil(xs[i])`, bit-identical to `trame::math::f32::ceil`.
pub fn ceil_slice(xs: &[f32], out: &mut [f32]) {
    same_len!(xs, out);
    #[cfg(feature = "lanes-avx512")]
    if avx512::has_avx512() {
        return avx512::ceil_f32_slice(xs, out);
    }
    #[cfg(feature = "lanes-avx2")]
    if avx2::has_avx2_fma() {
        return avx2::ceil_f32_slice(xs, out);
    }
    for (o, &x) in out.iter_mut().zip(xs) {
        *o = super::ceil(x);
    }
}

/// `out[i] = trunc(xs[i])`, bit-identical to `trame::math::f32::trunc`.
pub fn trunc_slice(xs: &[f32], out: &mut [f32]) {
    same_len!(xs, out);
    #[cfg(feature = "lanes-avx512")]
    if avx512::has_avx512() {
        return avx512::trunc_f32_slice(xs, out);
    }
    #[cfg(feature = "lanes-avx2")]
    if avx2::has_avx2_fma() {
        return avx2::trunc_f32_slice(xs, out);
    }
    for (o, &x) in out.iter_mut().zip(xs) {
        *o = super::trunc(x);
    }
}

/// `out[i] = round_ties_even(xs[i])`, bit-identical to `trame::math::f32::round_ties_even`.
pub fn round_ties_even_slice(xs: &[f32], out: &mut [f32]) {
    same_len!(xs, out);
    #[cfg(feature = "lanes-avx512")]
    if avx512::has_avx512() {
        return avx512::round_ties_even_f32_slice(xs, out);
    }
    #[cfg(feature = "lanes-avx2")]
    if avx2::has_avx2_fma() {
        return avx2::round_ties_even_f32_slice(xs, out);
    }
    for (o, &x) in out.iter_mut().zip(xs) {
        *o = super::round_ties_even(x);
    }
}

/// `out[i] = max(xs[i], ys[i])`, bit-identical to `trame::math::f32::max`.
pub fn max_slice(xs: &[f32], ys: &[f32], out: &mut [f32]) {
    same_len!(xs, ys, out);
    #[cfg(feature = "lanes-avx512")]
    if avx512::has_avx512() {
        return avx512::max_f32_slice(xs, ys, out);
    }
    #[cfg(feature = "lanes-avx2")]
    if avx2::has_avx2_fma() {
        return avx2::max_f32_slice(xs, ys, out);
    }
    for ((o, &x), &y) in out.iter_mut().zip(xs).zip(ys) {
        *o = super::max(x, y);
    }
}

/// `out[i] = min(xs[i], ys[i])`, bit-identical to `trame::math::f32::min`.
pub fn min_slice(xs: &[f32], ys: &[f32], out: &mut [f32]) {
    same_len!(xs, ys, out);
    #[cfg(feature = "lanes-avx512")]
    if avx512::has_avx512() {
        return avx512::min_f32_slice(xs, ys, out);
    }
    #[cfg(feature = "lanes-avx2")]
    if avx2::has_avx2_fma() {
        return avx2::min_f32_slice(xs, ys, out);
    }
    for ((o, &x), &y) in out.iter_mut().zip(xs).zip(ys) {
        *o = super::min(x, y);
    }
}

/// `out[i] = a[i] * b[i] + c[i]` with one rounding, bit-identical to `trame::math::f32::mul_add`.
pub fn mul_add_slice(a: &[f32], b: &[f32], c: &[f32], out: &mut [f32]) {
    same_len!(a, b, c, out);
    #[cfg(feature = "lanes-avx512")]
    if avx512::has_avx512() {
        return avx512::mul_add_f32_slice(a, b, c, out);
    }
    #[cfg(feature = "lanes-avx2")]
    if avx2::has_avx2_fma() {
        return avx2::mul_add_f32_slice(a, b, c, out);
    }
    for (((o, &x), &y), &z) in out.iter_mut().zip(a).zip(b).zip(c) {
        *o = super::mul_add(x, y, z);
    }
}

/// `sum(xs)`, in the canonical 4-lane order on every backend, so all builds produce identical bits.
pub fn sum_slice(xs: &[f32]) -> f32 {
    #[cfg(feature = "lanes-avx512")]
    if avx512::has_avx512() {
        // SAFETY: M2: the value is device-independent (the canonical order is the same on
        // every backend, so the result bits are the scalar loop's); the reduction reads only.
        unsafe {
            return avx512::sum_f32_slice(xs);
        }
    }
    #[cfg(feature = "lanes-avx2")]
    if avx2::has_avx2_fma() {
        // SAFETY: M2: the value is device-independent (the canonical order is the same on
        // every backend, so the result bits are the scalar loop's); the reduction reads only.
        unsafe {
            return avx2::sum_f32_slice(xs);
        }
    }
    // The scalar fallback is the same canonical order: eight lanes, tail in element order.
    let mut acc = [0.0_f32; 8];
    for (i, &x) in xs.iter().enumerate() {
        acc[i % 8] += x;
    }
    ((acc[0] + acc[1]) + (acc[2] + acc[3])) + ((acc[4] + acc[5]) + (acc[6] + acc[7]))
}

/// `sum(a[i] * b[i])`, in the same canonical 4-lane order, no fma: one multiply and one add per
/// element, as the scalar's `acc[j] += a[i] * b[i]` rounds them.
pub fn dot_slice(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len(), "trame: lanes: input lengths differ");
    #[cfg(feature = "lanes-avx512")]
    if avx512::has_avx512() {
        // SAFETY: M2: the value is device-independent (the canonical order is the same on
        // every backend, so the result bits are the scalar loop's); the reduction reads only.
        unsafe {
            return avx512::dot_f32_slice(a, b);
        }
    }
    #[cfg(feature = "lanes-avx2")]
    if avx2::has_avx2_fma() {
        // SAFETY: M2: the value is device-independent (the canonical order is the same on
        // every backend, so the result bits are the scalar loop's); the reduction reads only.
        unsafe {
            return avx2::dot_f32_slice(a, b);
        }
    }
    let mut acc = [0.0_f32; 8];
    for (i, (&x, &y)) in a.iter().zip(b).enumerate() {
        acc[i % 8] += x * y;
    }
    ((acc[0] + acc[1]) + (acc[2] + acc[3])) + ((acc[4] + acc[5]) + (acc[6] + acc[7]))
}
