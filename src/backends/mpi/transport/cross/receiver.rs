// The receiving end of a lane (Receiver, in mod.rs): the frames in, the credits out.

extern crate std;

use std::boxed::Box;

use mpi::ffi;

use crate::backends::mpi::memory::layout::{Remote, RouteLayout};
use crate::backends::mpi::transport::cross::calls::{cancel, irecv, isend, null, test};
use crate::backends::mpi::transport::cross::count::Count;

/// The receiving end of a lane.
pub(crate) struct In {
    /// The route's index in the topology (`RouteId`): what the debug dump names a lane by.
    rid: u32,
    comm: ffi::MPI_Comm,
    peer: i32,
    lane: i32,
    size: usize,
    cap: u64,
    /// Frames consumed.
    c: u64,
    bufs: Box<[u8]>,
    reqs: Box<[ffi::MPI_Request]>,
    /// Whether the frame of buffer i has arrived (its request completed, now null).
    arrived: Box<[bool]>,
    credit: Box<u64>,
    credit_req: ffi::MPI_Request,
    /// A credit to send once the last one has gone.
    due: bool,
    /// Credits sent (from when they fall due), frames arrived (`Counts`).
    sent: Count,
    got: Count,
    /// Where the next `observe` starts its scan (rotating, see `OBSERVE_BUDGET`).
    scan: usize,
}

/// The slots one `observe` tests: a poll holds the transport lock (roles/worker.rs), and a poll must
/// not hold it for a whole scan of `cap` requests when the capacity is large. Each call tests a
/// window of `OBSERVE_BUDGET` slots from `scan` and leaves `scan` where it stopped, so every slot is
/// tested once per `cap / OBSERVE_BUDGET` calls and an arrival is seen at most that much later. The
/// delivery of a frame does not wait for this: `take` tests its own slot (`head`).
const OBSERVE_BUDGET: usize = 64;

impl In {
    /// The end of route `r` that receives, with the receive of every slot posted.
    pub(super) fn open(rid: usize, r: &RouteLayout, x: Remote, comm: ffi::MPI_Comm, sent: Count, got: Count) -> In {
        let n = r.size;
        let cap = r.cap as usize;
        let bufs = std::vec![0u8; n * cap].into_boxed_slice();
        let reqs = std::vec![null(); cap].into_boxed_slice();
        let mut i = In {
            rid: rid as u32,
            comm,
            peer: x.world,
            lane: x.lane,
            size: n,
            cap: r.cap,
            c: 0,
            bufs,
            reqs,
            arrived: std::vec![false; cap].into_boxed_slice(),
            credit: Box::new(0),
            credit_req: null(),
            due: false,
            sent,
            got,
            scan: 0,
        };
        for s in 0..cap {
            i.post(s);
        }
        i
    }

    fn post(&mut self, s: usize) {
        let at = self.bufs[s * self.size..].as_mut_ptr();
        irecv(at, self.size, self.peer, 2 * self.lane, self.comm, &mut self.reqs[s]);
    }

    /// Send the credit if one is due and the last has gone.
    fn credit(&mut self) {
        if self.due && test(&mut self.credit_req) {
            *self.credit = self.c;
            isend(
                (&*self.credit as *const u64).cast(),
                8,
                self.peer,
                2 * self.lane + 1,
                self.comm,
                &mut self.credit_req,
            );
            self.due = false;
        }
    }

    /// Frames consumed: the index of the head.
    pub(crate) fn consumed(&self) -> u64 {
        self.c
    }

    /// Whether frame C has arrived; the second value says whether it arrived just now.
    pub(crate) fn head(&mut self) -> (bool, bool) {
        self.credit();
        let s = (self.c % self.cap) as usize;
        if self.arrived[s] {
            return (true, false);
        }
        let now = test(&mut self.reqs[s]);
        self.arrived[s] = now;
        if now {
            self.got.add();
        }
        (now, now)
    }

    /// Observe the frames that have arrived, at any slot (`Counts`), a window of them per call (see
    /// `OBSERVE_BUDGET`). Answers whether one did.
    pub(super) fn observe(&mut self) -> bool {
        let n = self.reqs.len();
        let take = OBSERVE_BUDGET.min(n);
        let mut any = false;
        for k in 0..take {
            let s = (self.scan + k) % n;
            if !self.arrived[s] && test(&mut self.reqs[s]) {
                self.arrived[s] = true;
                self.got.add();
                any = true;
            }
        }
        self.scan = (self.scan + take) % n;
        any
    }

    /// Every slot, one window per `observe` call: ceil(cap / OBSERVE_BUDGET) calls. Quiesce runs it
    /// once after its barrier (cross/mod.rs), so the counts are complete before finalize.
    pub(super) fn observe_all(&mut self) {
        let n = self.reqs.len();
        for _ in 0..n.div_ceil(OBSERVE_BUDGET) {
            self.observe();
        }
    }

    /// Take frame C into `out` if it has arrived: its buffer gets the receive of frame C + cap, and a
    /// credit goes back. The second value as `head`'s.
    pub(crate) fn take(&mut self, out: &mut [u8]) -> (Option<u64>, bool) {
        let (here, now) = self.head();
        if !here {
            return (None, now);
        }
        crate::debug::rec(crate::debug::op::RELAY_IN, u64::from(self.rid), self.size as u64);
        let s = (self.c % self.cap) as usize;
        out[..self.size].copy_from_slice(&self.bufs[s * self.size..(s + 1) * self.size]);
        self.arrived[s] = false;
        self.post(s);
        let index = self.c;
        self.c += 1;
        if !self.due {
            self.sent.add();
        }
        self.due = true;
        self.credit();
        (Some(index), now)
    }

    /// Send the credit that is due, which counts as sent already; send no more after it; observe
    /// the frames that arrive (`Counts`). Answers whether the last credit is complete.
    pub(super) fn drain(&mut self) -> bool {
        self.credit();
        self.observe();
        !self.due && test(&mut self.credit_req)
    }

    pub(super) fn close(&mut self) {
        for s in 0..self.reqs.len() {
            if !self.arrived[s] {
                cancel(&mut self.reqs[s]);
            }
        }
    }
}
