//! The seam between the surface and the selected backend. The surface calls these functions and
//! nothing else in a backend; a backend implements `Backend` on its `Selected` type, so the compiler
//! checks the signatures. What the signatures cannot say is `CONTRACT.md`, whose clauses (S1, M1,
//! ...) the comments below name. `PROOFS.md` says how each is checked.
//!
//! Worker operations act for the calling thread, which must be an agent of a worker. Leader
//! operations act for the `Run` they are given. Bytes cross this seam; typed messages are encoded in
//! `io`.

use crate::io::Full;
use crate::launch::{Plan, Refused};
use crate::run::Outcome;
use crate::sched::{Event, Sched};
use crate::time::ClockId;
use crate::vocab::{End, WorkerId};
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::any::TypeId;

/// The launch's pool, a `PoolCore<P>` (worker.rs), as the backend holds it.
pub(crate) type PoolRef = Arc<dyn crate::worker::ErasedPool>;

/// What a leader edit writes.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Target {
    /// Worker w's state: every field (sched.rs `STATE`).
    Worker(usize),
    /// The pool: the POOL bit, in every worker.
    Pool,
}

pub(crate) trait Backend {
    /// The state of one launched run, owned by the leader.
    type Run;

    /// Whether the backend follows the scheduler's choice exactly (sched.rs `Sched::choose`): one
    /// step at a time, each costing 1 in service, so a trace replays against the model choice for
    /// choice and shares are exact to a step. A backend that runs steps at once keeps the safety
    /// clauses (CONTRACT.md, S1-S6, S9) and not the choices.
    const EXACT: bool = false;

    /// How many topologies one process can launch and join. A backend whose workers are processes of
    /// their own ends them with the run, and what ends the run for the leader ends it for good.
    const RUNS_PER_PROCESS: usize = usize::MAX;

    /// S4 for a leader in another process (the handshake): the fields it asks this worker to hold,
    /// 0 when it asks none. The agent loop holds them (`Event::Hold`), answers
    /// `worker_edit_held(true)` once no step touching them runs, and, once the request is 0 again,
    /// gives them back (`Event::Edit`) and answers `worker_edit_held(false)`. A backend whose leader
    /// edits in the workers' process never asks.
    fn worker_edit_request() -> u64 {
        0
    }

    /// Tell the leader this worker holds (true) or gave back (false) the fields it asked for.
    fn worker_edit_held(_held: bool) {
        unreachable!("trame: no remote edit was asked")
    }

    /// M1: `layout.size()` bytes of the domain of this process's launch, for a builder or an edit
    /// (`domain.rs`, arena mode). `None`: this process's heap is the domain (or no launch
    /// yet). A full domain answers a null pointer, which the allocation reports (M6).
    fn domain_alloc(_layout: core::alloc::Layout) -> Option<*mut u8> {
        None
    }

    /// Whether a domain is a memory several processes of the host share, at the same addresses (the builder's
    /// process builds a state that others adopt). Then a state may own only blocks of the domain (domain.rs
    /// `in_domain`). A backend whose one process is the domain answers false.
    fn has_domain() -> bool {
        false
    }

    /// Whether `p` lies in a domain of this process, so `domain_dealloc` frees it.
    fn domain_contains(_p: *mut u8) -> bool {
        false
    }

    /// Free a block `domain_alloc` answered.
    ///
    /// # Safety
    /// `p` came from `domain_alloc` with `layout`, and is freed once (CONTRACT.md, M1).
    unsafe fn domain_dealloc(_p: *mut u8, _layout: core::alloc::Layout) {
        unreachable!("trame: a heap domain owns no block")
    }

    /// This process's host (CONTRACT.md F1). A backend whose deployment is one host answers 0.
    fn host() -> u32 {
        0
    }

    /// The number of hosts of the deployment; hosts are numbered 0..hosts.
    fn hosts() -> u32 {
        1
    }

    /// The workers of host `h`, the leader not counted (INTERFACE.md 6): what the hosts hold once they have
    /// discovered each other, before that what the launcher supplied (TRAME_WORKERS), else `None`.
    fn workers(h: u32) -> Option<u32> {
        crate::backends::supply::supplied(h)
    }

    /// The bytes of memory the host has free at this call, for the share a builder may take (INTERFACE.md 6,
    /// Definition (Memory of a host)): the smaller of the cgroup's headroom and the machine's, and what a launcher
    /// declared with `TRAME_AVAILABLE`. `None` where the backend cannot read one.
    fn host_available() -> Option<u64> {
        crate::backends::supply::available()
    }

    /// Whether this process is its host's leader (CONTRACT.md F1): only a leader has peers (F6). A backend whose
    /// host is one process answers true. Needs the hosts to have discovered each other, not a launch.
    fn is_leader() -> bool {
        true
    }

    /// The leader of this host gives `bytes` to every other process of the host, which receive them; the
    /// leader gets its own back. Collective over the host: every process of it calls this, in the same order.
    /// A backend whose host is one process answers `bytes`.
    fn share(bytes: &[u8]) -> Vec<u8> {
        bytes.to_vec()
    }

    /// Send `bytes`, a message of tag `tag` (F4), to the leader of host `to` on the peer channel
    /// (F6), from the leader, before or after a launch. A host is not its own peer. A backend whose
    /// deployment is one host has no peer.
    fn peer_send(to: u32, _tag: u64, _bytes: &[u8]) -> Result<(), Full> {
        panic!("trame: host {to} is not a peer of this host")
    }

    /// Block until a peer message may have arrived for this leader, so that a `peer_recv` before a launch waits for
    /// an event instead of polling. Returns at once when one is already held.
    fn peer_wait() {}

    /// Take the next peer message of tag `tag` into `out`; answers the host it came from.
    fn peer_recv(_tag: u64, _out: &mut [u8]) -> Option<u32> {
        None
    }

    /// Check that every process of the launch built the same plan, before the local checks run. A
    /// backend with one process has nothing to agree on. A backend with several processes makes this
    /// a collective: every process calls it, in the same order, and every process gets the same answer.
    fn agree(_plan: &Plan) -> Result<(), Refused> {
        Ok(())
    }

    /// Accept or refuse a checked plan. A backend that accepts has allocated everything the plan
    /// needs, and no step has started yet.
    fn launch(plan: Plan) -> Result<Self::Run, Refused>;

    /// This worker.
    fn worker_me() -> WorkerId;

    /// Send `bytes` of the message type `ty` (named `name` in messages) from this worker to `to`.
    /// Panics when this worker has no such route.
    fn worker_send(to: End, ty: TypeId, name: &'static str, bytes: &[u8]) -> Result<(), Full>;

    /// Take the next frame of type `ty` addressed to this worker into `out`, which has the size of
    /// that type. Answers `false`, and leaves `out` alone, when there is no frame. Allocates nothing.
    fn worker_recv(ty: TypeId, out: &mut [u8]) -> bool;

    /// Whether a frame of type `ty` is addressed to this worker.
    fn worker_offer(ty: TypeId) -> bool;

    /// The index of the route from this worker to `to` with type `ty`, among this worker's outgoing
    /// routes in plan order, or None. A `Status` names rooms by this index (status.rs).
    fn worker_route(to: End, ty: TypeId) -> Option<usize>;

    /// The incoming counterpart of `worker_route`: the index of this worker's first incoming route of
    /// type `ty`, among its incoming routes in plan order, or None. The debug dump names a received
    /// frame's route by this index (src/debug.rs); no other code uses it, and a build without the
    /// debug cfg can see that from nowhere, so the method carries its own allowance. The default
    /// answers None: a backend that does not number its receive side needs no stub of its own.
    #[allow(dead_code)]
    fn worker_incoming(_ty: TypeId) -> Option<usize> {
        None
    }

    /// Whether the outgoing route at `route` (see `worker_route`) has room for a send: fewer frames
    /// than its capacity, or a lossy route. Panics when this worker has no such route.
    fn worker_room(route: usize) -> bool;

    /// The run's change counter, as seen by this worker: it moves on every act that can change a wait
    /// condition of this worker (a frame, room, a leader act). An agent reads it before it checks the
    /// conditions and passes it to `worker_idle`, so a change between the two is not missed (S3).
    fn worker_epoch() -> u64;

    /// Block until the counter differs from `epoch`.
    fn worker_idle(epoch: u64);

    /// This worker's clock: its identity, and the nanoseconds since the run started.
    fn worker_now() -> (ClockId, u64);

    /// The same reading, taken by `send` to stamp a message to the leader. A backend whose `worker_now` is a
    /// scheduling point answers it without one, so a send passes the turn only once.
    fn worker_stamp() -> (ClockId, u64) {
        Self::worker_now()
    }

    /// Whether the leader stopped the run, for a backend whose leader cannot reach the worker's
    /// scheduler directly (it runs in another process). The reference agent polls it at each round.
    fn worker_stop_requested() -> bool {
        false
    }

    /// The agent's turns, told under the worker's lock, for a backend that shows a worker stuck from
    /// another process (INTERFACE.md 5, Deadlock): a step starts, a step ends, or an agent is about to
    /// idle with no step running, at `epoch`. Under the lock, so a quiet
    /// mark is never told after a start that followed it. A backend whose workers share the leader's process decides stuckness itself.
    fn worker_mark_start() {}

    fn worker_mark_end() {}

    fn worker_mark_quiet(_epoch: u64) {}

    /// Leave the worker without a result of this agent's own: another agent's step unwound mid-way
    /// (the run aborts), so this agent must not run on. Unwinds with the backend's marker.
    fn worker_abandon() -> !;

    /// Execute a keyed `parallel!` fold (INTERFACE.md 5.4). The implementation owns the key check:
    /// every `key(item) < slots.len()` is verified before the item's own block of 256 items runs, so
    /// a bad key aborts after earlier blocks have run, and the items of one key fold in input order.
    /// Default: CPU SIMD-aware dispatch (`crate::__rt::dispatch_cpu`), which checks and folds in one
    /// pass over 256-item blocks and proves non-aliasing on contiguous-key runs (`ks[i] == base + i`)
    /// so LLVM vectorizes `f` under `lanes-avx2`/`lanes-avx512` with bit-identical results, folding
    /// arbitrary keys in input order. An accelerator backend (GPU, FPGA, manycore) overrides this
    /// hook to execute the item fold on its device.
    fn worker_parallel<I, S, C, K, F>(key: K, f: F, cx: &C, items: &[I], slots: &mut [S])
    where
        K: Fn(&I) -> usize,
        F: Fn(&I, &mut S, &C),
    {
        crate::__rt::dispatch_cpu(key, f, cx, items, slots);
    }

    /// Execute a positional `parallel!` fold (INTERFACE.md 5.4, `key = index`), after the surface has
    /// verified `items.len() <= slots.len()`: item i folds into slot i, disjoint by construction, in
    /// input order. Default: the CPU contiguous path (`crate::__rt::dispatch_positional`), one
    /// `run_contiguous` over `items` and `slots[..items.len()]`, which LLVM vectorizes under
    /// `lanes-avx2`/`lanes-avx512` with bit-identical results. An accelerator backend overrides this
    /// hook to execute the fold on its device.
    fn worker_parallel_positional<I, S, C, F>(f: F, cx: &C, items: &[I], slots: &mut [S])
    where
        F: Fn(&I, &mut S, &C),
    {
        crate::__rt::dispatch_positional(f, cx, items, slots);
    }

    /// Send from the leader to `to`. Panics when the topology has no such route.
    fn leader_send(run: &Self::Run, to: WorkerId, ty: TypeId, name: &'static str, bytes: &[u8]) -> Result<(), Full>;

    /// Take the next frame of type `ty` addressed to the leader into `out`, as `worker_recv` does.
    fn leader_recv(run: &Self::Run, ty: TypeId, out: &mut [u8]) -> bool;

    /// Edit worker `w` (S4): run `f` while no step of `w` runs. Answers false, without running `f`,
    /// when `w` already has a result.
    /// A pool edit (P2) answers true.
    fn leader_edit(run: &Self::Run, target: Target, f: &mut dyn FnMut()) -> bool;

    /// Stop every worker (S5). Returns at once; `leader_join` waits for the results.
    fn leader_stop(run: &Self::Run);

    /// Block until the leader's counter differs from `seen`, and answer the new value. It moves on
    /// every act that can change the leader's wait: a frame to the leader, a worker's result, an abort.
    fn leader_wait(run: &Self::Run, seen: u64) -> u64;

    /// Wait until every worker has a result, and return them in declaration order. After it returns,
    /// no step of the run runs again, so the leader may take the states.
    fn leader_join(run: Self::Run) -> Vec<Outcome>;

    /// `leader_join`, then every worker's trace with its initial model, if the launch asked for traces
    /// (S9); complete, since nothing runs.
    fn leader_join_traced(run: Self::Run, workers: usize) -> (Vec<Outcome>, Vec<Option<(Sched, Vec<Event>)>>);
}

/// The backend this build selected.
pub(crate) type Selected = crate::backends::selected::Selected;
