//! xhost_idle: an idle agent of a worker with a cross-host route must not starve the sibling agent
//! that runs the worker's other step (the transport lock, roles/README.md). Two hosts, two workers
//! each, and each worker has two steps that share no field, so its two agents run one each: `pump`
//! sends ITEMS items over a route of capacity CAP to a worker of the other host, doing SPIN units of
//! work between two sends (a step does work between its effects, so its sends are sparse), and `sip`
//! takes them in order and reports the count and the sum to its leader when the last has come. The
//! worker finishes when both steps are Done, and the run joins.
//!
//! The shape this program pins: while `sip` has nothing to take (its peer is pumping), its agent
//! idles, and a worker with a route between hosts polls its lanes instead of sleeping (worker.rs
//! `idle`): that poll takes the rank's transport lock, and an idle agent that relocks it in a tight
//! loop can starve the pumping agent's own sends, so the run cannot end. It does end, and the
//! receiver's items arrive in order and exactly once, with the sums the senders' formula gives:
//! item `seq` of the worker numbered g carries seq*(g+1)+7, so the sum received from g is
//! (g+1)*ITEMS*(ITEMS-1)/2 + 7*ITEMS. Expected output: xhost_idle.expected (one host) and
//! xhost_idle.h2.expected (two hosts), from that formula.
//!
//! What this check can and cannot show: on one host the routes stay on it, the idle agent sleeps
//! on the epoch and no poll runs, so that run only pins the ring itself. The lock starvation lives
//! on the two-host run. Each host times its run and prints one coarse bucket, `end <1s`, `end <10s`
//! or `end >=10s`, which the .expected files pin at `<10s`: a starved run either misses the bucket
//! or is killed by the launcher's timeout, so a slow end fails the check on either count. The pin
//! is wide (the fixed run is well under a second on the machine the numbers below come from) so
//! that only starvation, not a machine's speed, moves it.

use trame::{HostId, Leader, Outcome, Status, Topology, WorkerId};

const WORKERS: u32 = 2;
const ITEMS: u64 = 512;
/// The route's capacity. Measured with this very program, old code (8c61ec0^) against fixed, on
/// that one machine, both hosts of the run on it: old ends in 5.5 to 7.9 s, fixed in 5.0 to 6.0 s
/// (3 runs each; the wall is launch and mpirun overhead, not the 512 items). The hang a peer saw
/// live, with caps of hundreds to thousands on four real hosts, does not reproduce on one machine;
/// what this check pins is that a run starved past 10 s fails the pinned bucket.
const CAP: usize = 2048;
/// Units of work between two sends: a step that has none relocks the transport lock as fast as
/// an idle agent's poll, and the program then pins nothing.
const SPIN: u64 = 4096;

#[trame::message]
#[derive(Debug, PartialEq, Eq)]
struct Item {
    seq: u64,
    val: u64,
}

#[trame::message]
struct Report {
    k: u64,
    from: u64,
    count: u64,
    sum: u64,
}

/// One worker: where it sends, what it has sent and received.
#[trame::state(steps(pump, sip))]
struct Node {
    k: u32,
    g: u64,
    from: u64,
    to: WorkerId,
    sent: u64,
    got: u64,
    sum: u64,
    reported: bool,
}

/// Send what the route takes, with work between two sends.
#[trame::step(Node)]
fn pump(g: &u64, to: &WorkerId, sent: &mut u64) -> Status {
    let mut moved = false;
    for seq in *sent..ITEMS {
        if trame::send(*to, Item { seq, val: seq * (*g + 1) + 7 }).is_err() {
            break;
        }
        let mut h = seq.wrapping_mul(*g + 2) | 1;
        for _ in 0..SPIN {
            h = h.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        }
        *sent += 1;
        moved = true;
    }
    if *sent == ITEMS {
        return Status::Done;
    }
    if moved {
        return Status::Progress;
    }
    Status::wait().room::<Item>(*to)
}

/// Take what has arrived, in order, and report the last.
#[trame::step(Node, receives = Item)]
fn sip(k: &u32, from: &u64, got: &mut u64, sum: &mut u64, reported: &mut bool) -> Status {
    let items = trame::drain::<Item, 64>(|it| {
        assert_eq!(it.seq, *got, "an item out of order, lost or duplicated");
        *got += 1;
        *sum += it.val;
    });
    if *got == ITEMS {
        if !*reported {
            if trame::send(Leader, Report { k: u64::from(*k), from: *from, count: *got, sum: *sum }).is_err() {
                return Status::wait().room::<Report>(Leader);
            }
            *reported = true;
        }
        return Status::Done;
    }
    if items.taken > 0 {
        return Status::Progress;
    }
    Status::wait().frame()
}

fn main() {
    let started = std::time::Instant::now();
    let (me, hosts) = (trame::host().0, trame::hosts());
    let (next, prev) = ((me + 1) % hosts, (me + hosts - 1) % hosts);
    let at = |h: u32, k: u32| WorkerId::from((HostId(h), k % WORKERS));
    let mut t = Topology::new();
    let ws: Vec<_> = (0..WORKERS).map(|_| t.worker::<Node>()).collect();
    for (k, w) in ws.iter().enumerate() {
        let k = k as u32;
        let (to, src) = (at(next, k + 1), at(prev, k + WORKERS - 1));
        let from = u64::from(prev * WORKERS + (k + WORKERS - 1) % WORKERS);
        let g = u64::from(me * WORKERS + k);
        t.set(w, move || Node { k, g, from, to, sent: 0, got: 0, sum: 0, reported: false });
        t.route::<Item>(w.id(), to, CAP);
        // With more than one host, the route into this worker comes from the previous host, which
        // declares it too (F3).
        if hosts > 1 {
            t.route::<Item>(src, w.id(), CAP);
        }
        t.route::<Report>(w.id(), Leader, 1);
    }
    let run = match t.launch() {
        Ok(run) => run,
        Err(e) => {
            println!("refused: {e}");
            return;
        }
    };
    let mut lines = vec![None; WORKERS as usize];
    let mut n = 0;
    while n < WORKERS {
        match run.recv::<Report>().map(|s| s.value) {
            Some(r) => {
                lines[r.k as usize] =
                    Some(format!("host {me} worker {} from {} count {} sum {}", r.k, r.from, r.count, r.sum));
                n += 1;
            }
            None => run.wait(),
        }
    }
    for l in lines {
        println!("{}", l.unwrap());
    }
    let outcomes: Vec<Outcome> = run.join();
    println!("outcomes: {outcomes:?}");
    // The bucket the .expected files pin: a starved run misses it (see the header comment).
    let secs = started.elapsed().as_secs();
    println!(
        "end {}",
        if secs < 1 {
            "<1s"
        } else if secs < 10 {
            "<10s"
        } else {
            ">=10s"
        }
    );
}

/// Every trame program installs trame's allocator wrapper (domain.rs): a launch refuses otherwise.
#[global_allocator]
static ALLOC: trame::Alloc = trame::Alloc::new(std::alloc::System);
