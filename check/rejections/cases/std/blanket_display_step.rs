// spec: Requirement (Step): a step calls only items of A_C. An impl of a core trait whose self type
// is not a user ADT — here `impl Display for dyn Local`, the one blanket shape coherence admits for
// a foreign trait — names no ADT, so no ADT key reaches its body: core's own `impl<T: Display + ?Sized>
// Display for &T` calls `dyn Local::fmt` inside core, and core's bodies are leaves. Without a blanket
// edge, the program's `fmt` runs inside a step unchecked. It is the program's code, so its `std` call
// is a step's `std` call.
trait Local {}

impl core::fmt::Display for dyn Local {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        std::println!("reached through core's formatting machinery");
        //~^ ERROR: [std] step
        let _ = f;
        Ok(())
    }
}

#[derive(trame::Plain)]
struct L {
    n: u32,
}

impl Local for L {}

#[trame::message]
struct Msg {
    n: u32,
}

#[trame::state(steps(step))]
struct S {
    l: L,
}

#[trame::step(S, receives = Msg)]
fn step(l: &mut L) -> trame::Status {
    let d: &dyn Local = &*l;
    // `format!` would allocate, which a step may not; `panic!` formats through the same core
    // machinery without allocating (std/panic_fmt_step_ok). The refusal lands on the `std` call in
    // the impl, reached from this step.
    panic!("{d}");
}

fn main() {}
