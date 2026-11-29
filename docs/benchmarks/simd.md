# SIMD math benchmarks

Bit-identical SIMD slice throughput (`trame::math::{f64,f32}::*_slice`) measured against scalar element loops.
Every function passes bit-for-bit equality (`.to_bits()`) against scalar on random inputs and IEEE edge cases before timing.

## Provenance

- CPU: `AMD Ryzen 5 PRO 4650U with Radeon Graphics`
- Compiler: `rustc 1.98.1 (48a229cea 2026-09-01) (built from a source tarball)`
- Target / lane feature: `x86_64-linux`, `lanes-avx2`
- Sample size: `N = 262144` elements, `R = 15` paired repetitions (`warmups = 2`, alternating order per repetition), RNG seed `0x9e3779b97f4a7c15`
- Statistical analysis: `check/math/analyze.R` (`R version 4.6.1 (2026-06-24)`), percentile bootstrap 95% CI (`B = 2000`, seed `20261127`), paired two-sided Wilcoxon signed-rank test
- Raw data: [`data/math-simd.tsv`](data/math-simd.tsv) · Summary: [`data/math-simd-summary.tsv`](data/math-simd-summary.tsv)
- Reproduce: `nix run .#bench-simd` (verified in CI by `nix build .#checks.x86_64-linux.simd-math`)

## f64 slice speedup

![trame::math::f64 SIMD speedup](figures/math-simd-speedup-f64.svg)

*Figure 1 (measured).* Median paired speedup with 95% bootstrap confidence intervals across all 15 `trame::math::f64::*_slice` functions (`lanes-avx2` vs scalar, log scale, sorted by speedup).

| function | scalar median (IQR) ns/elem | SIMD median (IQR) ns/elem | speedup median [95% CI] | Wilcoxon p |
|---|---:|---:|---:|---:|
| `sqrt` | 360.325 (11.339) | 1.298 (0.487) | **285.06x** [258.73x, 392.88x] | 0.0007 |
| `mul_add` | 33.381 (0.330) | 2.901 (0.402) | **11.44x** [10.63x, 12.06x] | 0.0007 |
| `sum` | 0.757 (0.009) | 0.208 (0.024) | **3.65x** [3.30x, 3.67x] | 0.0007 |
| `cos` | 7.248 (0.224) | 2.084 (3.293) | **3.44x** [1.45x, 4.00x] | 0.0007 |
| `dot` | 1.391 (0.066) | 0.439 (0.026) | **3.18x** [2.98x, 3.26x] | 0.0007 |
| `min` | 6.536 (0.073) | 2.110 (0.143) | **3.11x** [2.97x, 3.20x] | 0.0007 |
| `max` | 6.492 (0.117) | 2.185 (0.324) | **3.01x** [2.79x, 3.19x] | 0.0007 |
| `exp` | 8.679 (0.575) | 3.293 (0.123) | **2.66x** [2.63x, 2.75x] | 0.0009 |
| `sin` | 3.503 (0.265) | 1.391 (0.340) | **2.52x** [2.33x, 2.73x] | 0.0009 |
| `ln` | 8.666 (0.227) | 3.511 (0.104) | **2.44x** [2.42x, 2.49x] | 0.0007 |
| `tanh` | 43.579 (0.987) | 21.402 (0.490) | **2.04x** [2.04x, 2.05x] | 0.0007 |
| `ceil` | 1.555 (0.442) | 1.309 (0.574) | **1.68x** [1.12x, 1.94x] | 0.0009 |
| `round_ties_even` | 1.230 (0.533) | 1.249 (0.561) | **1.39x** [0.69x, 1.93x] | 0.1641 |
| `floor` | 1.578 (0.286) | 1.300 (0.533) | **1.29x** [1.15x, 1.99x] | 0.0029 |
| `trunc` | 1.503 (0.382) | 1.320 (0.511) | **1.04x** [0.82x, 1.42x] | 0.5137 |

## f32 slice speedup

![trame::math::f32 SIMD speedup](figures/math-simd-speedup-f32.svg)

*Figure 2 (measured).* Median paired speedup with 95% bootstrap confidence intervals across all 15 `trame::math::f32::*_slice` functions (`lanes-avx2` vs scalar, log scale, sorted by speedup).

| function | scalar median (IQR) ns/elem | SIMD median (IQR) ns/elem | speedup median [95% CI] | Wilcoxon p |
|---|---:|---:|---:|---:|
| `sqrt` | 382.940 (10.610) | 0.618 (0.483) | **624.40x** [541.01x, 1860.25x] | 0.0007 |
| `mul_add` | 25.680 (0.211) | 1.023 (0.498) | **25.23x** [22.72x, 36.46x] | 0.0007 |
| `min` | 6.672 (0.088) | 0.303 (0.158) | **21.89x** [15.50x, 29.24x] | 0.0007 |
| `max` | 6.633 (0.072) | 0.355 (0.325) | **18.56x** [14.28x, 28.56x] | 0.0007 |
| `ceil` | 1.867 (0.076) | 0.123 (0.028) | **15.15x** [13.71x, 16.57x] | 0.0007 |
| `floor` | 1.611 (0.074) | 0.132 (0.055) | **11.98x** [8.75x, 13.09x] | 0.0007 |
| `trunc` | 1.307 (0.050) | 0.121 (0.025) | **11.42x** [9.87x, 12.01x] | 0.0007 |
| `dot` | 1.391 (0.106) | 0.131 (0.050) | **11.12x** [8.66x, 12.24x] | 0.0007 |
| `cos` | 8.185 (0.073) | 1.666 (0.059) | **4.88x** [4.82x, 4.98x] | 0.0007 |
| `round_ties_even` | 0.754 (0.078) | 0.186 (0.158) | **4.23x** [2.28x, 6.33x] | 0.0007 |
| `sum` | 0.438 (0.005) | 0.109 (0.000) | **4.01x** [3.98x, 4.01x] | 0.0007 |
| `sin` | 3.780 (0.220) | 1.032 (0.050) | **3.71x** [3.61x, 3.73x] | 0.0007 |
| `exp` | 9.939 (0.163) | 3.721 (0.052) | **2.67x** [2.65x, 2.71x] | 0.0007 |
| `tanh` | 45.096 (0.853) | 18.761 (0.339) | **2.38x** [2.37x, 2.38x] | 0.0007 |
| `ln` | 9.164 (0.420) | 3.975 (0.106) | **2.32x** [2.28x, 2.38x] | 0.0007 |

## Scalar vs SIMD latency

![trame::math scalar vs SIMD latency](figures/math-simd-latency.svg)

*Figure 3 (measured).* Paired median time per element (`ns/elem`, log scale; open circle = scalar, filled square = SIMD) for both `f32` and `f64` slice functions.
