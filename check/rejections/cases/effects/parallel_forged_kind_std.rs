// spec: Requirement (All levels): a forged Kind impl passed to trame::__rt::dispatch may not call std.
struct Work {
    k: usize,
}

struct ForgedStdKind;

impl trame::__rt::Kind for ForgedStdKind {
    type Input = Work;
    fn fold<S, C, F>(&self, _f: F, _cx: &C, _items: &[Work], _slots: &mut [S])
    where
        F: Fn(&Work, &mut S, &C),
    {
        let _ = std::process::id(); //~ ERROR: [std] step
    }
}

#[trame::state(steps(run))]
struct S {
    slot: u32,
}

#[trame::step(S)]
fn run(slot: &mut u32) -> trame::Status {
    let items = [Work { k: 0 }];
    let mut slots = [*slot];
    trame::__rt::dispatch(&ForgedStdKind, |_x: &Work, s: &mut u32, _: &()| *s += 1, &(), &items, &mut slots);
    *slot = slots[0];
    trame::Status::Done
}

fn main() {
    let mut t = trame::Topology::new();
    let w = t.worker::<S>();
    t.set(&w, || S { slot: 0 });
    let _ = t.launch();
}
