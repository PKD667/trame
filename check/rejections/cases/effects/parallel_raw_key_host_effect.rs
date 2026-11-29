// spec: Requirement (Item), 5.4: a raw key closure passed to trame::__rt::parallel is judged at Level::Item
// and may not invoke a Host effect.
struct Work {
    k: usize,
}

#[trame::state(steps(run))]
struct S {
    slot: u32,
}

#[trame::step(S)]
fn run(slot: &mut u32) -> trame::Status {
    let items = [Work { k: 0 }];
    let mut slots = [*slot];
    trame::__rt::parallel(
        |x: &Work| {
            trame::peer_wait(); //~ ERROR: [effects] item
            x.k
        },
        |_x: &Work, s: &mut u32, _: &()| *s += 1,
        &(),
        &items,
        &mut slots,
    );
    *slot = slots[0];
    trame::Status::Done
}

fn main() {
    let mut t = trame::Topology::new();
    let w = t.worker::<S>();
    t.set(&w, || S { slot: 0 });
    let _ = t.launch();
}
