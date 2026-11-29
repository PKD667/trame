//! Paired benchmark: `trame::parallel!` and a hand-vectorized AVX2 kernel against the plain scalar
//! fold, over eleven `#[trame::item]`-shaped workloads at `N = 1 << 18` f32 slots: the five keyed
//! `_ident` workloads, the positional form (`key = index`) of the same five, and a keyed permuted fold.
//!
//! Three variants per workload, all computing the same item body:
//!   * `scalar_ref`: the plain indirect loop `for item in items { f(item, &mut slots[key(item)], cx) }`;
//!   * `parallel_macro`: the real `trame::parallel!`, through `Backend::worker_parallel` or
//!     `Backend::worker_parallel_positional` (`__rt::dispatch_cpu` checks and folds in one pass over
//!     256-item blocks, the contiguous runs under the `lanes-avx2` feature, so LLVM auto-vectorizes the
//!     item body over the disjoint slot window; the positional form reads no key at all);
//!   * `explicit_simd`: a hand-written AVX2 kernel of the same body, one lane operation per scalar
//!     operation in the scalar's order and no FMA anywhere: the ceiling a below-rustc vector lowering
//!     could reach.
//!
//! Every variant is verified bit-for-bit against the scalar reference (`.to_bits()`) before any
//! timing, and again after every timed repetition. The kernels read a staged contiguous operand
//! array (`xs`, `ws`): what a vector lowering of an item body would see for a contiguous-key window.
//!
//! Usage:
//!   RUSTFLAGS="--cfg trame_checked" cargo run --release --no-default-features \
//!     --features <backend>,lanes-avx2 --example parallel_bench -- [--raw PATH]
//!
//! The raw file is paired per-repetition samples in ns per element with provenance comments, for
//! `check/math/analyze_parallel.R`.
#![allow(unsafe_op_in_unsafe_fn)] // each kernel is one `target_feature` region; its precondition is on the caller

use std::fmt::Write as _;
use std::hint::black_box;
use std::path::PathBuf;
use std::time::Instant;

use core::arch::x86_64::*;
use trame::math::f32 as m32;

const SEED: u64 = 0x9E37_79B9_7F4A_7C15;
const N: usize = 1 << 18;
const REPS: usize = 15;
const WARMUPS: usize = 2;
const ALPHA: f32 = 0.707_106_78;
const BETA: f32 = 1.414_213_54;
// Horner degree 6, evaluated exactly as written (no reassociation): `p = c6; p = p*x + c5; ...`
const POLY: [f32; 7] = [1.5, -2.25, 0.125, 3.0, -0.0625, 0.5, 0.031_25];

// ---------------------------------------------------------------------------------------------
// The item shape

/// One item: its key (`i`), its payload `x`, and a second operand `w`.
#[derive(Clone, Copy)]
struct Elem {
    i: u32,
    x: f32,
    w: f32,
}

/// Horner evaluation of `POLY` at `x`, in the written order.
#[inline]
fn horner(x: f32) -> f32 {
    let mut p = POLY[6];
    for &c in POLY.iter().rev().skip(1) {
        p = p * x + c;
    }
    p
}

// The item functions. `#[trame::item]` keeps the body unchanged and generates the key function
// `__trame_key_*` that `parallel!` reads; `key = index` is the positional form, which reads no key at
// all. The scalar reference folds the same bodies.

fn axpy_body(e: &Elem, slot: &mut f32, _cx: &()) {
    *slot += ALPHA * e.x + e.w;
}

fn axpy_sel_body(e: &Elem, slot: &mut f32, _cx: &()) {
    *slot += if e.x > 0.0 { ALPHA * e.x + e.w } else { BETA * e.x + e.w };
}

#[trame::item(key = e.i as usize)]
fn axpy_ident(e: &Elem, slot: &mut f32, cx: &()) {
    axpy_body(e, slot, cx);
}

#[trame::item(key = e.i as usize)]
fn axpy_sel_ident(e: &Elem, slot: &mut f32, cx: &()) {
    axpy_sel_body(e, slot, cx);
}

#[trame::item(key = e.i as usize)]
fn poly_ident(e: &Elem, slot: &mut f32, _cx: &()) {
    *slot += horner(e.x);
}

#[trame::item(key = e.i as usize)]
fn sqrt_ident(e: &Elem, slot: &mut f32, _cx: &()) {
    *slot += f32::sqrt(e.x);
}

#[trame::item(key = e.i as usize)]
fn exp_ident(e: &Elem, slot: &mut f32, _cx: &()) {
    *slot += m32::exp(e.x);
}

// The positional items: `key = index`, kappa(i, x) = i. The same bodies, folded without a key function.

#[trame::item(key = index)]
fn axpy_ident_pos(e: &Elem, slot: &mut f32, cx: &()) {
    axpy_body(e, slot, cx);
}

#[trame::item(key = index)]
fn axpy_sel_ident_pos(e: &Elem, slot: &mut f32, cx: &()) {
    axpy_sel_body(e, slot, cx);
}

#[trame::item(key = index)]
fn poly_ident_pos(e: &Elem, slot: &mut f32, _cx: &()) {
    *slot += horner(e.x);
}

#[trame::item(key = index)]
fn sqrt_ident_pos(e: &Elem, slot: &mut f32, _cx: &()) {
    *slot += f32::sqrt(e.x);
}

#[trame::item(key = index)]
fn exp_ident_pos(e: &Elem, slot: &mut f32, _cx: &()) {
    *slot += m32::exp(e.x);
}

// The scalar reference: the plain indirect loop, one key lookup and one slot store per item. A
// compiler cannot vectorize it: the slot address depends on the item.

fn axpy_ident_scalar(items: &[Elem], slots: &mut [f32], cx: &()) {
    for item in items {
        axpy_body(item, &mut slots[item.i as usize], cx);
    }
}

fn axpy_sel_ident_scalar(items: &[Elem], slots: &mut [f32], cx: &()) {
    for item in items {
        axpy_sel_body(item, &mut slots[item.i as usize], cx);
    }
}

fn poly_ident_scalar(items: &[Elem], slots: &mut [f32], cx: &()) {
    for item in items {
        poly_ident(item, &mut slots[item.i as usize], cx);
    }
}

fn sqrt_ident_scalar(items: &[Elem], slots: &mut [f32], cx: &()) {
    for item in items {
        sqrt_ident(item, &mut slots[item.i as usize], cx);
    }
}

fn exp_ident_scalar(items: &[Elem], slots: &mut [f32], cx: &()) {
    for item in items {
        exp_ident(item, &mut slots[item.i as usize], cx);
    }
}

fn axpy_perm_scalar(items: &[Elem], slots: &mut [f32], cx: &()) {
    for item in items {
        axpy_body(item, &mut slots[item.i as usize], cx);
    }
}

// The `parallel!` dispatch: the real macro, the real runtime, the selected backend's
// `worker_parallel` (keyed) or `worker_parallel_positional` (`key = index`). Identity keys take the
// contiguous runs of the fused block pass; a random permutation key takes the general input-order
// path.

fn axpy_ident_par(items: &[Elem], slots: &mut [f32], cx: &()) {
    trame::parallel!(axpy_ident, cx, items, slots);
}

fn axpy_ident_positional_par(items: &[Elem], slots: &mut [f32], cx: &()) {
    trame::parallel!(axpy_ident_pos, cx, items, slots);
}

fn axpy_sel_ident_positional_par(items: &[Elem], slots: &mut [f32], cx: &()) {
    trame::parallel!(axpy_sel_ident_pos, cx, items, slots);
}

fn poly_ident_positional_par(items: &[Elem], slots: &mut [f32], cx: &()) {
    trame::parallel!(poly_ident_pos, cx, items, slots);
}

fn sqrt_ident_positional_par(items: &[Elem], slots: &mut [f32], cx: &()) {
    trame::parallel!(sqrt_ident_pos, cx, items, slots);
}

fn exp_ident_positional_par(items: &[Elem], slots: &mut [f32], cx: &()) {
    trame::parallel!(exp_ident_pos, cx, items, slots);
}

fn axpy_sel_ident_par(items: &[Elem], slots: &mut [f32], cx: &()) {
    trame::parallel!(axpy_sel_ident, cx, items, slots);
}

fn poly_ident_par(items: &[Elem], slots: &mut [f32], cx: &()) {
    trame::parallel!(poly_ident, cx, items, slots);
}

fn sqrt_ident_par(items: &[Elem], slots: &mut [f32], cx: &()) {
    trame::parallel!(sqrt_ident, cx, items, slots);
}

fn exp_ident_par(items: &[Elem], slots: &mut [f32], cx: &()) {
    trame::parallel!(exp_ident, cx, items, slots);
}

fn axpy_perm_par(items: &[Elem], slots: &mut [f32], cx: &()) {
    trame::parallel!(axpy_ident, cx, items, slots);
}

// ---------------------------------------------------------------------------------------------
// Hand-vectorized kernels (the explicit AVX2 ceiling)
//
// One lane operation per scalar operation, in the scalar's order; no FMA instruction anywhere (a
// fused multiply-add would round once instead of twice and change the bits). `sqrt` is one `vsqrt`
// per lane, IEEE exact; `exp` is `trame::math::f32::exp_slice`, bit-identical to `trame::math::f32::exp`.

/// Whether this CPU runs AVX2 with the OS saving YMM state. The kernels below are `unsafe fn` on it.
fn has_avx2() -> bool {
    cfg!(target_arch = "x86_64") && std::arch::is_x86_feature_detected!("avx2")
}

/// `slots[i] += ALPHA * xs[i] + ws[i]`, contiguous-key window, one vector per 8 slots.
///
/// # Safety
/// The CPU supports AVX2 with OS YMM state saving (CONTRACT.md R1); the caller checked `has_avx2()`.
#[target_feature(enable = "avx2")]
unsafe fn axpy_ident_simd(_keys: &[u32], xs: &[f32], ws: &[f32], slots: &mut [f32]) {
    let a = _mm256_set1_ps(ALPHA);
    for ((s, x), w) in slots.chunks_exact_mut(8).zip(xs.chunks_exact(8)).zip(ws.chunks_exact(8)) {
        let r = _mm256_add_ps(
            _mm256_add_ps(_mm256_mul_ps(a, _mm256_loadu_ps(x.as_ptr())), _mm256_loadu_ps(w.as_ptr())),
            _mm256_loadu_ps(s.as_ptr()),
        );
        _mm256_storeu_ps(s.as_mut_ptr(), r);
    }
}

/// `slots[i] += if xs[i] > 0 { ALPHA * xs[i] + ws[i] } else { BETA * xs[i] + ws[i] }`, as a
/// `vblendvps` select: both sides computed, the mask keeps one.
///
/// # Safety
/// The CPU supports AVX2 with OS YMM state saving (CONTRACT.md R1); the caller checked `has_avx2()`.
#[target_feature(enable = "avx2")]
unsafe fn axpy_sel_simd(_keys: &[u32], xs: &[f32], ws: &[f32], slots: &mut [f32]) {
    let a = _mm256_set1_ps(ALPHA);
    let b = _mm256_set1_ps(BETA);
    let zero = _mm256_setzero_ps();
    for ((s, x), w) in slots.chunks_exact_mut(8).zip(xs.chunks_exact(8)).zip(ws.chunks_exact(8)) {
        let xv = _mm256_loadu_ps(x.as_ptr());
        let wv = _mm256_loadu_ps(w.as_ptr());
        let t = _mm256_add_ps(_mm256_mul_ps(a, xv), wv);
        let f = _mm256_add_ps(_mm256_mul_ps(b, xv), wv);
        let sel = _mm256_cmp_ps(xv, zero, _CMP_GT_OS);
        let r = _mm256_add_ps(_mm256_blendv_ps(f, t, sel), _mm256_loadu_ps(s.as_ptr()));
        _mm256_storeu_ps(s.as_mut_ptr(), r);
    }
}

/// `slots[i] += horner(xs[i])`, Horner unrolled over the lanes in the scalar's order.
///
/// # Safety
/// The CPU supports AVX2 with OS YMM state saving (CONTRACT.md R1); the caller checked `has_avx2()`.
#[target_feature(enable = "avx2")]
unsafe fn poly_simd(_keys: &[u32], xs: &[f32], ws: &[f32], slots: &mut [f32]) {
    for ((s, x), _w) in slots.chunks_exact_mut(8).zip(xs.chunks_exact(8)).zip(ws.chunks_exact(8)) {
        let xv = _mm256_loadu_ps(x.as_ptr());
        let mut p = _mm256_set1_ps(POLY[6]);
        for &c in POLY.iter().rev().skip(1) {
            p = _mm256_add_ps(_mm256_mul_ps(p, xv), _mm256_set1_ps(c));
        }
        _mm256_storeu_ps(s.as_mut_ptr(), _mm256_add_ps(p, _mm256_loadu_ps(s.as_ptr())));
    }
}

/// `slots[i] += xs[i].sqrt()`: one `vsqrtps` per 8 lanes, IEEE exact, so bit-identical to the scalar.
///
/// # Safety
/// The CPU supports AVX2 with OS YMM state saving (CONTRACT.md R1); the caller checked `has_avx2()`.
#[target_feature(enable = "avx2")]
unsafe fn sqrt_simd(_keys: &[u32], xs: &[f32], _ws: &[f32], slots: &mut [f32]) {
    for (s, x) in slots.chunks_exact_mut(8).zip(xs.chunks_exact(8)) {
        let r = _mm256_add_ps(_mm256_sqrt_ps(_mm256_loadu_ps(x.as_ptr())), _mm256_loadu_ps(s.as_ptr()));
        _mm256_storeu_ps(s.as_mut_ptr(), r);
    }
}

/// `slots[i] += exp(xs[i])` through `trame::math::f32::exp_slice` (bit-identical to the scalar), then
/// one vector add per 8 slots.
///
/// # Safety
/// The CPU supports AVX2 with OS YMM state saving (CONTRACT.md R1); the caller checked `has_avx2()`.
#[target_feature(enable = "avx2")]
unsafe fn exp_simd(_keys: &[u32], xs: &[f32], _ws: &[f32], slots: &mut [f32]) {
    for (s, x) in slots.chunks_exact_mut(8).zip(xs.chunks_exact(8)) {
        let mut t = [0.0f32; 8];
        m32::exp_slice(x, &mut t);
        let r = _mm256_add_ps(_mm256_loadu_ps(t.as_ptr()), _mm256_loadu_ps(s.as_ptr()));
        _mm256_storeu_ps(s.as_mut_ptr(), r);
    }
}

/// `slots[key[i]] += ALPHA * xs[i] + ws[i]` for a random permutation key: the arithmetic is
/// vectorized, the stores scatter one slot per lane (AVX2 has no f32 scatter; that needs AVX-512F).
///
/// # Safety
/// The CPU supports AVX2 with OS YMM state saving (CONTRACT.md R1); the caller checked `has_avx2()`.
#[target_feature(enable = "avx2")]
unsafe fn axpy_perm_simd(keys: &[u32], xs: &[f32], ws: &[f32], slots: &mut [f32]) {
    let a = _mm256_set1_ps(ALPHA);
    for i in (0..keys.len()).step_by(8) {
        let xv = _mm256_loadu_ps(xs[i..].as_ptr());
        let wv = _mm256_loadu_ps(ws[i..].as_ptr());
        let c = _mm256_add_ps(_mm256_mul_ps(a, xv), wv);
        let mut t = [0.0f32; 8];
        _mm256_storeu_ps(t.as_mut_ptr(), c);
        for (j, &k) in keys[i..i + 8].iter().enumerate() {
            slots[k as usize] += t[j];
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The cases and the paired timing loop

struct Case {
    name: &'static str,
    items: Vec<Elem>, // key + x + w, input order
    keys: Vec<u32>,   // the keys in input order
    xs: Vec<f32>,     // staged contiguous x (the operand array a vector lowering sees)
    ws: Vec<f32>,     // staged contiguous w
    scalar: fn(&[Elem], &mut [f32], &()),
    par: fn(&[Elem], &mut [f32], &()),
    simd: unsafe fn(&[u32], &[f32], &[f32], &mut [f32]),
}

struct Row {
    name: &'static str,
    rep: usize,
    n: usize,
    scalar_ns: f64,
    parallel_ns: f64,
    explicit_ns: f64,
}

/// Bit-for-bit equality of the slot vectors, with the index on failure.
fn same_bits(what: &str, want: &[f32], got: &[f32]) {
    assert_eq!(want.len(), got.len(), "{what}: length mismatch");
    for (i, (w, g)) in want.iter().zip(got).enumerate() {
        assert_eq!(
            w.to_bits(),
            g.to_bits(),
            "{what}: bit mismatch at {i}: scalar={w:?} ({:#010x}) got={g:?} ({:#010x})",
            w.to_bits(),
            g.to_bits()
        );
    }
}

fn time_run<F: FnOnce()>(f: F, n: usize) -> f64 {
    let t = Instant::now();
    f();
    t.elapsed().as_secs_f64() * 1e9 / n as f64
}

fn bench_case(case: &Case) -> Vec<Row> {
    let n = case.items.len();
    assert!(n % 8 == 0, "{}: n = {n} is not a multiple of the 8-lane vector", case.name);
    assert!(has_avx2(), "{}: this benchmark needs an AVX2 CPU", case.name);

    // Verify bit-identity against the scalar reference BEFORE any timing.
    let mut want = vec![0.0f32; n];
    (case.scalar)(&case.items, &mut want, &());
    let mut got = vec![0.0f32; n];
    (case.par)(&case.items, &mut got, &());
    same_bits(&format!("{}/parallel_macro", case.name), &want, &got);
    got.fill(0.0);
    // SAFETY: has_avx2() checked above; the OS saves YMM state (CONTRACT.md R1).
    unsafe { (case.simd)(&case.keys, &case.xs, &case.ws, &mut got) };
    same_bits(&format!("{}/explicit_simd", case.name), &want, &got);

    // Warmups (a scratch buffer; its contents are garbage and never read).
    let mut warm = vec![0.0f32; n];
    for _ in 0..WARMUPS {
        (case.scalar)(&case.items, &mut warm, &());
        (case.par)(&case.items, &mut warm, &());
        // SAFETY: has_avx2() checked above; the OS saves YMM state (CONTRACT.md R1).
        unsafe { (case.simd)(&case.keys, &case.xs, &case.ws, &mut warm) };
    }

    // Timed repetitions, alternating the run order by repetition parity.
    let mut buf_s = vec![0.0f32; n];
    let mut buf_p = vec![0.0f32; n];
    let mut buf_x = vec![0.0f32; n];
    let mut rows = Vec::with_capacity(REPS);
    for rep in 1..=REPS {
        buf_s.fill(0.0);
        buf_p.fill(0.0);
        buf_x.fill(0.0);
        let (scalar_ns, parallel_ns, explicit_ns) = if rep % 2 == 1 {
            let s = time_run(|| (case.scalar)(black_box(&case.items), &mut buf_s, &()), n);
            let p = time_run(|| (case.par)(black_box(&case.items), &mut buf_p, &()), n);
            // SAFETY: has_avx2() checked above; the OS saves YMM state (CONTRACT.md R1).
            let x = time_run(
                || unsafe { (case.simd)(&case.keys, black_box(&case.xs), black_box(&case.ws), &mut buf_x) },
                n,
            );
            (s, p, x)
        } else {
            // SAFETY: has_avx2() checked above; the OS saves YMM state (CONTRACT.md R1).
            let x = time_run(
                || unsafe { (case.simd)(&case.keys, black_box(&case.xs), black_box(&case.ws), &mut buf_x) },
                n,
            );
            let p = time_run(|| (case.par)(black_box(&case.items), &mut buf_p, &()), n);
            let s = time_run(|| (case.scalar)(black_box(&case.items), &mut buf_s, &()), n);
            (s, p, x)
        };
        // Re-verify every repetition, untimed.
        same_bits(&format!("{}/parallel_macro rep {rep}", case.name), &want, &buf_p);
        same_bits(&format!("{}/explicit_simd rep {rep}", case.name), &want, &buf_x);
        rows.push(Row { name: case.name, rep, n, scalar_ns, parallel_ns, explicit_ns });
    }
    rows
}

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

    fn unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 * (1.0 / 16_777_216.0)
    }

    fn uniform_f32(&mut self, n: usize, lo: f32, hi: f32) -> Vec<f32> {
        (0..n).map(|_| lo + (hi - lo) * self.unit()).collect()
    }

    fn permutation(&mut self, n: usize) -> Vec<u32> {
        let mut p: Vec<u32> = (0..n as u32).collect();
        for i in (1..n).rev() {
            let j = (self.next_u64() % (i as u64 + 1)) as usize;
            p.swap(i, j);
        }
        p
    }
}

fn command_output(prog: &str, args: &[&str]) -> String {
    match std::process::Command::new(prog).args(args).output() {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).trim().to_string(),
        _ => "unavailable".to_string(),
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

fn lanes() -> &'static str {
    if cfg!(feature = "lanes-avx512") {
        "lanes-avx512"
    } else if cfg!(feature = "lanes-avx2") {
        "lanes-avx2"
    } else {
        "none"
    }
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

fn add_case(
    cases: &mut Vec<Case>,
    name: &'static str,
    keys: Vec<u32>,
    xs: Vec<f32>,
    ws: Vec<f32>,
    scalar: fn(&[Elem], &mut [f32], &()),
    par: fn(&[Elem], &mut [f32], &()),
    simd: unsafe fn(&[u32], &[f32], &[f32], &mut [f32]),
) {
    let items: Vec<Elem> = keys.iter().zip(xs.iter().zip(ws.iter())).map(|(&i, (&x, &w))| Elem { i, x, w }).collect();
    cases.push(Case { name, items, keys, xs, ws, scalar, par, simd });
}

fn main() {
    let mut raw_path: Option<PathBuf> = None;
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--raw" => raw_path = Some(PathBuf::from(it.next().expect("--raw needs a path"))),
            other => panic!("parallel_bench: unknown option `{other}` (expected --raw PATH)"),
        }
    }

    let mut r = Rng(SEED);
    let xs = r.uniform_f32(N, -100.0, 100.0);
    let ws = r.uniform_f32(N, -1.0, 1.0);
    let xs_sqrt = r.uniform_f32(N, 0.0, 1e6);
    let xs_exp = r.uniform_f32(N, -80.0, 80.0);
    let perm = r.permutation(N);
    let ident: Vec<u32> = (0..N as u32).collect();

    let mut cases: Vec<Case> = Vec::new();
    let ws_ident = ws.clone();
    add_case(
        &mut cases,
        "axpy_ident",
        ident.clone(),
        xs.clone(),
        ws_ident.clone(),
        axpy_ident_scalar,
        axpy_ident_par,
        axpy_ident_simd,
    );
    add_case(
        &mut cases,
        "axpy_ident_positional",
        ident.clone(),
        xs.clone(),
        ws_ident.clone(),
        axpy_ident_scalar,
        axpy_ident_positional_par,
        axpy_ident_simd,
    );
    add_case(
        &mut cases,
        "axpy_sel_ident",
        ident.clone(),
        xs.clone(),
        ws.clone(),
        axpy_sel_ident_scalar,
        axpy_sel_ident_par,
        axpy_sel_simd,
    );
    add_case(
        &mut cases,
        "axpy_sel_ident_positional",
        ident.clone(),
        xs.clone(),
        ws,
        axpy_sel_ident_scalar,
        axpy_sel_ident_positional_par,
        axpy_sel_simd,
    );
    add_case(
        &mut cases,
        "poly_ident",
        ident.clone(),
        xs.clone(),
        ws_ident.clone(),
        poly_ident_scalar,
        poly_ident_par,
        poly_simd,
    );
    add_case(
        &mut cases,
        "poly_ident_positional",
        ident.clone(),
        xs.clone(),
        ws_ident.clone(),
        poly_ident_scalar,
        poly_ident_positional_par,
        poly_simd,
    );
    let zero = vec![0.0f32; N];
    add_case(
        &mut cases,
        "sqrt_ident",
        ident.clone(),
        xs_sqrt.clone(),
        zero.clone(),
        sqrt_ident_scalar,
        sqrt_ident_par,
        sqrt_simd,
    );
    add_case(
        &mut cases,
        "sqrt_ident_positional",
        ident.clone(),
        xs_sqrt,
        zero.clone(),
        sqrt_ident_scalar,
        sqrt_ident_positional_par,
        sqrt_simd,
    );
    add_case(
        &mut cases,
        "exp_ident",
        ident.clone(),
        xs_exp.clone(),
        zero.clone(),
        exp_ident_scalar,
        exp_ident_par,
        exp_simd,
    );
    add_case(
        &mut cases,
        "exp_ident_positional",
        ident,
        xs_exp,
        zero,
        exp_ident_scalar,
        exp_ident_positional_par,
        exp_simd,
    );
    add_case(&mut cases, "axpy_perm", perm, xs, ws_ident, axpy_perm_scalar, axpy_perm_par, axpy_perm_simd);

    let mut rows = Vec::new();
    for case in &cases {
        rows.extend(bench_case(case));
        let med = |f: fn(&Row) -> f64| median(rows[rows.len() - REPS..].iter().map(f).collect());
        println!(
            "{:>14}: scalar {:>7.3} ns/elem | parallel! {:>7.3} ({:>5.2}x) | explicit AVX2 {:>7.3} ({:>6.2}x)",
            case.name,
            med(|r: &Row| r.scalar_ns),
            med(|r: &Row| r.parallel_ns),
            med(|r: &Row| r.scalar_ns) / med(|r: &Row| r.parallel_ns),
            med(|r: &Row| r.explicit_ns),
            med(|r: &Row| r.scalar_ns) / med(|r: &Row| r.explicit_ns),
        );
    }

    let mut out = String::new();
    let _ = writeln!(
        out,
        "# benchmark: trame::parallel! dispatch vs scalar fold and explicit AVX2 (bit-identical verified)"
    );
    let _ = writeln!(out, "# cpu: {}", cpu_model());
    let _ = writeln!(out, "# rustc: {}", command_output("rustc", &["--version"]));
    let _ = writeln!(out, "# lanes: {}", lanes());
    let _ = writeln!(out, "# n: {N}");
    let _ = writeln!(out, "# reps: {REPS}");
    let _ = writeln!(out, "# seed: 0x{SEED:016x}");
    let _ = writeln!(out, "# times: ns per element; speedups are scalar_ns / variant_ns per repetition");
    let _ =
        writeln!(out, "workload\trep\tn\tscalar_ns\tparallel_ns\texplicit_simd_ns\tparallel_speedup\texplicit_speedup");
    for row in &rows {
        let _ = writeln!(
            out,
            "{}\t{}\t{}\t{:.4}\t{:.4}\t{:.4}\t{:.4}\t{:.4}",
            row.name,
            row.rep,
            row.n,
            row.scalar_ns,
            row.parallel_ns,
            row.explicit_ns,
            row.scalar_ns / row.parallel_ns,
            row.scalar_ns / row.explicit_ns,
        );
    }
    match raw_path {
        Some(p) => {
            std::fs::write(&p, &out).unwrap_or_else(|e| panic!("parallel_bench: cannot write {}: {e}", p.display()))
        }
        None => print!("{out}"),
    }
}
