// spec: Requirement (Item), Definition (Effect sets): Sigma_I is empty. An item may not run parallel!, not even the
// positional form (`key = index`, INTERFACE.md 5.4): that is an effect, and an item is what parallel! runs, not what
// runs it. This is parallel_item.rs with the called item positional.
struct Work {
    by: u32,
}

#[trame::item(key = index)]
fn bump(x: &Work, slot: &mut u32, _cx: &()) {
    *slot += x.by;
}

#[trame::item(key = index)]
fn outer(x: &Work, slot: &mut u32, _cx: &()) {
    let items = [Work { by: x.by }];
    let mut slots = [0_u32];
    trame::parallel!(bump, &(), &items, &mut slots); //~ ERROR: [effects] item
    *slot = slots[0];
}

fn main() {
    let items = [Work { by: 1 }];
    let mut slots = [0_u32];
    trame::parallel!(outer, &(), &items, &mut slots);
}
