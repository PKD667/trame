// spec: Requirement (Item), 5.4: the key expression of #[trame::item(key = ...)] is judged at Level::Item
// and may perform no effects (such as trame::now()).
struct Work {
    k: usize,
}

#[trame::item(key = { let _ = trame::now(); x.k })] //~ ERROR: [effects] item
fn bump(x: &Work, slot: &mut u32, _cx: &()) {
    *slot += x.k as u32;
}

#[trame::state(steps(run))]
struct S {
    slot: u32,
}

#[trame::step(S)]
fn run(slot: &mut u32) -> trame::Status {
    let items = [Work { k: 0 }];
    let mut slots = [*slot];
    trame::parallel!(bump, &(), &items, &mut slots);
    *slot = slots[0];
    trame::Status::Done
}

fn main() {
    let mut t = trame::Topology::new();
    let w = t.worker::<S>();
    t.set(&w, || S { slot: 0 });
    let _ = t.launch();
}
