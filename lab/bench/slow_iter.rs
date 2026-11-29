//! bench_slow_iter WORK SLOW K [SEED] [R] [ITERS] [TIME_CAP_S]: asynchronous Jacobi on a strictly
//! diagonally dominant linear system A x = b of 64 unknowns, its rows split over 4 workers (16 each),
//! one host running all four or two hosts running two and two (`trame::hosts()`; the blocks of workers
//! on different hosts cross a lossy route, as the blocks of workers on one host do).
//!
//! A and b come from a logged SEED (xorshift64*); the exact solution x* is computed in f64 by Gaussian
//! elimination with partial pivoting in each host's leader before the launch.
//!
//! Each worker has three ordinary steps, each touching a different piece of the state, so `ingest`
//! (inbound blocks) and `emit` (outbound block and report) share no field and run at once:
//! `ingest` keeps the freshest block of each other worker, `sweep` takes that copy, runs one Jacobi
//! sweep of its 16 rows through `trame::parallel!` over 16 positional items (one row per slot), spins
//! WORK iterations (K * WORK on the slow worker), and leaves its block and a periodic report for
//! `emit`, and `emit` sends them (a lossy route of capacity 1 to each peer: the freshest block
//! replaces the old one, so a slow worker never blocks the others). The stop step, which `Run::stop`
//! starts, sends the last report with the staleness statistics.
//!
//! Staleness: for every peer block a sweep uses, (its own iteration count) - (the count the block
//! carries), as count / mean / p50 / p99 / max per worker. The leader stops the workers of its host
//! once each has reported `ITERS` sweeps, or after TIME_CAP_S seconds, and prints the wall time it
//! saw, the iteration at which its view of its workers' blocks first came within 1e-10 of x*, the
//! final max error, and the staleness per worker. The oracle: the union of every host's final blocks
//! is within 1e-10 of x*, so each host's `final_max_err` below 1e-10 is that statement for its share.
//! Built with --cfg trame_checked.

#[macro_use]
#[path = "common.rs"]
mod common;

use trame::{HostId, Leader, Status, Topology, Worker, WorkerId};

const N: u64 = 64;
const W: u64 = 4;
const B: usize = 16; // rows per worker

#[trame::message]
struct Block {
    from: u64,
    iter: u64,
    vals: [f64; 16],
}

#[trame::message]
struct Report {
    w: u64,
    iter: u64,
    fin: u64,
    hcount: u64,
    hn: u64,
    h0: u64,
    hsum: i64,
    hmax: i64,
    hist: [u64; 20],
    vals: [f64; 16],
}

/// xorshift64*, its state seeded once; the system comes from it.
fn rng(state: &mut u64) -> f64 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    ((x >> 11) as f64) / (1u64 << 53) as f64
}

/// The exact solution x* in f64: Gaussian elimination with partial pivoting on A x = b.
fn solve(a: &[[f64; 64]; 64], b: &[f64; 64]) -> [f64; 64] {
    let mut a = *a;
    let mut b = *b;
    for c in 0..64usize {
        let p = (c..64).fold(c, |m, r| if a[r][c].abs() > a[m][c].abs() { r } else { m });
        if p != c {
            a.swap(p, c);
            b.swap(p, c);
        }
        for r in (c + 1)..64 {
            let f = a[r][c] / a[c][c];
            if f != 0.0 {
                for j in c..64 {
                    a[r][j] -= f * a[c][j];
                }
                b[r] -= f * b[c];
            }
        }
    }
    let mut x = [0.0; 64];
    for r in (0..64).rev() {
        let mut s = b[r];
        for j in (r + 1)..64 {
            s -= a[r][j] * x[j];
        }
        x[r] = s / a[r][r];
    }
    x
}

/// What a leader tells the other host's leader: the fewest sweeps any worker of its host has done. The
/// two leaders stop their workers when that number, over both hosts, reaches the budget, so the two
/// halves end at one iteration count and not at two.
#[trame::message]
struct View {
    min_iter: u64,
}

/// What one Jacobi row needs: this worker's rows of A, its right-hand sides, and the newest vector
/// the worker knows. The item function below reads all three through this.
struct RowCx<'a> {
    rows: &'a [[f64; 64]; B],
    b: &'a [f64; B],
    x: &'a [f64; 64],
    me: usize,
}

/// One row of a Jacobi sweep: every new value from the same old `x`, so the sweep is Jacobi and not
/// Gauss-Seidel on its own rows. Positional item: row i folds into slot i.
#[trame::item(key = index)]
fn jacobi_row(row: &usize, slot: &mut f64, cx: &RowCx<'_>) {
    let i = *row;
    let gi = cx.me * 16 + i;
    let mut s = cx.b[i];
    for j in 0..64usize {
        if j != gi {
            s -= cx.rows[i][j] * cx.x[j];
        }
    }
    *slot = s / cx.rows[i][gi];
}

/// The staleness counters of one worker: how many blocks it used, how many were negative or zero,
/// their sum and max, and a histogram of the positive ones by doubling bucket.
#[derive(trame::Plain)]
struct St {
    hcount: u64,
    hn: u64,
    h0: u64,
    hsum: i64,
    hmax: i64,
    hist: [u64; 20],
    acc: u64,
}

/// The freshest block of each other worker: its values, the iteration count it carries, and which
/// slot of the two arrays a block's sender (`from`, a global worker number) goes in.
#[derive(trame::Plain)]
struct Inb {
    vals: [[f64; B]; 3],
    iter: [u64; 3],
    slot: [u8; W as usize],
}

/// What `sweep` leaves for `emit`: this worker's block, and a report when one is due.
#[derive(trame::Plain)]
struct Outb {
    blk: Option<Block>,
    rep: Option<Report>,
}

/// One worker: its 16 rows, its block of x, and the two pieces `ingest` and `emit` hold.
#[trame::state(steps(ingest, sweep, emit), stop = fin)]
struct Solver {
    me: u64,
    peers: [WorkerId; 3],
    rows: [[f64; 64]; B],
    b: [f64; B],
    x: [f64; 64],
    inb: Inb,
    outb: Outb,
    st: St,
    iter: u64,
    work: u64,
    k: u64,
    slow: bool,
    r: u64,
}

/// Keep the freshest block of each other worker: receive until none is offered, keep the newer one.
#[trame::step(Solver, receives = Block, weight = 0.2)]
fn ingest(inb: &mut Inb) -> Status {
    let mut moved = false;
    for _ in 0..8 {
        let Some(bl) = trame::recv::<Block>() else { break };
        let f = inb.slot[bl.from as usize] as usize;
        // Every block a worker does not send is newer than the one it sent before: a lossy route
        // keeps the newest frame and a block is never reordered against its own sender.
        if bl.iter > inb.iter[f] {
            inb.iter[f] = bl.iter;
            inb.vals[f] = bl.vals;
        }
        moved = true;
    }
    if moved { Status::Progress } else { Status::wait().frame() }
}

/// One Jacobi sweep of this worker's 16 rows on the newest values it knows, then its block out.
#[trame::step(Solver, weight = 1.0)]
#[allow(clippy::too_many_arguments)]
fn sweep(
    me: &u64,
    rows: &[[f64; 64]; B],
    b: &[f64; B],
    x: &mut [f64; 64],
    inb: &mut Inb,
    outb: &mut Outb,
    st: &mut St,
    iter: &mut u64,
    work: &u64,
    k: &u64,
    slow: &bool,
    r: &u64,
) -> Status {
    // One block in flight: `emit` writes its piece back, so its end wakes this step.
    if outb.blk.is_some() || outb.rep.is_some() {
        return Status::wait();
    }
    let m = *me as usize;
    // The newest blocks the others have sent.
    for s in 0..3usize {
        let f = if s < m { s } else { s + 1 };
        for i in 0..B {
            x[f * B + i] = inb.vals[s][i];
        }
    }
    // Staleness: for every block this sweep uses, its own iteration count - the sender's.
    for s in 0..3usize {
        let age = *iter as i64 - inb.iter[s] as i64;
        st.hcount += 1;
        st.hsum += age;
        if age > st.hmax {
            st.hmax = age;
        }
        if age < 0 {
            st.hn += 1;
        } else if age == 0 {
            st.h0 += 1;
        } else {
            st.hist[bucket(age)] += 1;
        }
    }
    // The sweep itself: 16 positional items, one row each, into 16 slots.
    let mut items = [0usize; B];
    for i in 0..B {
        items[i] = i;
    }
    let mut nv = [0.0f64; B];
    {
        let cx = RowCx { rows, b, x: &*x, me: m };
        trame::parallel!(jacobi_row, &cx, &items, &mut nv);
    }
    for i in 0..B {
        x[m * B + i] = nv[i];
    }
    *iter += 1;
    // The slow worker spins K * WORK, the others WORK, before its block goes out.
    let iters = if *slow { *k * *work } else { *work };
    st.acc = spin(iters, *iter, st.acc);
    outb.blk = Some(Block { from: *me, iter: *iter, vals: nv });
    if *iter % *r == 0 {
        outb.rep = Some(report(*me, *iter, 0, st, x));
    }
    Status::Progress
}

/// Send the block to every peer (lossy: never waits) and the report to the leader.
#[trame::step(Solver, weight = 0.3)]
fn emit(peers: &[WorkerId; 3], outb: &mut Outb) -> Status {
    if let Some(blk) = outb.blk {
        for p in peers {
            let _ = trame::send(*p, blk);
        }
        outb.blk = None;
    }
    if let Some(rep) = outb.rep {
        if trame::send(Leader, rep).is_err() {
            return Status::wait().room::<Report>(Leader);
        }
        outb.rep = None;
    }
    Status::wait()
}

/// The stop step: the leader stopped this host's workers, so send the last report and finish.
#[trame::step(Solver, weight = 1.0)]
fn fin(me: &u64, x: &[f64; 64], st: &St, iter: &u64) -> Status {
    let rep = report(*me, *iter, 1, st, x);
    match trame::send(Leader, rep) {
        Ok(()) => Status::Done,
        Err(_) => Status::wait().room::<Report>(Leader),
    }
}

/// The histogram bucket of a positive staleness: b = 1 + floor(log2 s), capped at 19 (s in
/// [2^(b-1), 2^b - 1]; bucket 19 takes s >= 2^19).
fn bucket(st: i64) -> usize {
    let b = 64 - st.leading_zeros();
    (b as usize).min(19)
}

fn spin(work: u64, seed: u64, acc: u64) -> u64 {
    let mut x = seed | acc | 1;
    for _ in 0..work {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x = x.wrapping_mul(0x2545_F491_4F6C_DD1D).wrapping_add(work);
    }
    x
}

/// One report of a worker: its iteration, its staleness accumulators, its 16 values.
fn report(w: u64, iter: u64, fin: u64, st: &St, x: &[f64; 64]) -> Report {
    let mut vals = [0.0; 16];
    vals.copy_from_slice(&x[(w as usize) * B..(w as usize) * B + B]);
    Report { w, iter, fin, hcount: st.hcount, hn: st.hn, h0: st.h0, hsum: st.hsum, hmax: st.hmax, hist: st.hist, vals }
}

fn main() {
    let work: u64 = common::arg(1, "WORK");
    let slow: usize = common::arg(2, "SLOW");
    let k: u64 = common::arg(3, "K");
    let seed: u64 = std::env::args().nth(4).map_or(7, |s| s.parse().expect("SEED is a number"));
    let r: u64 = std::env::args().nth(5).map_or(8, |s| s.parse().expect("R is a number"));
    let iters: u64 = std::env::args().nth(6).map_or(64, |s| s.parse().expect("ITERS is a number"));
    let time_cap: f64 = std::env::args().nth(7).map_or(120.0, |s| s.parse().expect("TIME_CAP_S is a number"));
    if work == 0 || k == 0 || slow >= W as usize || r == 0 || iters == 0 {
        eprintln!("usage: bench_slow_iter WORK>=1 SLOW in 0..=3 K>=1 [SEED] [R] [ITERS] [TIME_CAP_S]");
        std::process::exit(2);
    }
    // The system, from the logged seed: strictly diagonally dominant, so Jacobi converges.
    let mut state = seed | 1;
    let mut a = [[0.0; 64]; 64];
    let mut b = [0.0; 64];
    for i in 0..64usize {
        for j in 0..64usize {
            if i != j {
                a[i][j] = 2.0 * rng(&mut state) - 1.0;
            }
        }
        let off: f64 = (0..64usize).filter(|j| *j != i).map(|j| a[i][j].abs()).sum();
        a[i][i] = off + 1.0 + rng(&mut state);
        b[i] = 2.0 * rng(&mut state) - 1.0;
    }
    let xstar = solve(&a, &b);
    // The workers on this host: 4 on one host, 2+2 on two, or 1 per host on four. Worker g lives on host g/per.
    let me = trame::host().0;
    let hosts = trame::hosts();
    if !matches!(hosts, 1 | 2 | 4) {
        eprintln!("bench_slow_iter: {W} workers over {hosts} hosts: hosts must be 1, 2, or 4");
        std::process::exit(2);
    }
    let per = W / hosts as u64;
    let id = |g: u64| WorkerId::from((HostId((g / per) as u32), (g % per) as u32));
    let first = me as u64 * per;
    let mut t = Topology::new();
    let mut ws: Vec<Worker<Solver>> = Vec::new();
    for _ in 0..per {
        ws.push(t.worker());
    }
    for j in 0..per {
        let g = first + j;
        let mut peers = [WorkerId::from((HostId(0), 0)); 3];
        let mut pi = 0;
        for other in 0..W {
            if other != g {
                peers[pi] = id(other);
                pi += 1;
            }
        }
        let mut rows = [[0.0; 64]; B];
        for ri in 0..B {
            rows[ri] = a[(g as usize) * 16 + ri];
        }
        let mut bb = [0.0f64; B];
        for ri in 0..B {
            bb[ri] = b[(g as usize) * 16 + ri];
        }
        // The slot each other worker's block goes in, by its global number.
        let mut slot = [0u8; W as usize];
        let mut pi2 = 0u8;
        for other in 0..W {
            if other != g {
                slot[other as usize] = pi2;
                pi2 += 1;
            }
        }
        let slow_g = slow == g as usize;
        t.set(&ws[j as usize], move || Solver {
            me: g,
            peers,
            rows,
            b: bb,
            x: [0.0; 64],
            inb: Inb { vals: [[0.0; B]; 3], iter: [0; 3], slot },
            outb: Outb { blk: None, rep: None },
            st: St { hcount: 0, hn: 0, h0: 0, hsum: 0, hmax: i64::MIN, hist: [0; 20], acc: 0 },
            iter: 0,
            work,
            k,
            slow: slow_g,
            r,
        });
        // Its block to every other worker, a lossy route of capacity 1 (the freshest replaces the
        // old), and its reports to the leader of its host. A route between hosts is declared by both
        // hosts whose workers it joins.
        let w = ws[j as usize].id();
        for other in (0..W).filter(|o| *o != g) {
            // This worker's end of the route. A same-host route is declared once, here; a route
            // between hosts is declared here and into `w` on the other host below.
            t.lossy::<Block>(w, id(other), 1);
        }
        for other in 0..W {
            if other != g && other / per != me as u64 {
                t.lossy::<Block>(id(other), w, 1);
            }
        }
        // A lossy report route: a report is a sample of a running count, and the final one carries
        // the whole tally, so the newest is the one to keep and a slow leader must not stall a worker.
        t.lossy::<Report>(w, Leader, 8);
    }
    let run = t.launch().unwrap_or_else(|e| common::refused(e));
    let t0 = std::time::Instant::now();
    // Peer leaders' views of their slowest workers: every host broadcasts its local minimum so all
    // hosts stop once the global slowest worker reaches `iters`.
    let mut peer_mins = [u64::MAX; 4];
    for h in 0..hosts as usize {
        if h != me as usize {
            peer_mins[h] = 0;
        }
    }
    let mut sent_min = [0u64; 4];
    let mut latest: [Option<Report>; 4] = [None, None, None, None];
    let mut finals: [Option<Report>; 4] = [None, None, None, None];
    let mut conv: Option<(u64, f64)> = None;
    let mut stopped = false;
    let mut capped = false;
    loop {
        let mut got = false;
        while let Some(rep) = run.recv::<Report>() {
            let w = rep.value.w as usize;
            got = true;
            latest[w] = Some(rep.value);
            if rep.value.fin == 1 {
                finals[w] = Some(rep.value);
            }
        }
        // Peer views: a view only moves forward, so the largest one seen from each host is latest.
        if hosts > 1 {
            while let Some((from, v)) = run.leader_recv::<View>() {
                let h = from.0 as usize;
                if h < 4 {
                    peer_mins[h] = peer_mins[h].max(v.min_iter);
                }
                got = true;
            }
            let own = own_min(&latest, first, per);
            for h in 0..hosts as usize {
                if h != me as usize
                    && own > sent_min[h]
                    && run.leader_send(HostId(h as u32), &View { min_iter: own }).is_ok()
                {
                    sent_min[h] = own;
                }
            }
        }
        if (first..first + per).all(|g| finals[g as usize].is_some()) {
            break;
        }
        // This leader's view of its workers' blocks: the max error against x*, and the newest
        // iteration count any of them has reported.
        let held = (first..first + per).all(|g| latest[g as usize].is_some());
        if held && conv.is_none() {
            let mut err = 0.0f64;
            for g in first..first + per {
                let l = latest[g as usize].expect("held");
                for i in 0..B {
                    let e = (l.vals[i] - xstar[g as usize * B + i]).abs();
                    if e > err {
                        err = e;
                    }
                }
            }
            if err < 1e-10 {
                conv = Some((latest.iter().flatten().map(|l| l.iter).min().unwrap_or(0), t0.elapsed().as_secs_f64()));
            }
        }
        // Stop the workers of this host once the budget is reached on all hosts, or time cap is up.
        if !stopped {
            let own = own_min(&latest, first, per);
            let global_min = peer_mins.iter().copied().fold(own, u64::min);
            let done = global_min >= iters;
            if done || t0.elapsed().as_secs_f64() > time_cap {
                capped = !done;
                run.stop();
                stopped = true;
            }
        }
        if !got {
            run.wait();
        }
    }
    let wall = t0.elapsed();
    println!(
        "# bench_slow_iter N={N} SEED={seed} WORK={work} SLOW={slow} K={k} R={r} ITERS={iters} TIME_CAP_S={time_cap} HOSTS={hosts} WORKERS={first}..{}",
        first + per - 1
    );
    println!("w\titers\tn\tneg\tmean\tp50\tp99\tmax");
    for g in first..first + per {
        match finals[g as usize].or(latest[g as usize]) {
            Some(f) => println!(
                "{}\t{}\t{}\t{}\t{:.2}\t{}\t{}\t{}",
                f.w,
                f.iter,
                f.hcount,
                f.hn,
                mean(&f),
                pct(&f, 0.5),
                pct(&f, 0.99),
                f.hmax
            ),
            None => println!("{g}\t-\t-\t-\t-\t-\t-\t-"),
        }
    }
    println!("converged\t{}", if conv.is_some() { 1 } else { 0 });
    println!("conv_iter\t{}", conv.map_or(-1, |c| c.0 as i64));
    println!("conv_s\t{:.6}", conv.map_or(-1.0, |c| c.1));
    println!("wall_s\t{:.6}", wall.as_secs_f64());
    let mut err = 0.0f64;
    for g in first..first + per {
        if let Some(f) = finals[g as usize].or(latest[g as usize]) {
            for i in 0..B {
                let e = (f.vals[i] - xstar[g as usize * B + i]).abs();
                if e > err {
                    err = e;
                }
            }
        }
    }
    println!("final_max_err\t{err:.3e}");
    println!("timeout\t{}", if capped { 1 } else { 0 });
    let outcomes = run.join();
    let all = outcomes.iter().all(|o| matches!(o, trame::Outcome::Returned | trame::Outcome::Stopped));
    println!("outcome\t{}", if all { "returned".to_string() } else { format!("{outcomes:?}") });
}

/// The fewest sweeps any worker of this host has reported, 0 until every one of them has reported.
fn own_min(latest: &[Option<Report>; 4], first: u64, per: u64) -> u64 {
    let mut m = u64::MAX;
    for g in first..first + per {
        match latest[g as usize] {
            Some(l) => m = m.min(l.iter),
            None => return 0,
        }
    }
    m
}

fn mean(r: &Report) -> f64 {
    if r.hcount == 0 { 0.0 } else { r.hsum as f64 / r.hcount as f64 }
}

fn pct(r: &Report, q: f64) -> i64 {
    // The lower edge of the bucket that holds rank ceil(q * hcount) of the ordered staleness values:
    // negatives rank first, then 0, then the positive buckets.
    let total = r.hcount;
    if total == 0 {
        return 0;
    }
    let idx = (q * total as f64).ceil().max(1.0) as u64;
    if idx <= r.hn {
        return -1;
    }
    let mut cum = r.hn;
    if idx <= cum + r.h0 {
        return 0;
    }
    cum += r.h0;
    for b in 0..20usize {
        cum += r.hist[b];
        if idx <= cum {
            return 1i64 << (b - 1); // the lower edge of bucket b: s in [2^(b-1), 2^b - 1]
        }
    }
    r.hmax
}

/// Every trame program installs trame's allocator wrapper (domain.rs): a launch refuses otherwise.
#[global_allocator]
static ALLOC: trame::Alloc = trame::Alloc::new(std::alloc::System);
