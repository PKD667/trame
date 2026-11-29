// spec: Requirement (Step), Definition (Effect sets): Sigma_C holds no host effect. share is collective over
// the host's processes: the leader runs `make` and the others wait for its value, so a step, which runs on one
// worker, may not call it.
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
    q.n = trame::share(|| 0_u32); //~ ERROR: [effects] step
    trame::Status::Done
}

fn main() {}
