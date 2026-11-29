# The debug dump

An opt-in, compile-time record of every trame primitive: what a run did, as metadata, in memory while it runs and in a binary file when it ends. It exists to debug a program's *behaviour* — which step ran when, what a worker sent and received, where a leader waited — without changing the program. It records no message payloads and no step results: metadata only.

The switch is the `--cfg debug_dump` rustc cfg, off by default. It is not a cargo feature: the backends, not the features, decide what a build is, and the dump is orthogonal to them. Every cfg that has to do with the dump lives in `src/debug.rs`; the rest of the tree records with one-line calls that compile away when the cfg is off.

## Build

```
RUSTFLAGS='--cfg debug_dump --cfg trame_checked' cargo build --no-default-features --features <backend>
```

`trame_checked` is not required by the dump, but the two belong together in practice: the dump answers questions about a run the checked build replays. A debug_dump build has not passed the driver's step checks (CONTRACT.md M4): recording adds effects a step's body would not otherwise have — the cursor `fetch_add` and a 32-byte store — so a build with the dump on is a debugging build, not a certified one.

## Environment

| variable            | default  | meaning                                                                |
|--------------------|----------|-----------------------------------------------------------------------|
| `TRAME_DUMP_DIR`    | unset    | where the `h<host>-r<rank>.dump` files and the `manifest-h<host>.json` sidecars are written. Unset: the process records nothing. |
| `TRAME_DUMP_BYTES`  | 268435456 | the arena's size in bytes. Unreadable or absurd: the default, clamped to [4096, isize::MAX). |

The launchers pass their run's `--out` directory as `TRAME_DUMP_DIR` when the program sets none (each backend's `launch`), so a dump lands beside the run's outputs when the program was built with the cfg.

## The file

One file per process: `h<host>-r<rank>.dump` in `TRAME_DUMP_DIR`, the host and rank of the header, so a directory's files sort by host then rank. Beside them, one symbol manifest per host, `manifest-h<host>.json` (below), so the readers can print names instead of raw tags and indices; a reader without manifests still works, and the earlier runtime's `rank<rank>.dump` naming is read by the same tools (`check/debug/read.py` falls back to it when a directory has no `h*-r*.dump`; a `.tmp` file, a dump being written, is never read). A 52-byte header, then `count` records of 32 bytes, all little-endian:

| offset | size | field                  |
|--------|------|------------------------|
| 0      | 8    | magic `TRAMEDMP`       |
| 8      | 4    | format version u32 = 1 |
| 12     | 2    | host u16               |
| 14     | 2    | rank u16               |
| 16     | 8    | launch id u64           |
| 24     | 8    | arena size u64          |
| 32     | 4    | record size u32 = 32    |
| 36     | 8    | count u64               |
| 44     | 8    | t0 wall clock u64       |

The launch id is the process's `t0` as nanoseconds since the epoch (`SystemTime`), so it also names the run: files of one directory with the same t0 are one launch. One record:

| field  | type | meaning                                      |
|--------|------|----------------------------------------------|
| t      | u64  | nanoseconds since this process's launch      |
| a      | u64  | the op's first word (below)                  |
| b      | u64  | the op's second word (below)                  |
| rank   | u32  | this process's rank                          |
| host   | u16  | this process's host                          |
| agent  | u8   | the thread's agent id                        |
| op     | u8   | the op code (below)                          |

## The manifest

One JSON object per host, `manifest-h<host>.json` in `TRAME_DUMP_DIR`: the host's workers, their steps and the topology's routes as the plan resolved them, so `timeline.py` / `stats.py` / `diagnose.py` print `Token` and `w0->w1` where the raw record carries a tag and an index. From the ring example below, two workers of the four and their two kinds of route:

```json
{"version":1,"host":0,"hosts":1,"pool":"()",
 "workers":[{"id":0,"state":"ring::Hop","steps":["hop"],
             "step_info":[{"name":"hop","reads":1,"writes":1}],"has_stop":false},
            {"id":1,"state":"ring::Hop","steps":["hop"],
             "step_info":[{"name":"hop","reads":1,"writes":1}],"has_stop":false}],
 "routes":[{"id":0,"from":"w0","to":"w1","tag":9600620431234051292,"type":"ring::Token",
            "size":4,"cap":1,"lossy":false,"from_out_idx":0,"to_in_idx":0},
           {"id":1,"from":"w0","to":"Leader","tag":11453855225316045,"type":"ring::Report",
            "size":24,"cap":1,"lossy":false,"from_out_idx":1,"to_in_idx":null}]}
```

`workers` is the host's workers in plan order: the state's type name, the step names (a step index in a STEP_* record names this list, per worker), each step's field masks in `step_info` (`reads` and `writes`, the `u64` sets the scheduler uses: bit k a state field, bit 63 the pool), whether the state has a stop. `routes` is the topology: `id` is the RouteId the RELAY_* records use; `from`/`to` name the endpoints (`w<k>`, or the leader); `tag`/`type` the payload type; `from_out_idx`/`to_in_idx` are the route's index in the sender's outgoing routes and the receiver's incoming routes — the numbers SEND and RECV_HIT record. `check/debug/read.py` (`read_manifests`) loads them; a worker, step, route or tag the manifests do not name falls back to the raw number, never to an error.

## The ops

"Route id" has two numberings, and the table says which one. A worker-side send, receive or room names the route as `Backend::worker_route` numbers it: the index among *this worker's outgoing routes* in plan order, the same number `Status::room` waits on. A cross-host lane names the route by its `RouteId`: the route's index *in the topology*, the same on both hosts. A "type tag" is the F4 tag of the message type in hand — `io::tag::<M>()` of the payload type `M`, also on a route to the leader, where the wire type is `Wire<M>`.

| code | op          | a                             | b                                    |
|------|-------------|-------------------------------|--------------------------------------|
| 1    | STEP_START  | step index                    | 0                                    |
| 2    | STEP_END    | step index                    | status: 0 progress, 1 wait, 2 done, 3 error, 4 fresh |
| 3    | SEND        | type tag                      | outgoing route id                    |
| 4    | SEND_FULL   | type tag                      | outgoing route id                    |
| 5    | RECV_HIT    | type tag                      | first incoming route id of the type  |
| 6    | RECV_MISS   | type tag                      | 0                                    |
| 7    | WAIT        | flags: bit 0 frame, bit 1 room   | room mask: bit k = outgoing route k |
| 8    | WAKE        | epoch before the idle         | epoch after the wake                 |
| 9    | EDIT        | target: 1 worker, 2 pool, 3 not run | worker index, 0 for the pool (a=3: u64::MAX for the pool) |
| 10   | STOP        | 0                             | 0                                    |
| 11   | JOIN        | workers of the run            | 0                                    |
| 12   | PEER_SEND   | host sent to                  | peer message tag                     |
| 13   | PEER_DRAIN  | messages moved into pending   | arrivals so far                      |
| 14   | PEER_WAIT   | 0                             | 0                                    |
| 15   | SHARE       | bytes shared                  | 0                                    |
| 16   | RELAY_IN    | lane's RouteId                | frame bytes                           |
| 17   | RELAY_OUT   | lane's RouteId                | frame bytes                           |
| 18   | EPOCH_BUMP  | epoch word's byte offset      | epoch value after the bump            |
| 19   | DROP        | records dropped               | 0                                    |
| 20   | MARK        | user marker                   | 0                                    |
| 21   | LEADER_SEND | type tag                      | to-worker index, bit 32 set when the route was full |
| 22   | LEADER_RECV | type tag                      | hit (1) or miss (0)                  |
| 23   | PANIC       | worker index, u64::MAX unknown | 0                                   |
| 24   | REFUSED     | code 1..=11 (below)           | the worker the refusal names, when it names one |
| 25   | DEADLOCK    | worker index or u64::MAX      | waiting step mask: bit k = step k    |
| 26   | EDIT_HOLD   | target: 1 worker, 2 pool      | worker index, 0 for the pool         |

A WAIT is recorded after the STEP_END that declared it, so a waiting worker's tail reads STEP_END(wait), WAIT, and the wait's end is the next record that is not a STEP_END. A v1 dump recorded the WAIT before its STEP_END, with `a` in 0/1/2 = wait(∅)/room/frame and `b` the room's type tag; the readers measure both layouts (`read.py` tells them apart by `b`: a type tag is a 64-bit hash, a room mask a handful of bits — the split sits at 2^20, and `--raw` always shows the integers). LEADER_SEND / LEADER_RECV are the leader's side of a report route: the send to a worker (bit 32 of `b` says the route answered `Full`) and the take of its answer. PANIC records a worker's panic aborting the run, DEADLOCK the runtime declaring a worker's steps never runnable (INTERFACE.md 5, Deadlock); both name the worker where the side that records knows it, and both dump at the report, like a panic (Triggers). REFUSED records a launch-time refusal (topology.rs `launch`), one code per variant of `Refused`, in its order:

| code | variant       | what was refused                                   |
|------|---------------|----------------------------------------------------|
| 1    | UnknownWorker | a worker index the plan does not name              |
| 2    | Duplicate     | a worker id declared twice                         |
| 3    | ZeroCapacity  | a route or pool of capacity 0                      |
| 4    | TwoOwners     | a resource two owners claim                        |
| 5    | PoolType      | a pool whose element type does not match its taker |
| 6    | Alloc         | the global allocator is not `trame::Alloc` (domain.rs) |
| 7    | Share         | a builder took more than its worker's share of the host's memory |
| 8    | PoolUnset     | a take from a pool never set                       |
| 9    | Unset         | a read of state never set                          |
| 10   | CpuFeature    | a CPU feature the host lacks                       |
| 11   | Backend       | an operation this backend does not support         |

EDIT_HOLD is written when the leader asks for the hold, before the backend has it. EDIT is written after the edit's function returns, while the backend still holds the fields; the release follows. The pair measures what an edit cost the run (the wait for running steps to end, then the function), which `diagnose.py` sums and reports when it is long. Because EDIT lies inside the hold, a step the dump shows running at an EDIT ran inside the hold (Verify). An edit whose function did not run, the worker already having a result, closes its EDIT_HOLD with EDIT `a=3` and claims nothing about the steps then running.

Where a user marker comes from: `trame::mark(n)`, a name that exists only in a `--cfg debug_dump` build (so a build without the cfg has the surface it had before). A step may call it: one atomic and a 32-byte store.

Records a backend has no call site for never appear in its files: a single-process host records no WAKE, EPOCH_BUMP, PEER_* or RELAY_*; a host of several processes records all of them. `b` of RECV_HIT names the *first* incoming route of the type in plan order: a fan-in of one type from several senders is named by that first route, because the receive's surface does not know the sender. Frames that arrive on a lane but are never taken, and frames a pending lossy lane drops at the end of a run, record nothing.

## Recording

Each process boots one arena of `TRAME_DUMP_BYTES` bytes at its launch (64-aligned, never freed). The arena is allocated with `std::alloc::System` directly, not through the program's `trame::Alloc`, so it lands in no domain and counts towards no worker's memory share (CONTRACT.md M8): the dump measures the run without being part of what the run's refusals budget for. Recording is one `fetch_add` of 32 on the arena's cursor and a 32-byte store: no allocation, no lock, no syscall (the timestamp is a vDSO `CLOCK_MONOTONIC` read on Linux), never blocking. The last 32 bytes of the arena are reserved: when the arena fills, records stop being written and are only counted, and the dump ends with one DROP record — the reserved slot — saying how many were counted. `t` is nanoseconds from the process's launch, so timestamps are monotonic per process.

A record's fields land first and its `op` code last, as one release store; a dump reads `op` first, as one acquire load, and skips a slot whose `op` is still 0. A dump concurrent with recording therefore writes either whole records or none of a slot, never a torn one.

The dump's write is ordinary file I/O: `File::create`, the kernel's writes, a rename. What the dump itself does not do is allocate through the program's allocator: the file names (`h<host>-r<rank>.dump`, the manifests, their `.tmp`s) are formatted into fixed buffers on the stack, and the records stream through one, so a dump works while the run is out of memory or its domain is full.

Agent ids are one byte per thread of the process, dense: 0 is the main thread, and the threads a backend spawns take the ids the backend names where each thread starts — the reference backends name worker `k`'s thread `k+1`, deterministically, so an agent id always means the same worker however the threads' starts race. The 256th and later threads share 255.

## Triggers

A dump writes the file from the arena, and overwrites what an earlier dump wrote:

- at `Run::join` and the checked `join`, after the JOIN record;
- when a worker's panic aborts the run, at the leader's report of it, on both backends; a worker rank of a multi-process host dumps at its own exit, which every worker rank reaches;
- on `SIGUSR1`: the handler only sets an `AtomicBool` (async-signal-safe: no allocation, no syscall), and an agent loop that passes its cheap poll — `debug::check_requested()` — writes the file. The reference scheduler's agent loop has the poll, and so do a single-process leader's wait and a multi-process leader's wait.

The SIGUSR1 snapshot is how a hung run gets read on a multi-host machine (Grid'5000 and its kin): `mpirun` relays SIGUSR1 to its ranks, so `kill -USR1 <mpirun pid>` from the head node snapshots the whole job into the shared `TRAME_DUMP_DIR`; where a launcher does not relay the signal, send it to each host's ranks directly (`ssh <node> pkill -USR1 -f <binary>`). The run keeps going — the snapshot is a copy, not a stop — and each rank writes its own `h<host>-r<rank>.dump` plus the hosts' `manifest-h<host>.json`. The handler is installed without `SA_RESTART`, so a SIGUSR1 that lands while a syscall sleeps makes it answer `EINTR` when the handler returns — the run's own waits included, which is what makes the dump prompt. Rust's std retries its own waits, but a user thread blocked in a raw syscall sees the `EINTR` and must handle it. Copy the directory off the cluster and read it with the tools below; a snapshot of a run that never reached `join` has no JOIN record, which `diagnose.py` reports as INCOMPLETE / HUNG RUN rather than as an error in itself.

## Honesty

- `t` is nanoseconds since this process's launch. Across processes of one host the header's `t0` aligns them on the kernel's wall clock; across hosts the alignment is as good as the hosts' clock sync. `timeline.py` prints times from the earliest aligned point of the directory.
- A dump caught by SIGUSR1 may include a record another thread is writing mid-write. The dumps at join and at a rank's exit happen after the threads have stopped recording.
- The metadata says what was sent and when, never what: no payloads, no state.
- A run that ends without `join` and without an abort writes no dump (only a leader's run knows it ended); the SIGUSR1 poll covers the wait loops listed above, and a thread parked in a wait may serve the signal later than the thread that runs.
- Recording costs one atomic and a store on the hot paths it covers; the dump does not measure latency-free programs, it measures what the program did anyway.

## The tools

The suite lives in `check/debug/`, plain `python3`, no packages. A program's flake takes trame's `debugTools` (`nix/export.nix`) and gets `read`, `timeline`, `stats`, `diagnose` on PATH; the `trame` CLI's `trame debug diagnose DIR` / `stats` / `timeline` run the same three. The build turns the dump on with `debugDump = true` in the backend call of `nix/export.nix` (which adds `--cfg debug_dump`).

- `read.py` — the format as a module: the op table, `read_dump` (hardened: a truncated or partial file yields the records that are there plus a stderr warning, never a crash; zeroed slots a SIGUSR1 snapshot caught mid-write are skipped), `read_dir` (the `h*-r*.dump` naming, the legacy `rank*.dump` when a directory has only that, a warning when a directory mixes launches) and `read_manifests` — the manifests as lookup methods: `tag_name`, `step_name`, `route_desc`, `out_route_desc` / `in_route_desc`, `worker_of` (on a host of one process, agent 0 is the leader and agent k+1 is worker k; on a host of several, the per-host local rank — rank less the host's first rank — decides: local ranks 0..W-1 are the workers and the last local rank is the leader, on every host alike).
- `timeline.py DIR [--host N ...] [--rank N ...] [--agent N ...] [--op NAME|N ...] [--since NS] [--until NS] [--limit N] [--raw]` — one merged chronological timeline, times in nanoseconds from the earliest aligned point, each record with a resolved detail column ("SEND Token -> w0->w1"); `--raw` shows the raw `a`/`b` integers instead.
- `stats.py DIR [--top N]` — per-op and per-agent counts, the longest WAIT intervals (WAIT to the agent's wake, with what was waited on: `frame`, `room[w0->w1 (Token)]`, `void`), SEND_FULL backpressure per resolved route, PEER_* gaps, EDIT_HOLD -> EDIT pauses, the leader's events (LEADER_SEND with its full count, PANIC, REFUSED, DEADLOCK), and per-worker step throughput with the imbalance among workers of one state type.
- `verify.py`, `fsm.py` — the contract check and the observed automaton (Verify, below).
- `diagnose.py DIR [--json] [--no-fail]` — the root-cause analyzer over a whole directory: run summary (hosts, records, span, dropped records, truncated files, whether JOIN was reached — no JOIN reads INCOMPLETE / HUNG RUN), fatal events with a hint each (PANIC; REFUSED with its variant; DEADLOCK with the worker and the steps), hang analysis (for every agent still blocked at the dump's end, what it waits on, resolved through the manifests, with wait cycles named as cycles — "w0 waits for room on w0->w1 (Token) while w1 waits for room on w1->w0 (Token)" — and frame waits whose sender never sent or already ended), backpressure (SEND_FULL ratios per route with its capacity), starvation and busy-polling (RECV_MISS without WAIT), cross-host stalls (long PEER_WAIT gaps, RELAY_IN/RELAY_OUT asymmetry) and edit pauses. Exit 0 for a clean run, 1 when a fatal or hang issue was found, so a script can gate on it; `--json` prints the report as one object, and `--no-fail` forces the exit to 0.

## Verify

`check/debug/verify.py DIR [--json] [--strict] [--epsilon-us US]` checks a dump against the scheduling and transport clauses of CONTRACT.md. The dump is not the S9 trace. The S9 trace (`sched::Event`, replayed by `sched::check` against the model, tests/conformance.rs) is recorded under the worker's slot lock and is linearizable by construction. The dump is lock-free, one buffer per process, with clock timestamps. What it proves follows from where each record is written (src/worker.rs, src/run.rs):

```
Start_model    <= STEP_START_dump <= STEP_END_dump <= End_model    one run of a step
Hold_acquired  <= EDIT_dump      <= Release                        EDIT is written inside the hold
Stop_model     <= STOP_dump                                        STOP is written after the stop
```

Each agent's records are in program order in its file. Inside one file every `t` comes from one clock. Across files, `t0` aligns processes only up to an error ε, so an overlap or an order between records of two files counts only past ε (`--epsilon-us`, default 100 µs); across hosts ε must cover the hosts' clock sync. A finding is a **violation** when it follows from these inequalities and a **suspect** when it needs an order the dump does not establish. A check that needs complete records is **skipped**, and said so, on a host with a DROP record or a truncated file, and on agent id 255, which several threads share.

| clause | kind | what the dump shows |
|--------|------|---------------------|
| S1 | violation | two dumped runs of one worker overlap and their `step_info` masks conflict, or one step's runs overlap each other |
| S4 | violation | a worker edit's EDIT inside a dumped run of a step of that worker |
| P2 | violation | a pool edit's EDIT inside a dumped run of a step that reads the pool |
| S8 | violation | an agent starts a step after its own step returned Err |
| DONE | violation | a step starts after a run of it returned Done (a restart, or two overlapping runs) |
| T2 | violation | SEND_FULL on a lossy route; a send on a route the manifest does not give that worker, or with another tag |
| T3 | violation | a receive on an undeclared incoming route or with another tag; more frames of a tag received on a host than sent to it (local routes) |
| LIFE | violation | STEP_END with no open STEP_START on its agent or for another step; a start while the agent's step is open; a status outside 0..3 |
| E2 | violation | JOIN while a dumped run of the host is open |
| S5 | suspect | an ordinary step starts after its host's STOP |
| S8x | suspect | a step starts on another agent after a step of its worker returned Err |

Exit 1 on a violation, and on a suspect with `--strict`. Not checked: T1 (frames carry no sequence number, so order and at-most-once delivery are invisible), S2 and S6 (the dump does not record the wait conditions a start saw), S3 and the lossless half of T3 (liveness: a run that ends early cannot be told from one that loses a wake or a frame). `sched::check` on an S9 trace covers S1–S6; the dump verifier is for runs where no trace was asked for: a release build, many hosts, a SIGUSR1 snapshot.

`check/debug/verify_selftest.py` is the verifier's own test: a clean synthetic run, and single-point mutants of it, each of which must yield exactly its clauses (no miss, no extra). `check/debug/mutants.sh <backend>` builds `check/programs` under each of the backend's mutants (`src/backends/<b>/mutants`) with the dump on, and tabulates what each program printed against what `verify.py` found: it measures which broken backends the dump can see.

`check/debug/fsm.py DIR [--mermaid | --dot | --tla]` writes the automaton each worker was observed to follow: states RUN(step), PROGRESS, WAIT(what), DONE, ERR, DEADLOCK, ABORT, the transitions with counts and median and maximum dwell, and the observed message edges. `--tla` emits a TLA+ module (`Init`, `Next`, `TypeOK`) whose behaviours are exactly the observed transitions, a model to compare with INTERFACE.md 5.3 or to check properties on, not a proof about the program: it contains what this run did and nothing it could have done.

## A worked example

`examples/ring.rs`, four workers passing a token three rounds and reporting to the leader:

```
$ RUSTFLAGS='--cfg debug_dump --cfg trame_checked' cargo build --no-default-features --features <backend> --example ring
$ rm -rf /tmp/ring && TRAME_DUMP_DIR=/tmp/ring ./target/debug/examples/ring
worker 0 total 9
worker 1 total 8
worker 2 total 7
worker 3 total 6
outcomes: [Returned, Returned, Returned, Returned]
$ python3 check/debug/timeline.py /tmp/ring --op STEP_START --op SEND --op RECV_HIT --op STEP_END --op JOIN --limit 11
# timeline of /tmp/ring: 61 record(s), t in ns from the earliest aligned point; detail (names via the manifests)
           t  rank host  ag  op           detail
      575021     0    0   1  STEP_START   hop
      826665     0    0   4  STEP_START   hop
      939824     0    0   2  STEP_START   hop
     1007008     0    0   3  STEP_START   hop
     1027947     0    0   1  SEND         Token -> w0->w1
     1057171     0    0   4  SEND         Token -> w3->w0
     1096173     0    0   2  SEND         Token -> w1->w2
     1116751     0    0   3  SEND         Token -> w2->w3
     1127521     0    0   1  RECV_HIT     Token on w3->w0
     1129865     0    0   1  STEP_END     hop -> progress
     1137239     0    0   1  STEP_START   hop
... 50 more
$ python3 check/debug/stats.py /tmp/ring
file h0-r0.dump: rank 0 host 0 96 record(s), arena 268435456 bytes, t0 1795811349212058426

per op:
  JOIN                  1
  LEADER_RECV          35
  RECV_HIT             12
  SEND                 16
  STEP_END             16
  STEP_START           16

per agent (host, rank, agent): records, worker
  host 0 rank 0 agent 0:         36  leader
  host 0 rank 0 agent 1:         15  w0 ring::Hop
  host 0 rank 0 agent 2:         15  w1 ring::Hop
  host 0 rank 0 agent 3:         15  w2 ring::Hop
  host 0 rank 0 agent 4:         15  w3 ring::Hop

longest WAIT intervals (WAIT to the agent's wake): 0 in total

SEND_FULL counts: 0 in total (16 SEND not full)

longest PEER_* gaps (between consecutive peer events of a rank): 0 in total

EDIT_HOLD -> EDIT pauses: 0 in total

LEADER_SEND: 0 in total, 0 full

per-worker step throughput (steps of one (host, rank, agent)):
  host 0 rank 0 agent 1 (ring::Hop): 4 steps in 1.043 ms (3835 steps/s, 0.261 ms/step)
  host 0 rank 0 agent 2 (ring::Hop): 4 steps in 0.737 ms (5427 steps/s, 0.184 ms/step)
  host 0 rank 0 agent 3 (ring::Hop): 4 steps in 0.693 ms (5772 steps/s, 0.173 ms/step)
  host 0 rank 0 agent 4 (ring::Hop): 4 steps in 0.817 ms (4895 steps/s, 0.204 ms/step)
$ python3 check/debug/diagnose.py /tmp/ring; echo $?
trame diagnose: /tmp/ring
  hosts [0], 1 file(s), 96 record(s), span 1.714 ms
  manifests: ['manifest-h0.json']
  JOIN reached

== 1. FATAL EVENTS: none

== 2. HANG ANALYSIS (agents blocked at the dump's end)
  none — every agent ended

== 3. BACKPRESSURE (SEND_FULL ratios)
  none — no SEND_FULL anywhere

== 4. STARVATION & BUSY-POLLING
  none

== 5. CROSS-HOST STALLS
  none

== 6. EDIT PAUSES
  none

verdict: CLEAN (exit 0)
0
```

The token's tag is `9600620431234051292` (`io::tag::<Token>()`), the report's `11453855225316045`, each worker's outgoing route 0 the token, route 1 the report to the leader; the last hops end with `STEP_END b=2` (done) and `JOIN a=4` comes from agent 0, the leader. The leader's own line is LEADER_RECV — its polling of the report route, mostly misses, four hits at the end. No WAIT and no RECV_MISS: this run hands each worker the token after the sender's step, so no receive ever misses — the dump says so, and it is true.
