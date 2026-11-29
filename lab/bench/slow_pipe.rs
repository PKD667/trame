//! bench_slow_pipe N WORK SLOW K CAP LOSSY: a pipeline of 4 stages (`w0 -> w1 -> w2 -> w3 -> leader`),
//! spread over the hosts the launch gives (`trame::hosts()`): one host runs all four, two hosts run
//! stages 0 and 1 on host 0 and stages 2 and 3 on host 1, so the hop `w1 -> w2` crosses hosts.
//!
//! `w0` produces N tokens, each carrying `seq` (its number in the producer's count); every stage
//! takes a token, spins WORK iterations of a fixed arithmetic loop on stage SLOW (an iteration
//! count, not a time; its result lands in a state field, so it cannot be folded away), and sends it
//! on. CAP is the capacity of the token routes; LOSSY makes them lossy, so a send at capacity
//! replaces the oldest frame instead of answering Full.
//!
//! Each stage has four steps, and the piece of the state each one touches sits inside the struct it
//! counts, so `recv_tok` (inbound ring, in-counts) and `send_tok` (outbound ring, out-counts) share
//! no field at all and the scheduler runs them at once: `recv_tok` fills the inbound ring (on `w0` it
//! produces), `work_step` takes a token from that ring, spins, and puts it in the outbound ring,
//! `send_tok` puts the outbound ring on the route, and `report` sends the stage's counts to the leader
//! once the last token is out.
//!
//! A stage counts: tokens received (produced, on `w0`), `seq` gap events, the numbers those gaps
//! skipped, tokens sent, spin iterations, Full answers. The leader prints one row per stage it holds,
//! the token stream that reached it (`sink`), the wall time from its launch to its last token, and
//! throughput = tokens reaching the leader / wall time. The oracles: on a lossless route every stage
//! forwards all N and the leader receives N with no gap; on a lossy route a stage keeps
//! `toks + missing == last + 1` (a route's FIFO order means a number that skips was dropped, not
//! reordered), and the sink never loses its newest frame, so the leader's `toks + missing == N`.
//! Built with --cfg trame_checked.

#[macro_use]
#[path = "common.rs"]
mod common;

use trame::{HostId, Leader, Status, Topology, Worker, WorkerId};

/// The two rings: the inbound one is where arrived tokens wait for their spin, the outbound one where
/// spun tokens wait for the route.
const RING: usize = 8;

#[trame::message]
struct Token {
    seq: u64,
}

#[trame::message]
struct Stats {
    w: u64,
    toks: u64,
    gaps: u64,
    missing: u64,
    sent: u64,
    spins: u64,
    fulls: u64,
}

/// A fixed arithmetic loop, one iteration per count; the result lands in a state field, so the loop cannot be folded away.
fn spin(work: u64, acc: u64) -> u64 {
    let mut x = acc | 1;
    for i in 0..work {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x = x.wrapping_mul(0x2545_F491_4F6C_DD1D).wrapping_add(i);
    }
    x
}

/// A ring of token numbers, oldest first from `head`, and whether the producer of the stream into it
/// has put its last number in: once `done`, an empty ring stays empty.
#[derive(trame::Plain)]
struct Ring {
    v: [u64; RING],
    head: u8,
    len: u8,
    done: bool,
}

impl Ring {
    const fn new() -> Ring {
        Ring { v: [0; RING], head: 0, len: 0, done: false }
    }

    fn push(&mut self, seq: u64, last: bool) {
        let at = (self.head as usize + self.len as usize) % RING;
        self.v[at] = seq;
        self.len += 1;
        self.done |= last;
    }

    fn peek(&self) -> u64 {
        self.v[self.head as usize]
    }

    fn pop(&mut self) -> u64 {
        let seq = self.v[self.head as usize];
        self.head = ((self.head as usize + 1) % RING) as u8;
        self.len -= 1;
        seq
    }

    fn full(&self) -> bool {
        self.len as usize == RING
    }

    fn empty(&self) -> bool {
        self.len == 0
    }
}

/// What `recv_tok` counts and needs: the tokens in (or produced), the gaps between their numbers, how
/// many numbers those gaps skipped, and whether this stage is the producer.
#[derive(trame::Plain)]
struct InCnt {
    toks: u64,
    gaps: u64,
    missing: u64,
    last: u64,
    produced: u64,
    n: u64,
    produce: bool,
}

/// What `work_step` counts: tokens spun, iterations spent, and the spin's accumulator.
#[derive(trame::Plain)]
struct WorkCnt {
    spun: u64,
    spins: u64,
    acc: u64,
}

/// What `send_tok` counts and needs: where the tokens go, tokens put on the route, Full answers.
#[derive(trame::Plain)]
struct OutCnt {
    to: Option<WorkerId>,
    me: u64,
    sent: u64,
    fulls: u64,
}

/// One stage: one ring and one counter struct per end, and this stage's work. Each step below is given
/// only the piece it needs, so `recv_tok` and `send_tok` conflict on nothing.
#[trame::state(steps(recv_tok, work_step, send_tok, report))]
struct Stage {
    inp: Ring,
    outp: Ring,
    inc: InCnt,
    wkc: WorkCnt,
    outc: OutCnt,
    work: u64,
    k: u64,
    slow: bool,
}

/// Receive what arrived (on `w0`, produce): fill the inbound ring, and count the gaps between numbers.
#[trame::step(Stage, receives = Token, weight = 0.3)]
fn recv_tok(inp: &mut Ring, inc: &mut InCnt) -> Status {
    let mut moved = false;
    for _ in 0..RING {
        if inp.full() {
            break;
        }
        if inc.produce {
            // w0 produces: the producer's count is this stage's inbound traffic.
            if inc.produced >= inc.n {
                break;
            }
            inc.produced += 1;
            inc.toks += 1;
            inp.push(inc.produced - 1, inc.produced == inc.n);
            moved = true;
        } else {
            let Some(tok) = trame::recv::<Token>() else { break };
            // A lossy route replaces its oldest frame, so a number that skips is a lost token, not a
            // reordering: the route is FIFO and only its newest frame survives.
            if inc.last != u64::MAX && tok.seq != inc.last + 1 {
                inc.gaps += 1;
                inc.missing += tok.seq - inc.last - 1;
            }
            inc.last = tok.seq;
            inc.toks += 1;
            inp.push(tok.seq, tok.seq + 1 == inc.n);
            moved = true;
        }
    }
    if inp.done && inp.empty() {
        return Status::Done;
    }
    if moved {
        return Status::Progress;
    }
    // Nothing arrived: wait for a frame, and for `work_step` to make room in the ring (it writes the
    // ring, so its end wakes this step). The producer has no incoming route: only room frees it.
    if inc.produce { Status::wait() } else { Status::wait().frame() }
}

/// Take one token from the inbound ring, spin this stage's work on it, put it in the outbound ring.
#[trame::step(Stage, weight = 1.0)]
fn work_step(inp: &mut Ring, outp: &mut Ring, wkc: &mut WorkCnt, work: &u64, k: &u64, slow: &bool) -> Status {
    if inp.empty() && inp.done {
        return Status::Done;
    }
    if inp.empty() || outp.full() {
        // The other side has no room or nothing to give: either of the two ring steps frees it, and
        // both conflict with this one, so their end wakes this step.
        return Status::wait();
    }
    let seq = inp.pop();
    let iters = if *slow { *k * *work } else { *work };
    wkc.spins += iters;
    wkc.acc = spin(iters, wkc.acc);
    wkc.spun += 1;
    // The last number in means this stage's last token: nothing follows it into the outbound ring,
    // which is what lets `send_tok` know when to stop without reading the inbound one.
    outp.push(seq, inp.done && inp.empty());
    Status::Progress
}

/// Put the outbound ring's oldest token on the route to the next stage (the leader, for `w3`).
#[trame::step(Stage, weight = 0.3)]
fn send_tok(outp: &mut Ring, outc: &mut OutCnt) -> Status {
    if outp.empty() && outp.done {
        return Status::Done;
    }
    if outp.empty() {
        return Status::wait();
    }
    let tok = Token { seq: outp.peek() };
    let answer = match outc.to {
        Some(nx) => trame::send(nx, tok),
        None => trame::send(Leader, tok),
    };
    match answer {
        Ok(()) => {
            outp.pop();
            outc.sent += 1;
            Status::Progress
        }
        Err(_) => {
            // The route is at capacity: keep the token at the ring's head and wait for room.
            outc.fulls += 1;
            match outc.to {
                Some(nx) => Status::wait().room::<Token>(nx),
                None => Status::wait().room::<Token>(Leader),
            }
        }
    }
}

/// Send this stage's counts to the leader once its last token is out, then return.
#[trame::step(Stage, weight = 0.05)]
fn report(inp: &Ring, outp: &Ring, inc: &InCnt, wkc: &WorkCnt, outc: &mut OutCnt) -> Status {
    if !outp.done || !inp.empty() || !outp.empty() {
        // Not finished: the ring steps conflict with this one, so each of their ends wakes it.
        return Status::wait();
    }
    let s = Stats {
        w: outc.me,
        toks: inc.toks,
        gaps: inc.gaps,
        missing: inc.missing,
        sent: outc.sent,
        spins: wkc.spins,
        fulls: outc.fulls,
    };
    match trame::send(Leader, s) {
        Ok(()) => Status::Done,
        Err(_) => Status::wait().room::<Stats>(Leader),
    }
}

fn main() {
    let n: u64 = common::arg(1, "N");
    let work: u64 = common::arg(2, "WORK");
    let slow: usize = common::arg(3, "SLOW");
    let k: u64 = common::arg(4, "K");
    let cap: usize = common::arg(5, "CAP");
    let lossy = matches!(std::env::args().nth(6).as_deref(), Some("true") | Some("1"));
    if n == 0 || work == 0 || k == 0 || cap == 0 || slow > 3 {
        eprintln!("usage: bench_slow_pipe N>=1 WORK>=1 SLOW in 0..=3 K>=1 CAP>=1 [true|false]");
        std::process::exit(2);
    }
    // The stages on this host: 4 on one host, 2+2 on two, or 1 per host on four. Stage g lives on host g/per.
    let me = trame::host().0;
    let hosts = trame::hosts();
    if !matches!(hosts, 1 | 2 | 4) {
        eprintln!("bench_slow_pipe: 4 stages over {hosts} hosts: hosts must be 1, 2, or 4");
        std::process::exit(2);
    }
    let per = 4 / hosts as u64; // 4, 2, or 1: whole, since hosts is 1, 2, or 4
    let id = |g: u64| WorkerId::from((HostId((g / per) as u32), (g % per) as u32));
    let first = me as u64 * per;
    let mut t = Topology::new();
    let mut ws: Vec<Worker<Stage>> = Vec::new();
    for _ in 0..per {
        ws.push(t.worker());
    }
    for j in 0..per {
        let g = first + j;
        let next = if g < 3 { Some(id(g + 1)) } else { None };
        let slow_g = slow == g as usize;
        t.set(&ws[j as usize], move || Stage {
            inp: Ring::new(),
            outp: Ring::new(),
            inc: InCnt { toks: 0, gaps: 0, missing: 0, last: u64::MAX, produced: 0, n, produce: g == 0 },
            wkc: WorkCnt { spun: 0, spins: 0, acc: 0x243F_6A88_85A3_08D3 },
            outc: OutCnt { to: next, me: g, sent: 0, fulls: 0 },
            work,
            k,
            slow: slow_g,
        });
        // The token route out of this stage, and into it when its sender is another host (a route
        // between hosts is declared by both of the hosts whose workers it joins).
        let w = ws[j as usize].id();
        match (next, lossy) {
            (Some(nx), true) => t.lossy::<Token>(w, nx, cap),
            (Some(nx), false) => t.route::<Token>(w, nx, cap),
            // The sink: the last stage's route ends at the leader of its own host.
            (None, true) => t.lossy::<Token>(w, Leader, cap),
            (None, false) => t.route::<Token>(w, Leader, cap),
        }
        t.route::<Stats>(w, Leader, 4);
        if g > 0 && (g - 1) / per != me as u64 {
            let prev = id(g - 1);
            if lossy {
                t.lossy::<Token>(prev, w, cap);
            } else {
                t.route::<Token>(prev, w, cap);
            }
        }
    }
    let run = t.launch().unwrap_or_else(|e| common::refused(e));
    let t0 = std::time::Instant::now();
    // The token stream at this leader: the same conservation a stage keeps, at the last hop.
    let (mut toks, mut gaps, mut missing) = (0u64, 0u64, 0u64);
    let mut last = u64::MAX;
    let mut stats: [Option<Stats>; 4] = [None, None, None, None];
    let mine = |g: u64| g >= first && g < first + per;
    loop {
        let mut got = false;
        while let Some(s) = run.recv::<Token>() {
            let seq = s.value.seq;
            if last != u64::MAX && seq != last + 1 {
                gaps += 1;
                missing += seq - last - 1;
            }
            last = seq;
            toks += 1;
            got = true;
        }
        while let Some(s) = run.recv::<Stats>() {
            stats[s.value.w as usize] = Some(s.value);
            got = true;
        }
        // Done when every stage of this host has reported. The sink host also waits for its last
        // token: on a lossy route the newest frame is the one a route never drops.
        let held = (first..first + per).all(|g| stats[g as usize].is_some());
        let sink_done = !mine(3) || last != u64::MAX && last + 1 == n;
        if held && sink_done {
            break;
        }
        if !got {
            run.wait();
        }
    }
    let wall = t0.elapsed();
    println!(
        "# bench_slow_pipe N={n} WORK={work} SLOW={slow} K={k} CAP={cap} LOSSY={lossy} HOSTS={hosts} STAGES={first}..{}",
        first + per - 1
    );
    println!("w\ttoks\tgaps\tmissing\tsent\tspins\tfulls");
    for g in first..first + per {
        let s = stats[g as usize].expect("every stage reported");
        println!("{}\t{}\t{}\t{}\t{}\t{}\t{}", s.w, s.toks, s.gaps, s.missing, s.sent, s.spins, s.fulls);
    }
    println!("sink\t{toks}\t{gaps}\t{missing}");
    if mine(3) {
        println!("wall_s\t{:.6}", wall.as_secs_f64());
        println!("throughput_tok_s\t{:.1}", toks as f64 / wall.as_secs_f64());
    }
    let outcomes = run.join();
    let all = outcomes.iter().all(|o| matches!(o, trame::Outcome::Returned));
    println!("outcome\t{}", if all { "returned".to_string() } else { format!("{outcomes:?}") });
}

/// Every trame program installs trame's allocator wrapper (domain.rs): a launch refuses otherwise.
#[global_allocator]
static ALLOC: trame::Alloc = trame::Alloc::new(std::alloc::System);
