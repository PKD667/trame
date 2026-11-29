//! Paired benchmark of trame's public SIMD slice math (`trame::math::{f64,f32}::*_slice`) against
//! scalar element loops. Every function is verified bit-for-bit identical (`.to_bits()`) to scalar
//! on random inputs and IEEE edge cases (NaN, +/-inf, +/-0.0, subnormals, extremes) BEFORE timing.
//!
//! Usage:
//!   cargo run --release --no-default-features --features <backend>,lanes-avx2 --example math_bench -- \
//!     [--ci] [--raw PATH]
//!
//! Emits paired per-repetition samples (`dtype function rep n scalar_ns_per_elem simd_ns_per_elem speedup`)
//! with provenance comments for `check/math/analyze.R`.

use std::fmt::Write as _;
use std::hint::black_box;
use std::path::PathBuf;
use std::process::Command;
use std::time::Instant;

use trame::math::f32 as s32;
use trame::math::f64 as s64;

const SEED: u64 = 0x9E37_79B9_7F4A_7C15;
const WARMUPS: usize = 2;

const SPECIALS_F64: [f64; 15] = [
    f64::NAN,
    f64::INFINITY,
    f64::NEG_INFINITY,
    0.0,
    -0.0,
    f64::MIN_POSITIVE,
    5e-324,
    -5e-324,
    f64::MAX,
    f64::MIN,
    1.0,
    -1.0,
    0.5,
    2.5,
    -2.5,
];

const SPECIALS_F32: [f32; 15] = [
    f32::NAN,
    f32::INFINITY,
    f32::NEG_INFINITY,
    0.0,
    -0.0,
    f32::MIN_POSITIVE,
    1e-45,
    -1e-45,
    f32::MAX,
    f32::MIN,
    1.0,
    -1.0,
    0.5,
    2.5,
    -2.5,
];

struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / 9_007_199_254_740_992.0)
    }

    fn uniform_f64(&mut self, n: usize, lo: f64, hi: f64) -> Vec<f64> {
        (0..n).map(|_| lo + (hi - lo) * self.unit()).collect()
    }

    fn log_uniform_f64(&mut self, n: usize, lo: f64, hi: f64) -> Vec<f64> {
        (0..n).map(|_| 10f64.powf(lo + (hi - lo) * self.unit())).collect()
    }

    fn uniform_f32(&mut self, n: usize, lo: f32, hi: f32) -> Vec<f32> {
        (0..n).map(|_| lo + (hi - lo) * (self.unit() as f32)).collect()
    }

    fn log_uniform_f32(&mut self, n: usize, lo: f64, hi: f64) -> Vec<f32> {
        (0..n).map(|_| 10f64.powf(lo + (hi - lo) * self.unit()) as f32).collect()
    }
}

struct Sample {
    dtype: &'static str,
    name: &'static str,
    rep: usize,
    n: usize,
    scalar_ns: f64,
    simd_ns: f64,
}

fn paired_reps(
    dtype: &'static str,
    name: &'static str,
    n: usize,
    reps: usize,
    mut run_scalar: impl FnMut(),
    mut run_simd: impl FnMut(),
) -> Vec<Sample> {
    for _ in 0..WARMUPS {
        run_scalar();
        run_simd();
    }
    let mut out = Vec::with_capacity(reps);
    for rep in 1..=reps {
        // Alternate order by repetition parity to avoid systematic warm-cache bias.
        let (scalar_ns, simd_ns) = if rep % 2 == 1 {
            let t0 = Instant::now();
            run_scalar();
            let s = t0.elapsed().as_secs_f64() * 1e9 / n as f64;
            let t1 = Instant::now();
            run_simd();
            let v = t1.elapsed().as_secs_f64() * 1e9 / n as f64;
            (s, v)
        } else {
            let t1 = Instant::now();
            run_simd();
            let v = t1.elapsed().as_secs_f64() * 1e9 / n as f64;
            let t0 = Instant::now();
            run_scalar();
            let s = t0.elapsed().as_secs_f64() * 1e9 / n as f64;
            (s, v)
        };
        out.push(Sample { dtype, name, rep, n, scalar_ns, simd_ns });
    }
    out
}

fn same_bits_f64(name: &str, want: &[f64], got: &[f64]) {
    assert_eq!(want.len(), got.len(), "f64/{name}: length mismatch");
    for (i, (w, g)) in want.iter().zip(got).enumerate() {
        assert_eq!(
            w.to_bits(),
            g.to_bits(),
            "f64/{name}: bit mismatch at {i}: scalar={w:?} ({:#018x}) simd={g:?} ({:#018x})",
            w.to_bits(),
            g.to_bits()
        );
    }
}

fn same_bits_f32(name: &str, want: &[f32], got: &[f32]) {
    assert_eq!(want.len(), got.len(), "f32/{name}: length mismatch");
    for (i, (w, g)) in want.iter().zip(got).enumerate() {
        assert_eq!(
            w.to_bits(),
            g.to_bits(),
            "f32/{name}: bit mismatch at {i}: scalar={w:?} ({:#010x}) simd={g:?} ({:#010x})",
            w.to_bits(),
            g.to_bits()
        );
    }
}

fn bench_unary_f64(
    name: &'static str,
    xs: &[f64],
    reps: usize,
    sc: fn(f64) -> f64,
    simd: fn(&[f64], &mut [f64]),
) -> Vec<Sample> {
    let chk: Vec<f64> = xs.iter().copied().chain(SPECIALS_F64).collect();
    let want: Vec<f64> = chk.iter().map(|&x| sc(x)).collect();
    let mut got = vec![0.0_f64; chk.len()];
    simd(&chk, &mut got);
    same_bits_f64(name, &want, &got);

    let mut out_s = vec![0.0_f64; xs.len()];
    let mut out_v = vec![0.0_f64; xs.len()];
    paired_reps(
        "f64",
        name,
        xs.len(),
        reps,
        || {
            for (o, &x) in out_s.iter_mut().zip(black_box(xs)) {
                *o = sc(x);
            }
            black_box(&out_s);
        },
        || {
            simd(black_box(xs), &mut out_v);
            black_box(&out_v);
        },
    )
}

fn bench_binary_f64(
    name: &'static str,
    a: &[f64],
    b: &[f64],
    reps: usize,
    sc: fn(f64, f64) -> f64,
    simd: fn(&[f64], &[f64], &mut [f64]),
) -> Vec<Sample> {
    let ca: Vec<f64> = a.iter().copied().chain(SPECIALS_F64).collect();
    let cb: Vec<f64> = b.iter().copied().chain(SPECIALS_F64.iter().rev().copied()).collect();
    let want: Vec<f64> = ca.iter().zip(&cb).map(|(&x, &y)| sc(x, y)).collect();
    let mut got = vec![0.0_f64; ca.len()];
    simd(&ca, &cb, &mut got);
    same_bits_f64(name, &want, &got);

    let mut out_s = vec![0.0_f64; a.len()];
    let mut out_v = vec![0.0_f64; a.len()];
    paired_reps(
        "f64",
        name,
        a.len(),
        reps,
        || {
            for ((o, &x), &y) in out_s.iter_mut().zip(black_box(a)).zip(black_box(b)) {
                *o = sc(x, y);
            }
            black_box(&out_s);
        },
        || {
            simd(black_box(a), black_box(b), &mut out_v);
            black_box(&out_v);
        },
    )
}

fn bench_ternary_f64(
    name: &'static str,
    a: &[f64],
    b: &[f64],
    c: &[f64],
    reps: usize,
    sc: fn(f64, f64, f64) -> f64,
    simd: fn(&[f64], &[f64], &[f64], &mut [f64]),
) -> Vec<Sample> {
    let ca: Vec<f64> = a.iter().copied().chain(SPECIALS_F64).collect();
    let cb: Vec<f64> = b.iter().copied().chain(SPECIALS_F64.iter().rev().copied()).collect();
    let cc: Vec<f64> = c.iter().copied().chain(SPECIALS_F64).collect();
    let want: Vec<f64> = ca.iter().zip(&cb).zip(&cc).map(|((&x, &y), &z)| sc(x, y, z)).collect();
    let mut got = vec![0.0_f64; ca.len()];
    simd(&ca, &cb, &cc, &mut got);
    same_bits_f64(name, &want, &got);

    let mut out_s = vec![0.0_f64; a.len()];
    let mut out_v = vec![0.0_f64; a.len()];
    paired_reps(
        "f64",
        name,
        a.len(),
        reps,
        || {
            for (((o, &x), &y), &z) in out_s.iter_mut().zip(black_box(a)).zip(black_box(b)).zip(black_box(c)) {
                *o = sc(x, y, z);
            }
            black_box(&out_s);
        },
        || {
            simd(black_box(a), black_box(b), black_box(c), &mut out_v);
            black_box(&out_v);
        },
    )
}

fn bench_unary_f32(
    name: &'static str,
    xs: &[f32],
    reps: usize,
    sc: fn(f32) -> f32,
    simd: fn(&[f32], &mut [f32]),
) -> Vec<Sample> {
    let chk: Vec<f32> = xs.iter().copied().chain(SPECIALS_F32).collect();
    let want: Vec<f32> = chk.iter().map(|&x| sc(x)).collect();
    let mut got = vec![0.0_f32; chk.len()];
    simd(&chk, &mut got);
    same_bits_f32(name, &want, &got);

    let mut out_s = vec![0.0_f32; xs.len()];
    let mut out_v = vec![0.0_f32; xs.len()];
    paired_reps(
        "f32",
        name,
        xs.len(),
        reps,
        || {
            for (o, &x) in out_s.iter_mut().zip(black_box(xs)) {
                *o = sc(x);
            }
            black_box(&out_s);
        },
        || {
            simd(black_box(xs), &mut out_v);
            black_box(&out_v);
        },
    )
}

fn bench_binary_f32(
    name: &'static str,
    a: &[f32],
    b: &[f32],
    reps: usize,
    sc: fn(f32, f32) -> f32,
    simd: fn(&[f32], &[f32], &mut [f32]),
) -> Vec<Sample> {
    let ca: Vec<f32> = a.iter().copied().chain(SPECIALS_F32).collect();
    let cb: Vec<f32> = b.iter().copied().chain(SPECIALS_F32.iter().rev().copied()).collect();
    let want: Vec<f32> = ca.iter().zip(&cb).map(|(&x, &y)| sc(x, y)).collect();
    let mut got = vec![0.0_f32; ca.len()];
    simd(&ca, &cb, &mut got);
    same_bits_f32(name, &want, &got);

    let mut out_s = vec![0.0_f32; a.len()];
    let mut out_v = vec![0.0_f32; a.len()];
    paired_reps(
        "f32",
        name,
        a.len(),
        reps,
        || {
            for ((o, &x), &y) in out_s.iter_mut().zip(black_box(a)).zip(black_box(b)) {
                *o = sc(x, y);
            }
            black_box(&out_s);
        },
        || {
            simd(black_box(a), black_box(b), &mut out_v);
            black_box(&out_v);
        },
    )
}

fn bench_ternary_f32(
    name: &'static str,
    a: &[f32],
    b: &[f32],
    c: &[f32],
    reps: usize,
    sc: fn(f32, f32, f32) -> f32,
    simd: fn(&[f32], &[f32], &[f32], &mut [f32]),
) -> Vec<Sample> {
    let ca: Vec<f32> = a.iter().copied().chain(SPECIALS_F32).collect();
    let cb: Vec<f32> = b.iter().copied().chain(SPECIALS_F32.iter().rev().copied()).collect();
    let cc: Vec<f32> = c.iter().copied().chain(SPECIALS_F32).collect();
    let want: Vec<f32> = ca.iter().zip(&cb).zip(&cc).map(|((&x, &y), &z)| sc(x, y, z)).collect();
    let mut got = vec![0.0_f32; ca.len()];
    simd(&ca, &cb, &cc, &mut got);
    same_bits_f32(name, &want, &got);

    let mut out_s = vec![0.0_f32; a.len()];
    let mut out_v = vec![0.0_f32; a.len()];
    paired_reps(
        "f32",
        name,
        a.len(),
        reps,
        || {
            for (((o, &x), &y), &z) in out_s.iter_mut().zip(black_box(a)).zip(black_box(b)).zip(black_box(c)) {
                *o = sc(x, y, z);
            }
            black_box(&out_s);
        },
        || {
            simd(black_box(a), black_box(b), black_box(c), &mut out_v);
            black_box(&out_v);
        },
    )
}

#[inline(never)]
fn scalar_sum_f64(xs: &[f64]) -> f64 {
    let mut acc = [0.0_f64; 4];
    for (i, &x) in xs.iter().enumerate() {
        acc[i % 4] += x;
    }
    (acc[0] + acc[1]) + (acc[2] + acc[3])
}

#[inline(never)]
fn scalar_dot_f64(a: &[f64], b: &[f64]) -> f64 {
    let mut acc = [0.0_f64; 4];
    for (i, (&x, &y)) in a.iter().zip(b).enumerate() {
        acc[i % 4] += x * y;
    }
    (acc[0] + acc[1]) + (acc[2] + acc[3])
}

#[inline(never)]
fn scalar_sum_f32(xs: &[f32]) -> f32 {
    let mut acc = [0.0_f32; 8];
    for (i, &x) in xs.iter().enumerate() {
        acc[i % 8] += x;
    }
    ((acc[0] + acc[1]) + (acc[2] + acc[3])) + ((acc[4] + acc[5]) + (acc[6] + acc[7]))
}

#[inline(never)]
fn scalar_dot_f32(a: &[f32], b: &[f32]) -> f32 {
    let mut acc = [0.0_f32; 8];
    for (i, (&x, &y)) in a.iter().zip(b).enumerate() {
        acc[i % 8] += x * y;
    }
    ((acc[0] + acc[1]) + (acc[2] + acc[3])) + ((acc[4] + acc[5]) + (acc[6] + acc[7]))
}

fn command_output(prog: &str, args: &[&str]) -> String {
    match Command::new(prog).args(args).output() {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).trim().to_string(),
        _ => format!("{prog}: unavailable"),
    }
}

fn cpu_model() -> String {
    std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|t| {
            t.lines()
                .find(|l| l.starts_with("model name"))
                .and_then(|l| l.split_once(':'))
                .map(|(_, v)| v.trim().to_string())
        })
        .unwrap_or_else(|| "unknown".to_string())
}

fn main() {
    let mut ci = false;
    let mut raw_path: Option<PathBuf> = None;
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--ci" => ci = true,
            "--raw" => raw_path = Some(PathBuf::from(it.next().expect("--raw needs a path"))),
            other => panic!("math_bench: unknown option `{other}` (expected --ci | --raw PATH)"),
        }
    }
    let n: usize = if ci { 1 << 16 } else { 1 << 18 };
    let reps: usize = 15;
    let mut r = Rng(SEED);
    let mut all = Vec::new();

    // f64 — all 15 public slice functions
    all.extend(bench_unary_f64("exp", &r.uniform_f64(n, -700.0, 700.0), reps, s64::exp, s64::exp_slice));
    all.extend(bench_unary_f64("ln", &r.log_uniform_f64(n, -300.0, 300.0), reps, s64::ln, s64::ln_slice));
    all.extend(bench_unary_f64("sqrt", &r.uniform_f64(n, 0.0, 1e300), reps, s64::sqrt, s64::sqrt_slice));
    all.extend(bench_unary_f64("tanh", &r.uniform_f64(n, -20.0, 20.0), reps, s64::tanh, s64::tanh_slice));
    all.extend(bench_unary_f64("sin", &r.uniform_f64(n, -0.78, 0.78), reps, s64::sin, s64::sin_slice));
    all.extend(bench_unary_f64("cos", &r.uniform_f64(n, -0.78, 0.78), reps, s64::cos, s64::cos_slice));
    all.extend(bench_unary_f64("floor", &r.uniform_f64(n, -1e6, 1e6), reps, s64::floor, s64::floor_slice));
    all.extend(bench_unary_f64("ceil", &r.uniform_f64(n, -1e6, 1e6), reps, s64::ceil, s64::ceil_slice));
    all.extend(bench_unary_f64("trunc", &r.uniform_f64(n, -1e6, 1e6), reps, s64::trunc, s64::trunc_slice));
    all.extend(bench_unary_f64(
        "round_ties_even",
        &r.uniform_f64(n, -1e6, 1e6),
        reps,
        s64::round_ties_even,
        s64::round_ties_even_slice,
    ));
    let a64 = r.uniform_f64(n, -1e100, 1e100);
    let b64 = r.uniform_f64(n, -1e100, 1e100);
    let c64 = r.uniform_f64(n, -1e100, 1e100);
    all.extend(bench_binary_f64("max", &a64, &b64, reps, s64::max, s64::max_slice));
    all.extend(bench_binary_f64("min", &a64, &b64, reps, s64::min, s64::min_slice));
    all.extend(bench_ternary_f64("mul_add", &a64, &b64, &c64, reps, s64::mul_add, s64::mul_add_slice));

    let s_a64 = r.uniform_f64(n, -10.0, 10.0);
    let s_b64 = r.uniform_f64(n, -10.0, 10.0);
    assert_eq!(scalar_sum_f64(&s_a64).to_bits(), s64::sum_slice(&s_a64).to_bits(), "f64/sum bit mismatch");
    all.extend(paired_reps(
        "f64",
        "sum",
        n,
        reps,
        || {
            black_box(scalar_sum_f64(black_box(&s_a64)));
        },
        || {
            black_box(s64::sum_slice(black_box(&s_a64)));
        },
    ));
    assert_eq!(
        scalar_dot_f64(&s_a64, &s_b64).to_bits(),
        s64::dot_slice(&s_a64, &s_b64).to_bits(),
        "f64/dot bit mismatch"
    );
    all.extend(paired_reps(
        "f64",
        "dot",
        n,
        reps,
        || {
            black_box(scalar_dot_f64(black_box(&s_a64), black_box(&s_b64)));
        },
        || {
            black_box(s64::dot_slice(black_box(&s_a64), black_box(&s_b64)));
        },
    ));

    // f32 — all 15 public slice functions
    all.extend(bench_unary_f32("exp", &r.uniform_f32(n, -80.0, 80.0), reps, s32::exp, s32::exp_slice));
    all.extend(bench_unary_f32("ln", &r.log_uniform_f32(n, -30.0, 30.0), reps, s32::ln, s32::ln_slice));
    all.extend(bench_unary_f32("sqrt", &r.uniform_f32(n, 0.0, 1e30), reps, s32::sqrt, s32::sqrt_slice));
    all.extend(bench_unary_f32("tanh", &r.uniform_f32(n, -12.0, 12.0), reps, s32::tanh, s32::tanh_slice));
    all.extend(bench_unary_f32("sin", &r.uniform_f32(n, -0.78, 0.78), reps, s32::sin, s32::sin_slice));
    all.extend(bench_unary_f32("cos", &r.uniform_f32(n, -0.78, 0.78), reps, s32::cos, s32::cos_slice));
    all.extend(bench_unary_f32("floor", &r.uniform_f32(n, -1e6, 1e6), reps, s32::floor, s32::floor_slice));
    all.extend(bench_unary_f32("ceil", &r.uniform_f32(n, -1e6, 1e6), reps, s32::ceil, s32::ceil_slice));
    all.extend(bench_unary_f32("trunc", &r.uniform_f32(n, -1e6, 1e6), reps, s32::trunc, s32::trunc_slice));
    all.extend(bench_unary_f32(
        "round_ties_even",
        &r.uniform_f32(n, -1e6, 1e6),
        reps,
        s32::round_ties_even,
        s32::round_ties_even_slice,
    ));
    let a32 = r.uniform_f32(n, -1e15, 1e15);
    let b32 = r.uniform_f32(n, -1e15, 1e15);
    let c32 = r.uniform_f32(n, -1e15, 1e15);
    all.extend(bench_binary_f32("max", &a32, &b32, reps, s32::max, s32::max_slice));
    all.extend(bench_binary_f32("min", &a32, &b32, reps, s32::min, s32::min_slice));
    all.extend(bench_ternary_f32("mul_add", &a32, &b32, &c32, reps, s32::mul_add, s32::mul_add_slice));

    let s_a32 = r.uniform_f32(n, -10.0, 10.0);
    let s_b32 = r.uniform_f32(n, -10.0, 10.0);
    assert_eq!(scalar_sum_f32(&s_a32).to_bits(), s32::sum_slice(&s_a32).to_bits(), "f32/sum bit mismatch");
    all.extend(paired_reps(
        "f32",
        "sum",
        n,
        reps,
        || {
            black_box(scalar_sum_f32(black_box(&s_a32)));
        },
        || {
            black_box(s32::sum_slice(black_box(&s_a32)));
        },
    ));
    assert_eq!(
        scalar_dot_f32(&s_a32, &s_b32).to_bits(),
        s32::dot_slice(&s_a32, &s_b32).to_bits(),
        "f32/dot bit mismatch"
    );
    all.extend(paired_reps(
        "f32",
        "dot",
        n,
        reps,
        || {
            black_box(scalar_dot_f32(black_box(&s_a32), black_box(&s_b32)));
        },
        || {
            black_box(s32::dot_slice(black_box(&s_a32), black_box(&s_b32)));
        },
    ));

    let rustc = command_output("rustc", &["-V"]);
    let cpu = cpu_model();
    let lanes = if cfg!(feature = "lanes-avx512") {
        "lanes-avx512"
    } else if cfg!(feature = "lanes-avx2") {
        "lanes-avx2"
    } else {
        "scalar-only"
    };
    let mut tsv = String::new();
    let _ = writeln!(tsv, "# benchmark: trame::math f64 and f32 slice SIMD vs scalar (bit-equal verified)");
    let _ = writeln!(tsv, "# cpu: {cpu}");
    let _ = writeln!(tsv, "# rustc: {rustc}");
    let _ = writeln!(tsv, "# target: {}-{}", std::env::consts::ARCH, std::env::consts::OS);
    let _ = writeln!(tsv, "# lanes: {lanes}");
    let _ = writeln!(tsv, "# n: {n}");
    let _ = writeln!(tsv, "# reps: {reps}");
    let _ = writeln!(tsv, "# warmups: {WARMUPS}");
    let _ = writeln!(tsv, "# seed: {SEED:#018x}");
    let _ = writeln!(tsv, "dtype\tfunction\trep\tn\tscalar_ns_per_elem\tsimd_ns_per_elem\tspeedup");
    for s in &all {
        let _ = writeln!(
            tsv,
            "{}\t{}\t{}\t{}\t{:.6}\t{:.6}\t{:.6}",
            s.dtype,
            s.name,
            s.rep,
            s.n,
            s.scalar_ns,
            s.simd_ns,
            s.scalar_ns / s.simd_ns
        );
    }

    if let Some(path) = raw_path {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent dir");
        }
        std::fs::write(&path, &tsv).expect("write raw tsv");
        eprintln!(
            "math_bench: wrote {} rows ({} functions x {} reps) to {}",
            all.len(),
            all.len() / reps,
            reps,
            path.display()
        );
    } else {
        print!("{tsv}");
    }
}
