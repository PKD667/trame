//@check-pass
// spec: Definition (Effect sets): Sigma_C contains me. This is the pair of me_in_item.rs: the same query, in a step.
#[trame::message]
struct Msg {
    n: u32,
}

#[derive(trame::Plain)]
struct Queue {
    n: u32,
}

#[trame::state(steps(step))]
struct S {
    q: Queue,
}

#[trame::step(S, receives = Msg)]
fn step(q: &mut Queue) -> trame::Status {
    let _ = trame::me();
    q.n += 1;
    trame::Status::Done
}

fn main() {}
