`trame::parallel!` against the plain scalar fold and an explicit AVX2 kernel

*Figure 1 (`figures/parallel-speedup.svg`, measured).* Median paired speedup of `trame::parallel!` and of an explicit AVX2 kernel over the plain scalar fold, 11 `#[trame::item]`-shaped workloads at `N = 262_144` f32 slots: 6 keyed (five `_ident` folds and a permuted-key fold) and the positional form (`key = index`) of the same five. Whiskers are 95% bootstrap confidence intervals of the median (`B = 2000`, seed 20261127), the dotted line is 1.0x parity.

![parallel speedup](figures/parallel-speedup.svg)

*Figure 2 (`figures/parallel-latency.svg`, measured).* ns per element, log scale: the scalar fold (open circle), `trame::parallel!` (open triangle) and the explicit AVX2 kernel (filled square), medians over the 15 paired repetitions.

![parallel latency](figures/parallel-latency.svg)

## The measured table

Raw paired repetitions: [`data/parallel-simd.tsv`](data/parallel-simd.tsv); summary with bootstrap CIs: [`data/parallel-simd-summary.tsv`](data/parallel-simd-summary.tsv). Times are ns per element, medians over 15 paired repetitions on AMD Ryzen 5 PRO 4650U with Radeon Graphics, rustc 1.98.1 (48a229cea 2026-09-01) (built from a source tarball), `--release`, the `lanes-avx2` lane feature; every variant was verified bit-for-bit against the scalar reference before timing, and again in every timed repetition. The three Wilcoxon p-values are paired two-sided signed-rank tests over the repetitions.

| workload | n | scalar (ns/elem) | `parallel!` (ns/elem) | explicit AVX2 (ns/elem) | speedup `parallel!` [CI] | speedup explicit [CI] | p (`parallel!`/scalar) | p (explicit/scalar) | p (explicit/`parallel!`) |
|---|---|---|---|---|---|---|---|---|---|
| `axpy_ident` | 262_144 | 1.9 | 2.6 | 1.2 | 0.77 [0.62, 0.89] | 1.6 [1.5, 1.9] | 0.0002 | <1e-4 | <1e-4 |
| `axpy_ident_positional` | 262_144 | 1.8 | 1.6 | 1.3 | 1.4 [1.0, 1.6] | 1.5 [1.5, 1.7] | 0.0479 | <1e-4 | 0.0302 |
| `axpy_sel_ident` | 262_144 | 1.8 | 2.4 | 1.1 | 0.74 [0.59, 0.80] | 1.6 [1.5, 1.7] | <1e-4 | <1e-4 | <1e-4 |
| `axpy_sel_ident_positional` | 262_144 | 1.8 | 1.5 | 1.1 | 1.4 [0.95, 1.6] | 1.7 [1.5, 1.8] | 0.0413 | <1e-4 | 0.0043 |
| `poly_ident` | 262_144 | 2.9 | 2.7 | 0.78 | 1.1 [1.0, 1.1] | 3.7 [3.4, 5.7] | <1e-4 | <1e-4 | <1e-4 |
| `poly_ident_positional` | 262_144 | 2.9 | 1.6 | 0.78 | 1.8 [1.7, 2.0] | 3.9 [3.5, 4.9] | <1e-4 | <1e-4 | <1e-4 |
| `sqrt_ident` | 262_144 | 2.1 | 3.4 | 0.74 | 0.61 [0.59, 0.67] | 3.1 [2.8, 4.0] | <1e-4 | <1e-4 | <1e-4 |
| `sqrt_ident_positional` | 262_144 | 2.0 | 1.6 | 0.77 | 1.3 [1.2, 1.5] | 2.9 [2.6, 4.6] | <1e-4 | <1e-4 | <1e-4 |
| `exp_ident` | 262_144 | 13 | 15 | 5.6 | 0.85 [0.85, 0.85] | 2.2 [2.2, 2.3] | <1e-4 | <1e-4 | <1e-4 |
| `exp_ident_positional` | 262_144 | 12 | 13 | 5.5 | 0.99 [0.99, 1.00] | 2.2 [2.2, 2.2] | 0.0067 | <1e-4 | <1e-4 |
| `axpy_perm` | 262_144 | 2.8 | 7.6 | 2.4 | 0.37 [0.36, 0.38] | 1.1 [1.0, 1.2] | <1e-4 | 0.0084 | <1e-4 |

## Before and after the fused pass

The keyed dispatch before the fused pass walked `items` once to bounds-check every key and a second time to prove contiguity, and called the key function twice per item on permuted keys; the numbers below are the same workloads measured then ([`data/parallel-simd-before.tsv`](data/parallel-simd-before.tsv), the same machine, the same seed and repetitions) and now: `parallel!` checks and folds in one pass over 256-item blocks, so a key is evaluated once per item. Times are ns per element, medians over the paired repetitions; speedups are over the scalar fold of the same measurement.

| workload | before `parallel!` (ns/elem) | after `parallel!` (ns/elem) | before speedup | after speedup |
|---|---|---|---|---|
| `axpy_ident` | 3.3 | 2.6 | 0.52 | 0.76 |
| `axpy_sel_ident` | 3.3 | 2.4 | 0.71 | 0.74 |
| `poly_ident` | 3.9 | 2.7 | 0.93 | 1.1 |
| `sqrt_ident` | 4.0 | 3.4 | 0.63 | 0.62 |
| `exp_ident` | 18 | 15 | 0.87 | 0.85 |
| `axpy_perm` | 9.0 | 7.6 | 0.34 | 0.37 |

## objdump evidence

`objdump -d` on the compiled benchmark binary counts YMM instructions per kernel: 14 for `axpy_ident_simd`, 25 for `axpy_sel_simd`, 22 for `poly_simd`, 9 for `sqrt_simd`, 4 for `exp_simd` (the lane exp is an f64 polynomial) and 4 for `axpy_perm_simd` (the scatter stores one slot per lane). The runtime's own `run_contiguous_avx2` fold of `axpy_ident` holds 34, and the positional fold of the same body reaches the same function with no key pass before it: the vector fold is shared, what the positional form removes is the key work around it.

## Interpretation

The keyed fold checks and folds in one pass over 256-item blocks: a key is evaluated once per item and the block is still in cache when it runs, which is what the before/after table shows (the dispatch was three passes before: a bounds pass, a contiguity pass, then the fold, with two key evaluations per item on permuted keys). What remains is the key work itself: the `_ident` workloads still sit below the scalar fold, because every key is read, bounds-checked and stored once before the contiguous runs of a block reach the same 34-YMM vector fold, and the permuted fold, which cannot prove contiguity, folds in input order at 0.37x the scalar fold. The positional form (`key = index`) reads no key: `items.len() <= slots.len()` is the whole check, and the fold is one contiguous run, so the `_positional` workloads run at 0.99-1.8x the scalar fold. The explicit kernels remain the ceiling of the same bodies, 1.1-3.9x over the scalar fold here, with bit-identical results in every repetition; the design note for a below-rustc vector lowering that would reach them from the item's MIR is `lab/parallel/LOWERING.md`.

## Reproduce

Benchmark: `check/math/parallel_bench.rs`, built with `RUSTFLAGS="--cfg trame_checked"` and the lane feature of the build, run with `--raw docs/benchmarks/data/parallel-simd.tsv`; analysis: `Rscript check/math/analyze_parallel.R --input docs/benchmarks/data/parallel-simd.tsv --before docs/benchmarks/data/parallel-simd-before.tsv --out-dir docs/benchmarks` under R with `svglite`.
