//! The runtime of `parallel!` (INTERFACE.md 5.4), shared by every backend. It runs the items in one
//! thread. That is a valid schedule: keys are independent, and the items of one key run in input
//! order.
//!
//! It works on the data in place and allocates nothing. A keyed fold checks the keys and folds the
//! items in one pass over 256-item blocks: each block's keys are read into a stack array (bounds-
//! checked, contiguous runs found) while the block is in cache, then the block runs, so a key is
//! evaluated once. A bad key aborts after the blocks before its own have run. The positional form
//! (`key = index`, kappa(i, x) = i) has no key to evaluate: `items.len() <= slots.len()` is the whole
//! check, and item i folds into slot i, disjoint by construction.

// The runtime of workers is worker.rs; its items are re-exported here so every runtime entry is
// `trame::__rt::...`, as the driver's effects.txt names it.
pub use crate::cells::{MAX_OWNED, Owning, Tags, owns};
pub use crate::sched::{POOL, Weight};
pub use crate::worker::{State, StepInfo};

/// Whether the selected backend follows the scheduler's choice exactly (`Backend::EXACT`). Conformance
/// tests read it to decide how a trace is replayed.
pub const EXACT: bool = <crate::backend::Selected as crate::backend::Backend>::EXACT;

/// How many topologies one process can launch (`Backend::RUNS_PER_PROCESS`). A test that loops over seeds
/// takes at most this many.
pub const RUNS_PER_PROCESS: usize = <crate::backend::Selected as crate::backend::Backend>::RUNS_PER_PROCESS;

/// Whether a frame of type `ty` is available to this worker. `#[trame::state]` calls it.
pub fn offered(ty: core::any::TypeId) -> bool {
    use crate::backend::Backend;
    crate::backend::Selected::worker_offer(ty)
}

/// The fold an item's kind runs (INTERFACE.md 5.4): the type of its inputs, and the fold itself.
/// `#[trame::item]` implements it on the item's hidden `__trame_kind_f`: a keyed item (`key = <expr>`)
/// folds through the hidden key fn, a positional item (`key = index`, kappa(i, x) = i) folds item i
/// into slot i. `parallel!` reaches the fold through `dispatch`, so the kind chooses the fold at
/// compile time. Not for direct use.
pub trait Kind {
    /// The type of one input: the item function's first parameter is `&Input`.
    type Input;
    /// The fold over `items` into `slots`, with `f` as the item function.
    fn fold<S, C, F>(&self, f: F, cx: &C, items: &[Self::Input], slots: &mut [S])
    where
        F: Fn(&Self::Input, &mut S, &C);
}

/// The entry `parallel!` expands to (INTERFACE.md 5.4): the fold of the item's kind, chosen at
/// compile time. Not for direct use; the driver reads the call as the Parallel effect
/// (crates/driver/lists/effects.txt).
pub fn dispatch<Mk, S, C, F>(kind: &Mk, f: F, cx: &C, items: &[Mk::Input], slots: &mut [S])
where
    Mk: Kind,
    F: Fn(&Mk::Input, &mut S, &C),
{
    kind.fold(f, cx, items, slots);
}

/// `parallel!` (INTERFACE.md 5.4), keyed: for each key `k`, fold the items whose key is `k` into
/// `slots[k]`, in input order. The check and the fold share one pass over 256-item blocks, so a key
/// is evaluated once and a bad key aborts after the blocks before its own have run (INTERFACE.md
/// 5.4, Parallel effect). Delegates execution to `Backend::worker_parallel`.
pub fn parallel<I, S, C, K, F>(key: K, f: F, cx: &C, items: &[I], slots: &mut [S])
where
    K: Fn(&I) -> usize,
    F: Fn(&I, &mut S, &C),
{
    <crate::backend::Selected as crate::backend::Backend>::worker_parallel(key, f, cx, items, slots);
}

/// `parallel!` (INTERFACE.md 5.4), positional (`key = index`, kappa(i, x) = i): item i folds into
/// slot i. `items.len() <= slots.len()` is the whole precondition, checked once before any item runs,
/// and the fold is a zip of `items` and `slots[..items.len()]`, so the slots are disjoint by
/// construction: no key function, no bounds pass, no contiguity pass. Delegates execution to
/// `Backend::worker_parallel_positional`.
pub fn parallel_positional<I, S, C, F>(f: F, cx: &C, items: &[I], slots: &mut [S])
where
    F: Fn(&I, &mut S, &C),
{
    let n = items.len();
    // Checked once, before any item runs (INTERFACE.md 5.4): the positional fold needs no key pass.
    assert!(
        n <= slots.len(),
        "trame: parallel!: {n} items, but {} slots: item i folds into slot i, so there must not be more items than slots, as x[i] needs. No item ran.",
        slots.len()
    );
    <crate::backend::Selected as crate::backend::Backend>::worker_parallel_positional(f, cx, items, slots);
}

/// The block size of the fused check-and-fold pass: one block's items and keys stay in L1 while the
/// block is checked and run.
const BLOCK: usize = 256;

/// CPU dispatch for `Backend::worker_parallel`: the fused check-and-fold pass over 256-item blocks.
/// Each block's keys are read once into a stack array, bounds-checked as they are read
/// (INTERFACE.md 5.4, Parallel effect); contiguous runs of 8 or more items of the block fold through
/// `run_contiguous`, which proves non-aliasing (`ks[i + j] == b + j`) so LLVM auto-vectorizes `f` over
/// disjoint `&mut S` slices (AVX2/AVX-512 instructions when the lane feature is enabled, without FMA
/// contraction); everything else folds in input order. A key is evaluated once per item.
pub(crate) fn dispatch_cpu<I, S, C, K, F>(key: K, f: F, cx: &C, items: &[I], slots: &mut [S])
where
    K: Fn(&I) -> usize,
    F: Fn(&I, &mut S, &C),
{
    let n_slots = slots.len();
    for block in items.chunks(BLOCK) {
        // The keys of the block, checked as they are read: a bad key aborts after earlier blocks ran.
        let mut ks = [0_usize; BLOCK];
        for (out, item) in ks.iter_mut().zip(block) {
            let k = key(item);
            assert!(
                k < n_slots,
                "trame: parallel!: an item has key {k}, but there are {n_slots} slots; a key must be below the slot count, as x[i] is. The items of the blocks before this one ran."
            );
            *out = k;
        }
        let ks = &ks[..block.len()];
        // Contiguous non-aliasing runs fold through `run_contiguous`; conflicting spans run in input order.
        let mut i = 0;
        while i < ks.len() {
            let b = ks[i];
            let mut run = 1;
            while i + run < ks.len() && ks[i + run] == b + run {
                run += 1;
            }
            if run >= 8 {
                run_contiguous(&f, cx, &block[i..i + run], &mut slots[b..b + run]);
                i += run;
            } else {
                for (item, &k) in block[i..i + run].iter().zip(&ks[i..i + run]) {
                    f(item, &mut slots[k], cx);
                }
                i += run;
            }
        }
    }
}

/// CPU dispatch for `Backend::worker_parallel_positional`: item i folds into slot i, so `items` and
/// `slots[..items.len()]` are disjoint by construction and the fold is one contiguous run through
/// `run_contiguous`.
pub(crate) fn dispatch_positional<I, S, C, F>(f: F, cx: &C, items: &[I], slots: &mut [S])
where
    F: Fn(&I, &mut S, &C),
{
    let n = items.len();
    if n > 0 {
        run_contiguous(&f, cx, items, &mut slots[..n]);
    }
}

#[inline]
fn run_contiguous<I, S, C, F>(f: &F, cx: &C, items: &[I], slots: &mut [S])
where
    F: Fn(&I, &mut S, &C),
{
    debug_assert_eq!(items.len(), slots.len());
    #[cfg(all(target_arch = "x86_64", feature = "lanes-avx512"))]
    if crate::math::lanes::avx512::has_avx512() {
        // SAFETY: CPU feature AVX-512 (F, BW, DQ, VL) + OSXSAVE checked by `has_avx512()` (CONTRACT.md R1).
        unsafe {
            run_contiguous_avx512(f, cx, items, slots);
        }
        return;
    }
    #[cfg(all(target_arch = "x86_64", feature = "lanes-avx2"))]
    if crate::math::lanes::avx2::has_avx2_fma() {
        // SAFETY: CPU feature AVX2 + OSXSAVE checked by `has_avx2_fma()` (CONTRACT.md R1).
        unsafe {
            run_contiguous_avx2(f, cx, items, slots);
        }
        return;
    }
    for (item, slot) in items.iter().zip(slots.iter_mut()) {
        f(item, slot, cx);
    }
}

/// Non-aliasing contiguous map under AVX2 (no FMA feature enabled here, so LLVM cannot contract
/// `a * b + c` into an FMA and break IEEE 754 bit-identity; INTERFACE.md Requirement (Floating point)).
///
/// # Safety
/// The CPU supports AVX2 with OS YMM state saving (CONTRACT.md R1).
#[cfg(all(target_arch = "x86_64", feature = "lanes-avx2"))]
#[target_feature(enable = "avx2")]
unsafe fn run_contiguous_avx2<I, S, C, F>(f: &F, cx: &C, items: &[I], slots: &mut [S])
where
    F: Fn(&I, &mut S, &C),
{
    for (item, slot) in items.iter().zip(slots.iter_mut()) {
        f(item, slot, cx);
    }
}

/// Non-aliasing contiguous map under AVX-512 F/BW/DQ/VL (no FMA contraction).
///
/// # Safety
/// The CPU supports AVX-512 F, BW, DQ, VL with OS ZMM state saving (CONTRACT.md R1).
#[cfg(all(target_arch = "x86_64", feature = "lanes-avx512"))]
#[target_feature(enable = "avx512f,avx512dq,avx512bw,avx512vl")]
unsafe fn run_contiguous_avx512<I, S, C, F>(f: &F, cx: &C, items: &[I], slots: &mut [S])
where
    F: Fn(&I, &mut S, &C),
{
    for (item, slot) in items.iter().zip(slots.iter_mut()) {
        f(item, slot, cx);
    }
}

// The lane sub-backends (features `lanes-avx2`, `lanes-avx512`; lane.rs). Nothing calls them yet: `parallel!`
// still expands to the scalar fold above. They are declared here, after the runtime, so the runtime's own items
// are the same with or without a lane feature.
#[cfg(feature = "lanes-avx2")]
pub mod avx2;
#[cfg(feature = "lanes-avx512")]
pub mod avx512;
#[cfg(any(feature = "lanes-avx2", feature = "lanes-avx512"))]
pub mod lane;
