extern crate std;

#[test]
fn exp_relative_error_on_supported_interval() {
    let mut maximum = 0.0_f64;
    for at in 0..=30_000 {
        let x = -30.0_f32 + at as f32 * 0.001_f32;
        let exact = core::primitive::f64::from(x).exp();
        let relative = ((core::primitive::f64::from(super::exp(x)) - exact) / exact).abs();
        maximum = maximum.max(relative);
    }
    assert!(maximum < 2.0e-6, "maximum relative error was {maximum:e}");
}

#[test]
fn exp_underflows_subnormal_then_to_zero() {
    // Below about -103.97 even the smallest subnormal underflows to 0.0; never wrapped exponent bits.
    for x in [-104.0_f32, -110.0, -1.0e4, f32::NEG_INFINITY] {
        assert_eq!(super::exp(x), 0.0, "exp({x})");
    }
    // Between about -87.34 and -103.97 the result is subnormal, not zero (the old wrapping exp
    // returned 0.0 already at -87.5, where e^x is about 1.0e-38 and representable).
    for x in [-87.5_f32, -90.0, -100.0] {
        let y = super::exp(x);
        assert!(y > 0.0 && y < f32::MIN_POSITIVE, "exp({x}) = {y:e}");
    }
    let near = super::exp(-86.9_f32);
    let exact = core::primitive::f64::from(-86.9_f32).exp();
    // Since exp delegates to the f64 function, the sub-1-ulp claim holds here too; 1e-5 keeps the
    // test a sanity check rather than a duplicate of the whole-range sweep below.
    assert!(
        (core::primitive::f64::from(near) - exact).abs() / exact < 1.0e-5,
        "exp(-86.9) = {near:e}, exact {exact:e}"
    );
}

/// Distance in units in the last place between two non-NaN f32 values; `+0` and `-0` are 0 apart.
fn ulps(a: f32, b: f32) -> u32 {
    fn ordered(x: f32) -> i32 {
        let b = x.to_bits() as i32;
        if b < 0 { -(b & i32::MAX) } else { b }
    }
    ordered(a).abs_diff(ordered(b))
}

/// The std f64 function of the widened argument, rounded to f32: what each `wide` function
/// claims to stay within 1 ulp of.
fn reference(x: f32, f: impl Fn(f64) -> f64) -> f32 {
    f(f64::from(x)) as f32
}

/// A deterministic u32 stream, as in the f64 tests.
struct Rng(u64);
impl Rng {
    fn next_u32(&mut self) -> u32 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 32) as u32
    }
}

#[test]
fn exp_over_the_whole_f32_range() {
    // Special points, as IEEE 754 and the f64 function define them.
    assert_eq!(super::exp(0.0_f32).to_bits(), 1.0_f32.to_bits());
    assert_eq!(super::exp(-0.0_f32).to_bits(), 1.0_f32.to_bits());
    assert!(super::exp(f32::NAN).is_nan());
    assert_eq!(super::exp(f32::INFINITY), f32::INFINITY);
    assert_eq!(super::exp(f32::NEG_INFINITY), 0.0);
    // Overflow: past about 88.73 the true value exceeds f32::MAX; a pile of positive logits
    // must give +inf, not wrapped exponent bits.
    assert!(super::exp(88.0_f32).is_finite());
    assert_eq!(super::exp(89.0_f32), f32::INFINITY);
    assert_eq!(super::exp(1.0e4_f32), f32::INFINITY);
    // Underflow: below about -103.97 the true value is under the smallest subnormal.
    assert_eq!(super::exp(-104.0_f32), 0.0);
    assert_eq!(super::exp(-1.0e4_f32), 0.0);
    // In between, subnormal results, never wrapped exponent bits.
    let sub = super::exp(-100.0_f32);
    assert!(sub > 0.0 && sub < f32::MIN_POSITIVE, "exp(-100) = {sub:e}");
    // Positive arguments: within 1 ulp of the f64 function rounded once.
    for x in [1.0_f32, 2.0, 5.0, 10.0, 20.0, 50.0, 87.5] {
        let want = reference(x, f64::exp);
        assert!(ulps(super::exp(x), want) <= 1, "exp({x}) vs {want:e}");
    }
}

#[test]
fn wide_sqrt_is_correctly_rounded_like_core() {
    // Double rounding through f64 is innocuous for sqrt (53 >= 2*24 + 2), so the result must
    // match the hardware f32 sqrt bit for bit, subnormals included.
    let mut rng = Rng(0x5eed_0012);
    let mut checked = 0_usize;
    for _ in 0..200_000 {
        let x = f32::from_bits(rng.next_u32());
        checked += 1;
        if x < 0.0 {
            assert!(super::sqrt(x).is_nan(), "sqrt({x:e})");
            continue;
        }
        assert_eq!(super::sqrt(x).to_bits(), x.sqrt().to_bits(), "sqrt({x:e})");
        checked += 1;
    }
    assert!(checked > 190_000, "only {checked} values checked");
}

#[test]
fn wide_transcendentals_track_the_f64_reference_within_1_ulp() {
    let mut rng = Rng(0x5eed_0011);
    let mut checked = [0_usize; 4];
    for _ in 0..60_000 {
        let x = f32::from_bits(rng.next_u32());
        if !x.is_finite() || x == 0.0 {
            continue;
        }
        // ln over the positives (subnormals included through the exact widening).
        let ax = x.abs();
        let want_ln = reference(ax, f64::ln);
        assert!(ulps(super::ln(ax), want_ln) <= 1, "ln({ax:e}) vs {want_ln:e}");
        checked[0] += 1;
        // tanh: saturates to +-1 for GELU, tight in the middle.
        let want_tanh = reference(x, f64::tanh);
        assert!(ulps(super::tanh(x), want_tanh) <= 1, "tanh({x:e}) vs {want_tanh:e}");
        checked[1] += 1;
        // sin and cos: argument reduction must hold at RoPE angles and at 1e38 alike.
        let want_sin = reference(x, f64::sin);
        assert!(ulps(super::sin(x), want_sin) <= 1, "sin({x:e}) vs {want_sin:e}");
        let want_cos = reference(x, f64::cos);
        assert!(ulps(super::cos(x), want_cos) <= 1, "cos({x:e}) vs {want_cos:e}");
        checked[2] += 1;
        // sin_cos is the same kernels as sin and cos, so bitwise equal to the pair.
        let (s, c) = super::sin_cos(x);
        assert_eq!(s.to_bits(), super::sin(x).to_bits(), "sin_cos({x:e}).0");
        assert_eq!(c.to_bits(), super::cos(x).to_bits(), "sin_cos({x:e}).1");
        checked[3] += 1;
    }
    assert!(checked.iter().all(|&n| n > 50_000), "checked {checked:?}");
}

#[test]
fn wide_exp_special_and_boundary_values() {
    assert_eq!(super::exp(1.0_f32), core::f32::consts::E);
    assert!(ulps(super::exp(1.0_f32), core::f32::consts::E) <= 1);
    let mut rng = Rng(0x5eed_0014);
    for _ in 0..20_000 {
        let x = f32::from_bits(rng.next_u32());
        if !x.is_finite() {
            continue;
        }
        let want = reference(x, f64::exp);
        if want.is_infinite() {
            assert_eq!(super::exp(x), f32::INFINITY, "exp({x:e}) overflow");
        } else {
            assert!(ulps(super::exp(x), want) <= 1, "exp({x:e}) vs {want:e}");
        }
    }
}

#[test]
fn wide_powf_ordinary_and_special() {
    assert_eq!(super::powf(2.0_f32, 10.0), 1024.0);
    assert_eq!(super::powf(10.0_f32, 0.0), 1.0);
    assert_eq!(super::powf(0.0_f32, 0.0), 1.0);
    assert_eq!(super::powf(4.0_f32, 0.5), 2.0);
    assert_eq!(super::powf(f32::NEG_INFINITY, 2.0), f32::INFINITY);
    assert_eq!(super::powf(2.0_f32, f32::NEG_INFINITY), 0.0);
    assert!(super::powf(-1.0_f32, 0.5).is_nan());
    let mut rng = Rng(0x5eed_0015);
    let mut checked = 0_usize;
    // Random bits land half negative and often huge, so the filters keep well under half; sweep
    // enough that the kept count still covers the ordinary range densely.
    for _ in 0..100_000 {
        let x = f32::from_bits(rng.next_u32());
        let y = f32::from_bits(rng.next_u32());
        if !x.is_finite() || !y.is_finite() || x < 0.0 {
            continue;
        }
        let want = reference(x, |w| w.powf(f64::from(y)));
        // Skip the overflow boundary, where a 1-ulp f64 disagreement can flip finite to inf.
        if want.is_infinite() || want.abs() > 1.0e30 {
            continue;
        }
        assert!(ulps(super::powf(x, y), want) <= 1, "powf({x:e}, {y:e}) vs {want:e}");
        checked += 1;
    }
    assert!(checked > 30_000, "only {checked} pairs checked");
}

#[test]
fn wide_floor_ceil_trunc_round_round_ties_even() {
    for x in [-2.5_f32, -1.5, -0.5, 0.5, 1.5, 2.5] {
        assert_eq!(super::floor(x), x.floor(), "floor({x})");
        assert_eq!(super::ceil(x), x.ceil(), "ceil({x})");
        assert_eq!(super::trunc(x), x.trunc(), "trunc({x})");
        assert_eq!(super::round(x), x.round(), "round({x})");
        assert_eq!(super::round_ties_even(x), x.round_ties_even(), "rte({x})");
    }
    // Zero signs survive, as the f64 functions define them.
    assert_eq!(super::floor(-0.0_f32).to_bits(), (-0.0_f32).to_bits());
    assert_eq!(super::trunc(-0.5_f32).to_bits(), (-0.0_f32).to_bits());
    assert_eq!(super::ceil(-0.5_f32).to_bits(), (-0.0_f32).to_bits());
    // Infinities and NaN pass through.
    for x in [f32::INFINITY, f32::NEG_INFINITY] {
        assert_eq!(super::floor(x), x);
        assert_eq!(super::ceil(x), x);
        assert_eq!(super::trunc(x), x);
        assert_eq!(super::round(x), x);
        assert_eq!(super::round_ties_even(x), x);
    }
    for f in [super::floor, super::ceil, super::trunc, super::round, super::round_ties_even] {
        assert!(f(f32::NAN).is_nan());
    }
    // Across the integers: bit-exact against std on a deterministic sweep.
    let mut rng = Rng(0x5eed_0016);
    for _ in 0..50_000 {
        let x = f32::from_bits(rng.next_u32());
        if !x.is_finite() || x.abs() >= 1.0e19 {
            continue;
        }
        assert_eq!(super::floor(x).to_bits(), x.floor().to_bits(), "floor({x:e})");
        assert_eq!(super::ceil(x).to_bits(), x.ceil().to_bits(), "ceil({x:e})");
        assert_eq!(super::trunc(x).to_bits(), x.trunc().to_bits(), "trunc({x:e})");
        assert_eq!(super::round(x).to_bits(), x.round().to_bits(), "round({x:e})");
        assert_eq!(super::round_ties_even(x).to_bits(), x.round_ties_even().to_bits(), "rte({x:e})");
    }
}

#[test]
fn max_min_ordinary_values_and_argument_order() {
    assert_eq!(super::max(1.0, 2.0), 2.0);
    assert_eq!(super::max(2.0, 1.0), 2.0);
    assert_eq!(super::min(1.0, 2.0), 1.0);
    assert_eq!(super::min(2.0, 1.0), 1.0);
    assert_eq!(super::max(-3.0, -2.0), -2.0);
    assert_eq!(super::min(-3.0, -2.0), -3.0);
    assert_eq!(super::max(-2.0, 3.0), 3.0);
    assert_eq!(super::min(-2.0, 3.0), -2.0);
}

#[test]
fn max_min_zero_signs_are_fixed() {
    let pos = 0.0_f32.to_bits();
    let neg = (-0.0_f32).to_bits();
    // max: +0 if either argument is +0, else -0. min: -0 if either argument is -0, else +0.
    for (a, b) in [(0.0_f32, 0.0_f32), (0.0, -0.0), (-0.0, 0.0), (-0.0, -0.0)] {
        let want_max = if a.is_sign_positive() || b.is_sign_positive() { pos } else { neg };
        let want_min = if a.is_sign_negative() || b.is_sign_negative() { neg } else { pos };
        assert_eq!(super::max(a, b).to_bits(), want_max, "max({a:?}, {b:?})");
        assert_eq!(super::max(b, a).to_bits(), want_max, "max({b:?}, {a:?})");
        assert_eq!(super::min(a, b).to_bits(), want_min, "min({a:?}, {b:?})");
        assert_eq!(super::min(b, a).to_bits(), want_min, "min({b:?}, {a:?})");
    }
}

#[test]
fn max_min_nan_in_either_position() {
    for nan in [f32::NAN, -f32::NAN] {
        assert_eq!(super::max(nan, 1.0), 1.0);
        assert_eq!(super::max(1.0, nan), 1.0);
        assert_eq!(super::min(nan, -1.0), -1.0);
        assert_eq!(super::min(-1.0, nan), -1.0);
        assert!(super::max(nan, f32::NAN).is_nan());
        assert!(super::min(f32::NAN, nan).is_nan());
    }
}

#[test]
fn max_min_infinities() {
    assert_eq!(super::max(f32::INFINITY, 1.0), f32::INFINITY);
    assert_eq!(super::max(f32::NEG_INFINITY, 1.0), 1.0);
    assert_eq!(super::max(f32::INFINITY, f32::NEG_INFINITY), f32::INFINITY);
    assert_eq!(super::min(f32::NEG_INFINITY, 1.0), f32::NEG_INFINITY);
    assert_eq!(super::min(f32::INFINITY, 1.0), 1.0);
    assert_eq!(super::min(f32::INFINITY, f32::NEG_INFINITY), f32::NEG_INFINITY);
}

#[test]
fn max_min_agree_with_core_off_zero() {
    // Same as the f64 test: off zero, and off NaN, core's max and min are fixed bit for bit.
    let mut state = 0x5eed_0003_u64;
    let mut next = || {
        state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (state >> 32) as u32
    };
    let mut checked = 0_u32;
    for _ in 0..200_000 {
        let a = f32::from_bits(next());
        let b = f32::from_bits(next());
        if a.is_nan() || b.is_nan() || (a == 0.0 && b == 0.0) {
            continue;
        }
        assert_eq!(super::max(a, b).to_bits(), a.max(b).to_bits(), "max({a:e}, {b:e})");
        assert_eq!(super::min(a, b).to_bits(), a.min(b).to_bits(), "min({a:e}, {b:e})");
        checked += 1;
    }
    assert!(checked > 190_000, "only {checked} pairs checked");
}
