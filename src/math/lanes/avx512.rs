#![allow(unsafe_op_in_unsafe_fn)] // each unsafe fn body is one target-feature region; its preconditions are on the fn

//! AVX-512 lane versions of the exact `trame::math::f64` functions: sqrt, floor, ceil, trunc,
//! round_ties_even, max, min, mul_add. Eight f64 lanes per vector. Written for x86-64-v4 (F, BW, DQ, VL),
//! the feature set `lanes-avx512` names. NOT RUN: the development CPU (AMD Ryzen 5 PRO 4650U, Zen 2) has no
//! AVX-512, so this file is compiled (`--features <backend>,lanes-avx512`) and never executed. The exp/ln/trig
//! lanes are not written for AVX-512.
//!
//! The exactness argument is the one in `avx2.rs`: each function is the scalar's operations per lane,
//! and a select (`mask_blend`) is a scalar `if`. No `fmadd` except in `mul_add`.
//!
//! Preconditions. Every `unsafe fn` needs AVX-512 F, BW, DQ and VL, and the OS saving the ZMM state.
//! The safe slice functions check it with `has_avx512()`.

use crate::math::f32 as s32;
use crate::math::f64 as s;
use core::arch::x86_64::*;
use core::sync::atomic::{AtomicU8, Ordering};

/// Whether the CPU and OS run AVX-512 F, BW, DQ and VL. Probed once and cached.
pub fn has_avx512() -> bool {
    static STATE: AtomicU8 = AtomicU8::new(0); // 0 unknown, 1 yes, 2 no
    match STATE.load(Ordering::Relaxed) {
        1 => true,
        2 => false,
        _ => {
            let ok = probe();
            STATE.store(if ok { 1 } else { 2 }, Ordering::Relaxed);
            ok
        }
    }
}

fn probe() -> bool {
    // SAFETY: cpuid exists on every x86-64 CPU; leaf 7 is read only if leaf 0 reports it.
    unsafe {
        if __cpuid(0).eax < 7 {
            return false;
        }
        let l1 = __cpuid(1);
        let l7 = __cpuid_count(7, 0);
        let osxsave = l1.ecx & (1 << 27) != 0;
        let f = l7.ebx & (1 << 16) != 0;
        let dq = l7.ebx & (1 << 17) != 0;
        let bw = l7.ebx & (1 << 30) != 0;
        let vl = l7.ebx & (1 << 31) != 0;
        if !(osxsave && f && dq && bw && vl) {
            return false;
        }
        // SAFETY: OSXSAVE is set, so xgetbv is legal.
        (xgetbv0() & 0xe6) == 0xe6 // XMM, YMM, opmask, ZMM_Hi256, Hi16_ZMM state
    }
}

#[target_feature(enable = "xsave")]
unsafe fn xgetbv0() -> u64 {
    // SAFETY: the caller checked OSXSAVE.
    unsafe { _xgetbv(0) }
}

/// `m ? t : f` per lane (a mask bit set takes `t`).
#[target_feature(enable = "avx512f")]
#[inline]
unsafe fn sel(m: __mmask8, t: __m512d, f: __m512d) -> __m512d {
    _mm512_mask_blend_pd(m, f, t)
}

#[target_feature(enable = "avx512f")]
#[inline]
unsafe fn canon(r: __m512d) -> __m512d {
    let is_nan = _mm512_cmp_pd_mask::<_CMP_UNORD_Q>(r, r);
    sel(is_nan, _mm512_set1_pd(f64::NAN), r)
}

/// `sqrt` (sqrt.rs): `vsqrtpd` is correctly rounded; negatives get the scalar's `f64::NAN`.
///
/// # Safety
/// The CPU has AVX-512 F, BW, DQ, VL.
#[target_feature(enable = "avx512f,avx512dq,avx512bw,avx512vl")]
#[inline]
pub unsafe fn sqrt_f64x8(x: __m512d) -> __m512d {
    let r = _mm512_sqrt_pd(x);
    let neg = _mm512_cmp_pd_mask::<_CMP_LT_OQ>(x, _mm512_setzero_pd());
    sel(neg, _mm512_set1_pd(f64::NAN), r)
}

/// `floor` (floor.rs). `roundscale` with scale 0 is the round-to-integer of the immediate's mode.
///
/// # Safety
/// The CPU has AVX-512 F, BW, DQ, VL.
#[target_feature(enable = "avx512f,avx512dq,avx512bw,avx512vl")]
#[inline]
pub unsafe fn floor_f64x8(x: __m512d) -> __m512d {
    _mm512_roundscale_pd::<{ _MM_FROUND_TO_NEG_INF | _MM_FROUND_NO_EXC }>(x)
}

/// `ceil` (floor.rs).
///
/// # Safety
/// The CPU has AVX-512 F, BW, DQ, VL.
#[target_feature(enable = "avx512f,avx512dq,avx512bw,avx512vl")]
#[inline]
pub unsafe fn ceil_f64x8(x: __m512d) -> __m512d {
    _mm512_roundscale_pd::<{ _MM_FROUND_TO_POS_INF | _MM_FROUND_NO_EXC }>(x)
}

/// `trunc` (floor.rs).
///
/// # Safety
/// The CPU has AVX-512 F, BW, DQ, VL.
#[target_feature(enable = "avx512f,avx512dq,avx512bw,avx512vl")]
#[inline]
pub unsafe fn trunc_f64x8(x: __m512d) -> __m512d {
    _mm512_roundscale_pd::<{ _MM_FROUND_TO_ZERO | _MM_FROUND_NO_EXC }>(x)
}

/// `round_ties_even` (floor.rs).
///
/// # Safety
/// The CPU has AVX-512 F, BW, DQ, VL.
#[target_feature(enable = "avx512f,avx512dq,avx512bw,avx512vl")]
#[inline]
pub unsafe fn round_ties_even_f64x8(x: __m512d) -> __m512d {
    _mm512_roundscale_pd::<{ _MM_FROUND_TO_NEAREST_INT | _MM_FROUND_NO_EXC }>(x)
}

/// `max` (minmax.rs), lane by lane; the scalar's NaN rule and zero-sign rule as selects.
///
/// # Safety
/// The CPU has AVX-512 F, BW, DQ, VL.
#[target_feature(enable = "avx512f,avx512dq,avx512bw,avx512vl")]
#[inline]
pub unsafe fn max_f64x8(a: __m512d, b: __m512d) -> __m512d {
    let a_nan = _mm512_cmp_pd_mask::<_CMP_UNORD_Q>(a, a);
    let b_nan = _mm512_cmp_pd_mask::<_CMP_UNORD_Q>(b, b);
    let gt = _mm512_cmp_pd_mask::<_CMP_GT_OQ>(a, b);
    let lt = _mm512_cmp_pd_mask::<_CMP_GT_OQ>(b, a);
    let b_neg = _mm512_movepi64_mask(_mm512_castpd_si512(b));
    let eq = sel(b_neg, a, b);
    let main = sel(gt, a, sel(lt, b, eq));
    let t = sel(b_nan, a, main);
    sel(a_nan, b, t)
}

/// `min` (minmax.rs), lane by lane.
///
/// # Safety
/// The CPU has AVX-512 F, BW, DQ, VL.
#[target_feature(enable = "avx512f,avx512dq,avx512bw,avx512vl")]
#[inline]
pub unsafe fn min_f64x8(a: __m512d, b: __m512d) -> __m512d {
    let a_nan = _mm512_cmp_pd_mask::<_CMP_UNORD_Q>(a, a);
    let b_nan = _mm512_cmp_pd_mask::<_CMP_UNORD_Q>(b, b);
    let lt = _mm512_cmp_pd_mask::<_CMP_LT_OQ>(a, b);
    let gt = _mm512_cmp_pd_mask::<_CMP_LT_OQ>(b, a);
    let a_neg = _mm512_movepi64_mask(_mm512_castpd_si512(a));
    let eq = sel(a_neg, a, b);
    let main = sel(lt, a, sel(gt, b, eq));
    let t = sel(b_nan, a, main);
    sel(a_nan, b, t)
}

/// `mul_add` (fma.rs): `vfmadd` rounds once; NaN results are `f64::NAN`.
///
/// # Safety
/// The CPU has AVX-512 F, BW, DQ, VL.
#[target_feature(enable = "avx512f,avx512dq,avx512bw,avx512vl")]
#[inline]
pub unsafe fn mul_add_f64x8(a: __m512d, b: __m512d, c: __m512d) -> __m512d {
    canon(_mm512_fmadd_pd(a, b, c))
}

macro_rules! slice8 {
    ($name:ident, $imp:ident, $sc:path, $vec:ident, $($arg:ident),+) => {
        /// Lane version over slices; same lengths asserted; the tail is the scalar function.
        pub fn $name($($arg: &[f64]),+, out: &mut [f64]) {
            $(assert_eq!($arg.len(), out.len(), "trame: lanes: lengths differ");)+
            if has_avx512() {
                // SAFETY: has_avx512() is true.
                unsafe { $imp($($arg),+, out) }
            } else {
                let n = out.len();
                for i in 0..n {
                    out[i] = $sc($($arg[i]),+);
                }
            }
        }

        #[target_feature(enable = "avx512f,avx512dq,avx512bw,avx512vl")]
        unsafe fn $imp($($arg: &[f64]),+, out: &mut [f64]) {
            // SAFETY: M2: the value is device-independent (the lane output equals the scalar's bit
            // for bit, which the tests pin). Every load and store stays within the slices: the loop
            // conditions keep i (and i + 8) below n.
            unsafe {
                let n = out.len();
                let mut i = 0;
                // Two vectors per iteration: the latency of `$vec` (a sqrt, a fused add) is then
                // overlapped with the independent work of the second vector.
                while i + 16 <= n {
                    let a = $vec($(_mm512_loadu_pd($arg.as_ptr().add(i))),+);
                    let b = $vec($(_mm512_loadu_pd($arg.as_ptr().add(i + 8))),+);
                    _mm512_storeu_pd(out.as_mut_ptr().add(i), a);
                    _mm512_storeu_pd(out.as_mut_ptr().add(i + 8), b);
                    i += 16;
                }
                while i + 8 <= n {
                    let v = $vec($(_mm512_loadu_pd($arg.as_ptr().add(i))),+);
                    _mm512_storeu_pd(out.as_mut_ptr().add(i), v);
                    i += 8;
                }
                while i < n {
                    out[i] = $sc($($arg[i]),+);
                    i += 1;
                }
            }
        }
    };
}

slice8!(sqrt_slice, sqrt_slice_imp, s::sqrt, sqrt_f64x8, x);
slice8!(floor_slice, floor_slice_imp, s::floor, floor_f64x8, x);
slice8!(ceil_slice, ceil_slice_imp, s::ceil, ceil_f64x8, x);
slice8!(trunc_slice, trunc_slice_imp, s::trunc, trunc_f64x8, x);
slice8!(round_ties_even_slice, round_ties_even_slice_imp, s::round_ties_even, round_ties_even_f64x8, x);
slice8!(max_slice, max_slice_imp, s::max, max_f64x8, a, b);
slice8!(min_slice, min_slice_imp, s::min, min_f64x8, a, b);
slice8!(mul_add_slice, mul_add_slice_imp, s::mul_add, mul_add_f64x8, a, b, c);

// ---------------------------------------------------------------------------------------------
// Native sixteen-wide f32x16 exact ops and slices, and the canonical reductions. The scalar f32
// functions mirrored here are `trame::math::f32`'s (src/math/f32/). The reductions keep the EXACT
// 4-lane f64 / 8-lane f32 canonical order of the scalar fallback and of AVX2
// (src/math/lanes/avx2.rs), so the bits are the same on every backend: a 16-wide AVX-512 vector is
// two 4-wide (f64) or two 8-wide (f32) halves added into the accumulator left to right.

/// `m ? t : f` per lane, for a float mask (a lane is true when its sign bit is set; compares give
/// all ones).
///
/// # Safety
/// M2: the value is device-independent (the lane output equals the scalar's bit for bit, which the
/// tests pin). The CPU has AVX-512 F, BW, DQ, VL.
#[target_feature(enable = "avx512f,avx512dq,avx512bw,avx512vl")]
#[inline]
unsafe fn sel16(m: __mmask16, t: __m512, f: __m512) -> __m512 {
    _mm512_mask_blend_ps(m, f, t)
}

/// The NaN the scalar f32 functions return, `f32::NAN` (positive quiet). NaN lanes take it.
///
/// # Safety
/// M2: the value is device-independent. The CPU has AVX-512 F, BW, DQ, VL.
#[target_feature(enable = "avx512f,avx512dq,avx512bw,avx512vl")]
#[inline]
pub unsafe fn canon_f32x16(r: __m512) -> __m512 {
    let is_nan = _mm512_cmp_ps_mask::<_CMP_UNORD_Q>(r, r);
    sel16(is_nan, _mm512_set1_ps(f32::NAN), r)
}

/// `sqrt` (src/math/f32/wide.rs: `math::f64::sqrt` of the widened argument, rounded to f32):
/// `vsqrtps` is correctly rounded, so it equals the scalar on every input except negatives, which
/// get the scalar's `f32::NAN` by a select.
///
/// # Safety
/// M2: the value is device-independent. The CPU has AVX-512 F, BW, DQ, VL.
#[target_feature(enable = "avx512f,avx512dq,avx512bw,avx512vl")]
#[inline]
pub unsafe fn sqrt_f32x16(x: __m512) -> __m512 {
    let r = _mm512_sqrt_ps(x);
    let neg = _mm512_cmp_ps_mask::<_CMP_LT_OQ>(x, _mm512_setzero_ps());
    sel16(neg, _mm512_set1_ps(f32::NAN), r)
}

/// `floor` (wide.rs): toward -inf.
///
/// # Safety
/// M2: the value is device-independent. The CPU has AVX-512 F, BW, DQ, VL.
#[target_feature(enable = "avx512f,avx512dq,avx512bw,avx512vl")]
#[inline]
pub unsafe fn floor_f32x16(x: __m512) -> __m512 {
    _mm512_roundscale_ps::<{ _MM_FROUND_TO_NEG_INF | _MM_FROUND_NO_EXC }>(x)
}

/// `ceil` (wide.rs): toward +inf.
///
/// # Safety
/// M2: the value is device-independent. The CPU has AVX-512 F, BW, DQ, VL.
#[target_feature(enable = "avx512f,avx512dq,avx512bw,avx512vl")]
#[inline]
pub unsafe fn ceil_f32x16(x: __m512) -> __m512 {
    _mm512_roundscale_ps::<{ _MM_FROUND_TO_POS_INF | _MM_FROUND_NO_EXC }>(x)
}

/// `trunc` (wide.rs): toward zero.
///
/// # Safety
/// M2: the value is device-independent. The CPU has AVX-512 F, BW, DQ, VL.
#[target_feature(enable = "avx512f,avx512dq,avx512bw,avx512vl")]
#[inline]
pub unsafe fn trunc_f32x16(x: __m512) -> __m512 {
    _mm512_roundscale_ps::<{ _MM_FROUND_TO_ZERO | _MM_FROUND_NO_EXC }>(x)
}

/// `round_ties_even` (wide.rs): nearest, ties to even.
///
/// # Safety
/// M2: the value is device-independent. The CPU has AVX-512 F, BW, DQ, VL.
#[target_feature(enable = "avx512f,avx512dq,avx512bw,avx512vl")]
#[inline]
pub unsafe fn round_ties_even_f32x16(x: __m512) -> __m512 {
    _mm512_roundscale_ps::<{ _MM_FROUND_TO_NEAREST_INT | _MM_FROUND_NO_EXC }>(x)
}

/// `max` (src/math/f32/mod.rs), lane by lane: a NaN argument yields the other, and equal zeros give
/// the one with its sign bit clear. Not `_mm512_max_ps`: that returns its second operand on NaN and
/// on equal zeros.
///
/// # Safety
/// M2: the value is device-independent. The CPU has AVX-512 F, BW, DQ, VL.
#[target_feature(enable = "avx512f,avx512dq,avx512bw,avx512vl")]
#[inline]
pub unsafe fn max_f32x16(a: __m512, b: __m512) -> __m512 {
    let a_nan = _mm512_cmp_ps_mask::<_CMP_UNORD_Q>(a, a);
    let b_nan = _mm512_cmp_ps_mask::<_CMP_UNORD_Q>(b, b);
    let gt = _mm512_cmp_ps_mask::<_CMP_GT_OQ>(a, b);
    let lt = _mm512_cmp_ps_mask::<_CMP_LT_OQ>(b, a);
    let b_neg = _mm512_movepi32_mask(_mm512_castps_si512(b));
    let eq = _mm512_castsi512_ps(_mm512_mask_blend_epi32(b_neg, _mm512_castps_si512(b), _mm512_castps_si512(a)));
    let main = sel16(gt, a, sel16(lt, b, eq));
    let t = sel16(b_nan, a, main);
    sel16(a_nan, b, t)
}

/// `min` (src/math/f32/mod.rs), lane by lane: equal zeros give the one with its sign bit set.
///
/// # Safety
/// M2: the value is device-independent. The CPU has AVX-512 F, BW, DQ, VL.
#[target_feature(enable = "avx512f,avx512dq,avx512bw,avx512vl")]
#[inline]
pub unsafe fn min_f32x16(a: __m512, b: __m512) -> __m512 {
    let a_nan = _mm512_cmp_ps_mask::<_CMP_UNORD_Q>(a, a);
    let b_nan = _mm512_cmp_ps_mask::<_CMP_UNORD_Q>(b, b);
    let lt = _mm512_cmp_ps_mask::<_CMP_LT_OQ>(a, b);
    let gt = _mm512_cmp_ps_mask::<_CMP_LT_OQ>(b, a);
    let a_neg = _mm512_movepi32_mask(_mm512_castps_si512(a));
    let eq = _mm512_castsi512_ps(_mm512_mask_blend_epi32(a_neg, _mm512_castps_si512(b), _mm512_castps_si512(a)));
    let main = sel16(lt, a, sel16(gt, b, eq));
    let t = sel16(b_nan, a, main);
    sel16(a_nan, b, t)
}

/// `mul_add` on sixteen f32 lanes, the scalar's tree (src/math/f32/fma.rs) lane by lane: the
/// branches are the scalar's, in its order, as masks and blends. The sign masks are integers
/// (`movepi32`), since as floats +0.0 and -0.0 compare equal.
///
/// # Safety
/// M2: the value is device-independent. The CPU has AVX-512 F, BW, DQ, VL.
#[target_feature(enable = "avx512f,avx512dq,avx512bw,avx512vl")]
#[inline]
pub unsafe fn mul_add_f32x16(a: __m512, b: __m512, c: __m512) -> __m512 {
    let abs = |x: __m512| _mm512_andnot_ps(_mm512_set1_ps(-0.0), x);
    let a_inf = _mm512_cmp_ps_mask::<_CMP_EQ_OQ>(abs(a), _mm512_set1_ps(f32::INFINITY));
    let b_inf = _mm512_cmp_ps_mask::<_CMP_EQ_OQ>(abs(b), _mm512_set1_ps(f32::INFINITY));
    let a_zero = _mm512_cmp_ps_mask::<_CMP_EQ_OQ>(abs(a), _mm512_setzero_ps());
    let b_zero = _mm512_cmp_ps_mask::<_CMP_EQ_OQ>(abs(b), _mm512_setzero_ps());
    let c_inf = _mm512_cmp_ps_mask::<_CMP_EQ_OQ>(abs(c), _mm512_set1_ps(f32::INFINITY));
    let c_zero = _mm512_cmp_ps_mask::<_CMP_EQ_OQ>(abs(c), _mm512_setzero_ps());
    let a_nan = _mm512_cmp_ps_mask::<_CMP_UNORD_Q>(a, a);
    let b_nan = _mm512_cmp_ps_mask::<_CMP_UNORD_Q>(b, b);
    let c_nan = _mm512_cmp_ps_mask::<_CMP_UNORD_Q>(c, c);
    let neg_a = _mm512_movepi32_mask(_mm512_castps_si512(a)); // the scalar's `neg_a`
    let neg_b = _mm512_movepi32_mask(_mm512_castps_si512(b));
    let neg_c = _mm512_movepi32_mask(_mm512_castps_si512(c));
    let neg_p = neg_a ^ neg_b; // the scalar's `neg_p`

    // The scalar's specials, in its order:
    // 1. a NaN operand: `f32::NAN`.
    let nan = a_nan | b_nan | c_nan;
    // 2. an infinite operand with a zero one: `f32::NAN` (the scalar's `inf * 0`).
    let ab_inf = a_inf | b_inf;
    let ab_zero = a_zero | b_zero;
    let zero_inf = ab_zero & ab_inf;
    // 3. an infinite operand and an infinite c with the opposite product sign: `f32::NAN`.
    let inf_inf = ab_inf & c_inf & (neg_p ^ neg_c);
    // 4. an infinite operand, no zero: the product's signed infinity.
    let signed_inf = _mm512_mask_blend_ps(neg_p, _mm512_set1_ps(f32::INFINITY), _mm512_set1_ps(f32::NEG_INFINITY));
    // 5. a zero operand with a zero c: the signed zero of the product's and c's signs.
    let signed_zero = _mm512_mask_blend_ps(neg_p & neg_c, _mm512_setzero_ps(), _mm512_set1_ps(-0.0));

    let fused = _mm512_fmadd_ps(a, b, c);
    // The no-special tail: an infinite c gives c; a zero operand gives c or the signed zero; a
    // zero c with nonzero a and b gives `a * b`; otherwise the fused op, canonicalized.
    let tail = sel16(ab_zero, sel16(c_zero, signed_zero, c), sel16(c_zero, _mm512_mul_ps(a, b), canon_f32x16(fused)));
    let res = sel16(
        ab_inf,
        sel16(zero_inf, _mm512_set1_ps(f32::NAN), sel16(inf_inf, _mm512_set1_ps(f32::NAN), signed_inf)),
        sel16(c_inf, c, tail),
    );
    sel16(nan, _mm512_set1_ps(f32::NAN), res)
}

// ---------------------------------------------------------------------------------------------
// The f32 slices, native sixteen-wide: the exact f32 operation per lane, 32 f32 per iteration
// (two vectors). The tails are the scalar function.

macro_rules! native_f32_slice16 {
    ($(#[$m:meta])* $name:ident, $imp:ident, $vec:ident, $sc:path) => {
        $(#[$m])*
        pub fn $name(xs: &[f32], out: &mut [f32]) {
            assert_eq!(xs.len(), out.len(), "trame: lanes: input and output lengths differ");
            if has_avx512() {
                // SAFETY: M2: the value is device-independent (the lane output equals the scalar's
                // bit for bit, which the tests pin); has_avx512() is true, so the intrinsics run.
                unsafe { $imp(xs, out) }
            } else {
                for (o, &x) in out.iter_mut().zip(xs) {
                    *o = $sc(x);
                }
            }
        }

        // SAFETY: M2: the value is device-independent (the lane output equals the scalar's bit for
        // bit, which the tests pin); the CPU checks are on the public wrapper above.
        #[target_feature(enable = "avx512f,avx512dq,avx512bw,avx512vl")]
        unsafe fn $imp(xs: &[f32], out: &mut [f32]) {
            // SAFETY: M2: the value is device-independent. Every load and store stays within the
            // slices: the loop conditions keep i (and i + 16) below n.
            unsafe {
                let n = xs.len();
                let mut i = 0;
                while i + 32 <= n {
                    let a = $vec(_mm512_loadu_ps(xs.as_ptr().add(i)));
                    let b = $vec(_mm512_loadu_ps(xs.as_ptr().add(i + 16)));
                    _mm512_storeu_ps(out.as_mut_ptr().add(i), a);
                    _mm512_storeu_ps(out.as_mut_ptr().add(i + 16), b);
                    i += 32;
                }
                while i + 16 <= n {
                    let v = $vec(_mm512_loadu_ps(xs.as_ptr().add(i)));
                    _mm512_storeu_ps(out.as_mut_ptr().add(i), v);
                    i += 16;
                }
                while i < n {
                    out[i] = $sc(xs[i]);
                    i += 1;
                }
            }
        }
    };
}

native_f32_slice16!(
    /// `out[i] = sqrt(xs[i])`, bit-identical to `trame::math::f32::sqrt`.
    sqrt_f32_slice, sqrt_f32_slice_imp, sqrt_f32x16, s32::sqrt
);
native_f32_slice16!(
    /// `out[i] = floor(xs[i])`, bit-identical to `trame::math::f32::floor`.
    floor_f32_slice, floor_f32_slice_imp, floor_f32x16, s32::floor
);
native_f32_slice16!(
    /// `out[i] = ceil(xs[i])`, bit-identical to `trame::math::f32::ceil`.
    ceil_f32_slice, ceil_f32_slice_imp, ceil_f32x16, s32::ceil
);
native_f32_slice16!(
    /// `out[i] = trunc(xs[i])`, bit-identical to `trame::math::f32::trunc`.
    trunc_f32_slice, trunc_f32_slice_imp, trunc_f32x16, s32::trunc
);
native_f32_slice16!(
    /// `out[i] = round_ties_even(xs[i])`, bit-identical to `trame::math::f32::round_ties_even`.
    round_ties_even_f32_slice, round_ties_even_f32_slice_imp, round_ties_even_f32x16, s32::round_ties_even
);

/// `out[i] = max(a[i], b[i])`, bit-identical to `trame::math::f32::max`.
pub fn max_f32_slice(a: &[f32], b: &[f32], out: &mut [f32]) {
    assert!(a.len() == b.len() && a.len() == out.len(), "trame: lanes: lengths differ");
    if has_avx512() {
        // SAFETY: M2: the value is device-independent; has_avx512() is true.
        unsafe { max_f32_slice_imp(a, b, out) }
    } else {
        for ((o, &x), &y) in out.iter_mut().zip(a).zip(b) {
            *o = s32::max(x, y);
        }
    }
}

// SAFETY: M2: the value is device-independent (the lane output equals the scalar's bit for bit,
// which the tests pin); the CPU checks are on the public wrapper, the bounds on the body below.
#[target_feature(enable = "avx512f,avx512dq,avx512bw,avx512vl")]
unsafe fn max_f32_slice_imp(a: &[f32], b: &[f32], out: &mut [f32]) {
    // SAFETY: M2: the value is device-independent. Every load and store stays within the slices.
    unsafe {
        let n = a.len();
        let mut i = 0;
        while i + 32 <= n {
            let v0 = max_f32x16(_mm512_loadu_ps(a.as_ptr().add(i)), _mm512_loadu_ps(b.as_ptr().add(i)));
            let v1 = max_f32x16(_mm512_loadu_ps(a.as_ptr().add(i + 16)), _mm512_loadu_ps(b.as_ptr().add(i + 16)));
            _mm512_storeu_ps(out.as_mut_ptr().add(i), v0);
            _mm512_storeu_ps(out.as_mut_ptr().add(i + 16), v1);
            i += 32;
        }
        while i + 16 <= n {
            let v = max_f32x16(_mm512_loadu_ps(a.as_ptr().add(i)), _mm512_loadu_ps(b.as_ptr().add(i)));
            _mm512_storeu_ps(out.as_mut_ptr().add(i), v);
            i += 16;
        }
        while i < n {
            out[i] = s32::max(a[i], b[i]);
            i += 1;
        }
    }
}

/// `out[i] = min(a[i], b[i])`, bit-identical to `trame::math::f32::min`.
pub fn min_f32_slice(a: &[f32], b: &[f32], out: &mut [f32]) {
    assert!(a.len() == b.len() && a.len() == out.len(), "trame: lanes: lengths differ");
    if has_avx512() {
        // SAFETY: M2: the value is device-independent; has_avx512() is true.
        unsafe { min_f32_slice_imp(a, b, out) }
    } else {
        for ((o, &x), &y) in out.iter_mut().zip(a).zip(b) {
            *o = s32::min(x, y);
        }
    }
}

// SAFETY: M2: the value is device-independent (the lane output equals the scalar's bit for bit,
// which the tests pin); the CPU checks are on the public wrapper, the bounds on the body below.
#[target_feature(enable = "avx512f,avx512dq,avx512bw,avx512vl")]
unsafe fn min_f32_slice_imp(a: &[f32], b: &[f32], out: &mut [f32]) {
    // SAFETY: M2: the value is device-independent. Every load and store stays within the slices.
    unsafe {
        let n = a.len();
        let mut i = 0;
        while i + 32 <= n {
            let v0 = min_f32x16(_mm512_loadu_ps(a.as_ptr().add(i)), _mm512_loadu_ps(b.as_ptr().add(i)));
            let v1 = min_f32x16(_mm512_loadu_ps(a.as_ptr().add(i + 16)), _mm512_loadu_ps(b.as_ptr().add(i + 16)));
            _mm512_storeu_ps(out.as_mut_ptr().add(i), v0);
            _mm512_storeu_ps(out.as_mut_ptr().add(i + 16), v1);
            i += 32;
        }
        while i + 16 <= n {
            let v = min_f32x16(_mm512_loadu_ps(a.as_ptr().add(i)), _mm512_loadu_ps(b.as_ptr().add(i)));
            _mm512_storeu_ps(out.as_mut_ptr().add(i), v);
            i += 16;
        }
        while i < n {
            out[i] = s32::min(a[i], b[i]);
            i += 1;
        }
    }
}

/// `out[i] = a[i]*b[i] + c[i]` with one rounding, bit-identical to `trame::math::f32::mul_add`.
pub fn mul_add_f32_slice(a: &[f32], b: &[f32], c: &[f32], out: &mut [f32]) {
    assert!(a.len() == b.len() && a.len() == c.len() && a.len() == out.len(), "trame: lanes: lengths differ");
    if has_avx512() {
        // SAFETY: M2: the value is device-independent; has_avx512() is true.
        unsafe { mul_add_f32_slice_imp(a, b, c, out) }
    } else {
        for (((o, &x), &y), &z) in out.iter_mut().zip(a).zip(b).zip(c) {
            *o = s32::mul_add(x, y, z);
        }
    }
}

// SAFETY: M2: the value is device-independent (the lane output equals the scalar's bit for bit,
// which the tests pin); the CPU checks are on the public wrapper, the bounds on the body below.
#[target_feature(enable = "avx512f,avx512dq,avx512bw,avx512vl")]
unsafe fn mul_add_f32_slice_imp(a: &[f32], b: &[f32], c: &[f32], out: &mut [f32]) {
    // SAFETY: M2: the value is device-independent. Every load and store stays within the slices.
    unsafe {
        let n = a.len();
        let mut i = 0;
        while i + 32 <= n {
            let v0 = mul_add_f32x16(
                _mm512_loadu_ps(a.as_ptr().add(i)),
                _mm512_loadu_ps(b.as_ptr().add(i)),
                _mm512_loadu_ps(c.as_ptr().add(i)),
            );
            let v1 = mul_add_f32x16(
                _mm512_loadu_ps(a.as_ptr().add(i + 16)),
                _mm512_loadu_ps(b.as_ptr().add(i + 16)),
                _mm512_loadu_ps(c.as_ptr().add(i + 16)),
            );
            _mm512_storeu_ps(out.as_mut_ptr().add(i), v0);
            _mm512_storeu_ps(out.as_mut_ptr().add(i + 16), v1);
            i += 32;
        }
        while i + 16 <= n {
            let v = mul_add_f32x16(
                _mm512_loadu_ps(a.as_ptr().add(i)),
                _mm512_loadu_ps(b.as_ptr().add(i)),
                _mm512_loadu_ps(c.as_ptr().add(i)),
            );
            _mm512_storeu_ps(out.as_mut_ptr().add(i), v);
            i += 16;
        }
        while i < n {
            out[i] = s32::mul_add(a[i], b[i], c[i]);
            i += 1;
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Canonical reductions: the EXACT 4-lane f64 / 8-lane f32 order of the scalar fallback and of AVX2.

/// The scalar's 4-accumulator sum, over 16-wide AVX-512 vectors: each vector's low half added, then
/// its high half, so lane j gets x[i+j] then x[i+8+j] in element order; then the tail in element
/// order; then `((a0 + a1) + (a2 + a3))`.
///
/// # Safety
/// M2: the value is device-independent (the canonical order is the same on every backend, so the
/// result bits are the scalar loop's). The CPU has AVX-512 F, BW, DQ, VL.
#[target_feature(enable = "avx512f,avx512dq,avx512bw,avx512vl")]
#[inline]
pub unsafe fn sum_f64_slice(xs: &[f64]) -> f64 {
    // SAFETY: M2: the value is device-independent (exact 4-lane canonical order). The reduction
    // reads only, within the slice: i + 4 <= n guards the load.
    unsafe {
        let mut acc = _mm256_setzero_pd();
        let n = xs.len();
        let mut i = 0;
        while i + 4 <= n {
            let v = _mm256_loadu_pd(xs.as_ptr().add(i));
            acc = _mm256_add_pd(acc, v);
            i += 4;
        }
        let mut t = [0.0_f64; 4];
        _mm256_storeu_pd(t.as_mut_ptr(), acc);
        while i < n {
            t[i % 4] += xs[i];
            i += 1;
        }
        (t[0] + t[1]) + (t[2] + t[3])
    }
}

/// `sum(a[i]*b[i])` in the same 4-lane order, no fma: one multiply and one add per element, as the
/// scalar's `acc[j] += a[i] * b[i]` rounds them.
///
/// # Safety
/// M2: the value is device-independent (the canonical order is the same on every backend). The CPU
/// has AVX-512 F, BW, DQ, VL.
#[target_feature(enable = "avx512f,avx512dq,avx512bw,avx512vl")]
#[inline]
pub unsafe fn dot_f64_slice(a: &[f64], b: &[f64]) -> f64 {
    assert_eq!(a.len(), b.len(), "trame: lanes: lengths differ");
    // SAFETY: M2: the value is device-independent (exact 4-lane canonical order). The reduction
    // reads only, within the slices: i + 4 <= n guards the loads.
    unsafe {
        let mut acc = _mm256_setzero_pd();
        let n = a.len();
        let mut i = 0;
        while i + 4 <= n {
            let x = _mm256_loadu_pd(a.as_ptr().add(i));
            let y = _mm256_loadu_pd(b.as_ptr().add(i));
            acc = _mm256_add_pd(acc, _mm256_mul_pd(x, y));
            i += 4;
        }
        let mut t = [0.0_f64; 4];
        _mm256_storeu_pd(t.as_mut_ptr(), acc);
        while i < n {
            t[i % 4] += a[i] * b[i];
            i += 1;
        }
        (t[0] + t[1]) + (t[2] + t[3])
    }
}

/// The scalar's 8-accumulator f32 sum: exact 8-lane canonical order, tail in element order, then
/// binary tree.
///
/// # Safety
/// M2: the value is device-independent (the canonical order is the same on every backend). The CPU
/// has AVX-512 F, BW, DQ, VL.
#[target_feature(enable = "avx512f,avx512dq,avx512bw,avx512vl")]
#[inline]
pub unsafe fn sum_f32_slice(xs: &[f32]) -> f32 {
    // SAFETY: M2: the value is device-independent (exact 8-lane canonical order). The reduction
    // reads only, within the slice: i + 8 <= n guards the load.
    unsafe {
        let mut acc = _mm256_setzero_ps();
        let n = xs.len();
        let mut i = 0;
        while i + 8 <= n {
            let v = _mm256_loadu_ps(xs.as_ptr().add(i));
            acc = _mm256_add_ps(acc, v);
            i += 8;
        }
        let mut t = [0.0_f32; 8];
        _mm256_storeu_ps(t.as_mut_ptr(), acc);
        while i < n {
            t[i % 8] += xs[i];
            i += 1;
        }
        ((t[0] + t[1]) + (t[2] + t[3])) + ((t[4] + t[5]) + (t[6] + t[7]))
    }
}

/// `sum(a[i]*b[i])` in the 8-lane f32 order, no fma.
///
/// # Safety
/// M2: the value is device-independent (the canonical order is the same on every backend). The CPU
/// has AVX-512 F, BW, DQ, VL.
#[target_feature(enable = "avx512f,avx512dq,avx512bw,avx512vl")]
#[inline]
pub unsafe fn dot_f32_slice(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len(), "trame: lanes: lengths differ");
    // SAFETY: M2: the value is device-independent (exact 8-lane canonical order). The reduction
    // reads only, within the slices: i + 8 <= n guards the loads.
    unsafe {
        let mut acc = _mm256_setzero_ps();
        let n = a.len();
        let mut i = 0;
        while i + 8 <= n {
            let x = _mm256_loadu_ps(a.as_ptr().add(i));
            let y = _mm256_loadu_ps(b.as_ptr().add(i));
            acc = _mm256_add_ps(acc, _mm256_mul_ps(x, y));
            i += 8;
        }
        let mut t = [0.0_f32; 8];
        _mm256_storeu_ps(t.as_mut_ptr(), acc);
        while i < n {
            t[i % 8] += a[i] * b[i];
            i += 1;
        }
        ((t[0] + t[1]) + (t[2] + t[3])) + ((t[4] + t[5]) + (t[6] + t[7]))
    }
}
