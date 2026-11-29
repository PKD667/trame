// spec: Requirement (Step), Definition (Effect sets): Sigma_C holds no host effect. peer_wait blocks a leader
// until a peer message may have arrived; only a leader calls it, and a step is not one.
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
    trame::peer_wait(); //~ ERROR: [effects] step
    q.n += 1;
    trame::Status::Done
}

fn main() {}
