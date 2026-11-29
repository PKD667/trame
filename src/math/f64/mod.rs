//! The f64 numeric functions of `trame::math` (INTERFACE.md 7). Each is one portable code: plain IEEE
//! arithmetic, comparisons and bit manipulation, with no libm, no FMA and no platform transcendental.
//! So the same bits come out on every backend and every target that is IEEE 754 binary64.
//!
//! - `sqrt`, `round`: correctly rounded or exact, by integer arithmetic (see each file).
//! - `exp`, `ln`, `expm1`, `pow`: fdlibm algorithms, error below 1 ulp as fdlibm claims. The
//!   measured errors are in `tests/sweep.rs`.
//! - `powi`: repeated squaring in a fixed order.
//! - `max`, `min`: comparisons, with the sign of a zero result fixed (`minmax.rs`).

// The constants are fdlibm's decimal text, longer than f64 holds and close to std's constants by
// design; src/math/f64/tests/consts.rs pins each one to its hex word. So the lints are off here.
#![allow(clippy::excessive_precision, clippy::approx_constant)]

mod bits;
mod exp;
mod expm1;
mod floor;
mod fma;
mod inv;
mod ln;
mod minmax;
mod misc;
mod pow;
mod powi;
mod round;
mod scalbn;
mod slice;
mod sqrt;
mod trig;

pub use exp::exp;
pub use expm1::exp_m1;
pub use floor::{ceil, floor, fract, round_ties_even, trunc};
pub use fma::mul_add;
pub use inv::{acos, acosh, asin, asinh, atan, atan2, atanh, cosh, ln_1p, sinh, tanh};
pub use ln::ln;
pub use minmax::{max, min};
pub use misc::{cbrt, exp2, hypot, log2, log10};
pub use pow::powf;
pub use powi::powi;
pub use round::round;
pub use slice::*;
pub use sqrt::sqrt;
pub use trig::{cos, sin, sin_cos, tan};

#[cfg(test)]
mod tests;
