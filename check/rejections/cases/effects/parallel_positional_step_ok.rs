//@check-pass
// spec: Definition (Effect sets): Sigma_C contains parallel. The positional form of an item (`key = index`,
// INTERFACE.md 5.4: item i folds into slot i) in a step is accepted, as parallel_step_ok.rs accepts the keyed form.
struct Work {
    by: u32,
}

#[trame::item(key = index)]
fn bump(x: &Work, slot: &mut u32, _cx: &()) {
    *slot += x.by;
}

#[derive(trame::Plain)]
struct Queue {
    n: u32,
}

#[trame::state(steps(step))]
struct S {
    q: Queue,
}

#[trame::step(S)]
fn step(q: &mut Queue) -> trame::Status {
    let items = [Work { by: 1 }, Work { by: 2 }];
    let mut slots = [0_u32, 0];
    trame::parallel!(bump, &(), &items, &mut slots);
    q.n = slots[0] + slots[1];
    trame::Status::Done
}

fn main() {}
