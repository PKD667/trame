// spec: Requirement (Item), Definition (Effect sets): Sigma_I is empty. An item performs no effect; me is one:
// it reads which worker the item runs on, which no item may know.
struct Work {
    index: u32,
    by: u32,
}

#[trame::item(key = x.index as usize)]
fn who(x: &Work, slot: &mut u32, _cx: &()) {
    let _ = trame::me(); //~ ERROR: [effects] item
    *slot = x.by;
}

fn main() {
    let items = [Work { index: 0, by: 1 }];
    let mut slots = [0_u32];
    trame::parallel!(who, &(), &items, &mut slots);
}
