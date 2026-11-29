// spec: Requirement (Step), M4, D5: trame::__rt::dispatch is the Parallel effect, and a user-supplied
// Kind impl cannot bypass the checker by hiding heap allocation inside Kind::fold.
struct Work {
    k: usize,
}

struct ForgedKind;

impl trame::__rt::Kind for ForgedKind {
    type Input = Work;
    fn fold<S, C, F>(&self, _f: F, _cx: &C, _items: &[Work], _slots: &mut [S])
    where
        F: Fn(&Work, &mut S, &C),
    {
        let mut v: Vec<u32> = Vec::new(); //~ ERROR: [allocation] step
        v.push(1); //~ ERROR: [allocation] step
    } //~ ERROR: [allocation] step
}

#[trame::state(steps(run))]
struct S {
    slot: u32,
}

#[trame::step(S)]
fn run(slot: &mut u32) -> trame::Status {
    let items = [Work { k: 0 }];
    let mut slots = [*slot];
    trame::__rt::dispatch(&ForgedKind, |_x: &Work, s: &mut u32, _: &()| *s += 1, &(), &items, &mut slots);
    *slot = slots[0];
    trame::Status::Done
}

fn main() {
    let mut t = trame::Topology::new();
    let w = t.worker::<S>();
    t.set(&w, || S { slot: 0 });
    let _ = t.launch();
}
