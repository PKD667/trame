// spec: INTERFACE.md 5.4, Rust surface: an item takes (x: &I, slot: &mut S, cx: &C), and `key = index` (the
// positional form) does not relax that: the first parameter is still `&I`. The macro refuses this item before the
// driver runs, as it refuses any item of this shape.
#[trame::item(key = index)]
fn bump(x: Work, slot: &mut u32, _cx: &()) { //~ ERROR: the item's first parameter is `&I`
    *slot += 1;
}

struct Work {
    by: u32,
}

fn main() {}
