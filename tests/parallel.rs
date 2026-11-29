//! `parallel!` (INTERFACE.md 5.4) against a reference fold. Needs `--cfg trame_checked`, as every use of
//! `parallel!` does: without it this file does not compile, by design.

use std::panic::{AssertUnwindSafe, catch_unwind};

/// One input: the slot it folds into, and its value.
#[derive(Clone, Copy)]
struct Work {
    key: u32,
    value: u64,
}

/// The shared context of the items.
struct Ctx {
    salt: u64,
}

const MUL: u64 = 1_000_003;

/// A fold that depends on the order of its inputs, so an out-of-order run changes the answer.
#[trame::item(key = x.key as usize)]
fn fold(x: &Work, slot: &mut u64, cx: &Ctx) {
    *slot = slot.wrapping_mul(MUL).wrapping_add(x.value ^ cx.salt);
}

/// A fixed-seed xorshift64: the same inputs on every run and every machine.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// The reference: for each slot, scan every input in order and fold the ones with its key. It
/// shares no code with the runtime's counting sort.
fn reference(items: &[Work], slots: &mut [u64], cx: &Ctx) {
    for (k, slot) in slots.iter_mut().enumerate() {
        for x in items {
            if x.key as usize == k {
                fold(x, slot, cx);
            }
        }
    }
}

#[test]
fn parallel_equals_the_reference_fold_on_1000_random_inputs() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut total_items = 0;
    for case in 0..(if cfg!(miri) { 20 } else { 1000 }) {
        let n_slots = 1 + rng.below(8) as usize;
        let n_items = rng.below(40) as usize;
        let items: Vec<Work> =
            (0..n_items).map(|_| Work { key: rng.below(n_slots as u64) as u32, value: rng.next() }).collect();
        let start: Vec<u64> = (0..n_slots).map(|_| rng.next()).collect();
        let cx = Ctx { salt: rng.next() };

        let mut want = start.clone();
        reference(&items, &mut want, &cx);
        let mut got = start;
        trame::parallel!(fold, &cx, &items, &mut got);
        assert_eq!(got, want, "case {case}: {n_items} items, {n_slots} slots");
        total_items += n_items;
    }
    assert!(
        total_items > if cfg!(miri) { 200 } else { 10_000 },
        "the cases exercised repeated keys: {total_items} items"
    );
}

#[test]
fn a_key_without_a_slot_aborts_before_any_item_runs() {
    let cx = Ctx { salt: 1 };
    // The first two inputs are valid and would change their slots if they ran.
    let items =
        [Work { key: 0, value: 5 }, Work { key: 1, value: 6 }, Work { key: 9, value: 7 }, Work { key: 0, value: 8 }];
    let mut slots = [10_u64, 20];
    let r = catch_unwind(AssertUnwindSafe(|| trame::parallel!(fold, &cx, &items, &mut slots)));
    let msg = r.expect_err("a key without a slot must abort");
    let msg = msg.downcast_ref::<String>().expect("a formatted message");
    assert!(msg.contains("key 9") && msg.contains("2 slots"), "the message names the key and the count: {msg}");
    assert_eq!(slots, [10, 20], "no slot changed");
}

#[test]
fn no_items_and_no_slots_is_an_empty_fold() {
    let cx = Ctx { salt: 1 };
    let items: [Work; 0] = [];
    let mut slots: [u64; 0] = [];
    trame::parallel!(fold, &cx, &items, &mut slots);
}

/// Items of one key run in input order: a fold of three values, in two orders, differs.
#[test]
fn items_of_one_key_run_in_input_order() {
    let cx = Ctx { salt: 0 };
    let items = [Work { key: 0, value: 1 }, Work { key: 0, value: 2 }, Work { key: 0, value: 3 }];
    let mut slots = [0_u64];
    trame::parallel!(fold, &cx, &items, &mut slots);
    let in_order = [1_u64, 2, 3].iter().fold(0_u64, |s, v| s.wrapping_mul(MUL).wrapping_add(*v));
    assert_eq!(slots, [in_order]);
}

/// A bad key beyond the first 256-item block aborts after the blocks before its own have run
/// (INTERFACE.md 5.4: the check and the fold share one pass in blocks).
#[test]
fn a_bad_key_beyond_the_first_block_aborts_after_the_earlier_blocks_ran() {
    let cx = Ctx { salt: 1 };
    let mut items: Vec<Work> = (0..600).map(|i| Work { key: (i % 2) as u32, value: i }).collect();
    items.push(Work { key: 2, value: 600 }); // no slot 2: aborts in the third block
    let mut slots = [0_u64, 0];
    let items = items; // the earlier blocks' inputs are valid
    let r = catch_unwind(AssertUnwindSafe(|| trame::parallel!(fold, &cx, &items, &mut slots)));
    r.expect_err("a key without a slot must abort");
    assert_ne!(slots, [0, 0], "the first two blocks folded before the abort");
}

/// The positional form (`key = index`, INTERFACE.md 5.4): item i folds into slot i.
#[trame::item(key = index)]
fn fold_positional(x: &Work, slot: &mut u64, cx: &Ctx) {
    fold(x, slot, cx);
}

/// A positional fold equals the keyed fold with key = position, bit for bit, on the same inputs.
#[test]
fn a_positional_fold_equals_the_keyed_fold_with_key_position() {
    let mut rng = Rng(0x0123_4567_89AB_CDEF);
    for _ in 0..100 {
        let n_items = 1 + rng.below(64) as usize;
        let n_slots = n_items + rng.below(8) as usize; // more slots than items is legal
        let items: Vec<Work> = (0..n_items).map(|i| Work { key: i as u32, value: rng.next() }).collect();
        let start: Vec<u64> = (0..n_slots).map(|_| rng.next()).collect();
        let cx = Ctx { salt: rng.next() };

        // The keyed fold, on the same inputs whose key is the position.
        let mut want = start.clone();
        trame::parallel!(fold, &cx, &items, &mut want);

        let mut got = start;
        trame::parallel!(fold_positional, &cx, &items, &mut got);
        assert_eq!(got, want, "{n_items} items, {n_slots} slots");
    }
}

/// A positional fold with more slots than items writes only the first `items.len()` slots.
#[test]
fn a_positional_fold_with_fewer_items_than_slots_leaves_the_tail_alone() {
    let cx = Ctx { salt: 3 };
    let items = [Work { key: 0, value: 10 }, Work { key: 1, value: 20 }];
    let mut slots = [7_u64, 7, 7, 7];
    trame::parallel!(fold_positional, &cx, &items, &mut slots);
    let mut want = [7_u64, 7, 7, 7];
    fold(&items[0], &mut want[0], &cx);
    fold(&items[1], &mut want[1], &cx);
    assert_eq!(slots, want);
}

/// More items than slots aborts the positional fold before any item runs (INTERFACE.md 5.4).
#[test]
fn more_positional_items_than_slots_aborts_before_any_item_runs() {
    let cx = Ctx { salt: 1 };
    let items = [Work { key: 0, value: 5 }, Work { key: 1, value: 6 }, Work { key: 2, value: 7 }];
    let mut slots = [7_u64, 7];
    let r = catch_unwind(AssertUnwindSafe(|| trame::parallel!(fold_positional, &cx, &items, &mut slots)));
    let msg = r.expect_err("more items than slots must abort");
    let msg = msg.downcast_ref::<String>().expect("a formatted message");
    assert!(msg.contains("3 items") && msg.contains("2 slots"), "the message names the counts: {msg}");
    assert_eq!(slots, [7, 7], "no slot changed");
}

/// A positional fold on f32 slots matches the keyed fold bit for bit (the lane paths run f32).
#[trame::item(key = index)]
fn axpy_f32_positional(it: &AxpyItem, slot: &mut f32, alpha: &f32) {
    axpy_f32(it, slot, alpha);
}

#[test]
fn a_positional_f32_fold_matches_the_keyed_fold_bits() {
    let alpha = 1.375_f32;
    let n = 100;
    let items: Vec<AxpyItem> = (0..n).map(|i| AxpyItem { key: i as u32, x: (i as f32) * 0.25 - 3.0 }).collect();
    let start: Vec<f32> = (0..n).map(|i| (i as f32) * -0.5 + 1.0).collect();

    let mut want = start.clone();
    for it in &items {
        want[it.key as usize] = alpha * it.x + want[it.key as usize];
    }
    let mut got = start;
    trame::parallel!(axpy_f32_positional, &alpha, &items, &mut got);
    for i in 0..n {
        assert_eq!(got[i].to_bits(), want[i].to_bits(), "f32 mismatch at {i}");
    }
}

#[derive(Clone, Copy)]
struct AxpyItem {
    key: u32,
    x: f32,
}

#[trame::item(key = it.key as usize)]
fn axpy_f32(it: &AxpyItem, slot: &mut f32, alpha: &f32) {
    *slot = *alpha * it.x + *slot;
}

/// Contiguous-key map (`ident`, offset contiguous, and mixed contiguous + conflicting runs) must match
/// the scalar fold bit-for-bit on both scalar and SIMD lane builds (`Backend::worker_parallel`).
#[test]
fn contiguous_keys_and_mixed_runs_match_scalar_bits() {
    let alpha = 1.375_f32;
    let n = 64;
    let items: Vec<AxpyItem> = (0..n).map(|i| AxpyItem { key: i as u32, x: (i as f32) * 0.25 - 3.0 }).collect();
    let start: Vec<f32> = (0..n).map(|i| (i as f32) * -0.5 + 1.0).collect();

    let mut want = start.clone();
    for it in &items {
        want[it.key as usize] = alpha * it.x + want[it.key as usize];
    }
    let mut got = start.clone();
    trame::parallel!(axpy_f32, &alpha, &items, &mut got);
    for i in 0..n {
        assert_eq!(got[i].to_bits(), want[i].to_bits(), "ident f32 mismatch at {i}");
    }

    // Mixed: conflicting prefix + contiguous 16-item middle span + conflicting suffix.
    let mut mixed = vec![AxpyItem { key: 2, x: 1.5 }, AxpyItem { key: 2, x: -0.75 }];
    for i in 10..26 {
        mixed.push(AxpyItem { key: i as u32, x: (i as f32) * 0.1 });
    }
    mixed.push(AxpyItem { key: 2, x: 3.25 });
    let mut want_m = start.clone();
    for it in &mixed {
        want_m[it.key as usize] = alpha * it.x + want_m[it.key as usize];
    }
    let mut got_m = start;
    trame::parallel!(axpy_f32, &alpha, &mixed, &mut got_m);
    for i in 0..n {
        assert_eq!(got_m[i].to_bits(), want_m[i].to_bits(), "mixed f32 mismatch at {i}");
    }
}

/// Every trame program installs trame's allocator wrapper (domain.rs): a launch refuses otherwise.
#[global_allocator]
static ALLOC: trame::Alloc = trame::Alloc::new(std::alloc::System);
