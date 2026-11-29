# One slow unit, and the staleness it pushes onto the others

## 1 What was asked

A trame program runs several units that talk by messages; one of them is k times slower than the others. Where does the cost go?

This report measures two answers on one machine. In a pipeline of stages on lossless routes the cost lands on the other stages as idle time: the chain runs at the slow stage's rate and the fast stages sit waiting for room. On lossy routes it lands on the fast stages as staleness: they run on, receive older and older blocks, and only the delivery ratio falls. A third answer is the backend's: where the workers are one thread on one serialized baton, neither can happen, and the contrast measures that.

Both programs are examples of the root crate (`Cargo.toml`): `lab/bench/slow_pipe.rs` (`bench_slow_pipe`) and `lab/bench/slow_iter.rs` (`bench_slow_iter`). Each runs on any backend, on one host or two, is split into four steps over disjoint state fields, uses `trame::parallel!` (the iteration), and ends by a stop step (the iteration); `lab/stale/validate.sh` is the suite that says so.

## 2 The two programs

`bench_slow_pipe N WORK SLOW K CAP LOSSY` is a chain `w0 -> w1 -> w2 -> w3 -> leader` on four workers. `w0` produces N tokens numbered `seq`; every stage takes a token, spins WORK iterations of a fixed xorshift loop (K * WORK on stage SLOW), and sends it on; CAP is the capacity of the token routes, and LOSSY makes a route replace its oldest frame instead of answering Full. Each stage has four steps: `recv_tok` fills an inbound ring of 8 (on `w0` it is the producer), `work_step` takes one token, spins and puts it in an outbound ring of 8, `send_tok` puts the outbound ring on the route, and `report` sends the stage's counts to the leader. Each step is handed only the part of the state it needs, so `recv_tok` (inbound ring and in-counts) and `send_tok` (outbound ring and out-counts) touch no common field and the scheduler runs them at once. Weights 0.3, 1.0, 0.3 and 0.05 give the spinning step the service.

A stage does not end on "I have seen N tokens", because a lossy route drops some: it ends when it has the last number the producer sent (or, on `w0`, when it has produced the last), and that fact travels outward as a flag in each ring, so a stage behind a lossy route knows when nothing more will arrive.

`bench_slow_iter WORK SLOW K [SEED] [R] [ITERS] [TIME_CAP_S]` is asynchronous Jacobi on a strictly diagonally dominant 64x64 system of f64, its rows split over four workers of 16. The system comes from SEED, so the exact solution `x*` (Gaussian elimination with partial pivoting) is computed in each host's leader without any communication. A worker keeps the freshest block of each peer, copies it into its own 64-vector, runs one sweep of its 16 rows, spins WORK iterations (K * WORK on the slow worker) and publishes its block on a lossy route of capacity 1 to each peer; a report goes to the leader every R sweeps. The sweep is 16 positional items through `trame::parallel!`: `#[trame::item(key = index)]` folds row i into slot i, so the 16 rows are the independent work of one item function. Its three ordinary steps are `ingest` (inbound blocks), `sweep`, and `emit` (outbound block and report), of which `ingest` and `emit` share no field; the stop step `fin` sends the last report when the leader's `Run::stop` ends the run.

## 3 How it was measured

Two backends, labelled by what they are rather than by name, because nothing in this tree outside `src/backends/` may name a backend (`nix build .#checks.x86_64-linux.no-backend-names`). `multiproc` is the backend whose descriptor declares `splits = [ 1 2 ]; deterministic = false`: one OS process per worker, so four workers are four processes on four cores. `reference` is the one whose descriptor says `reference = true; splits = [ 1 ]; deterministic = true`: four workers are threads of one process, scheduled one at a time through the backend's baton. `grep -l 'splits = \[ 1 2 \]' src/backends/*/backend.nix` and `grep -l 'reference = true' src/backends/*/backend.nix` resolve the two labels to their directories.

One host runs all four workers; the two-host case (`--split 2`) runs two and two and crosses a host boundary between them. The two-host cases are what `lab/stale/validate.sh` exercises, to show the programs are not written against one host; the sweep itself is one host.

The calibration was fixed once and is written into the data files. One spin iteration costs about 20 ns in the pipeline and about 3 ns in the iteration; the pipeline pays a scheduler round per token on top, which is most of its per-token cost. `N = 800` and `WORK = 3500` put a `k = 1` pipe run near 0.08 s and a `k = 16` run near 1.0 s; `WORK = 680000` and `ITERS = 64` put a `k = 1` iteration near 0.16 s and a `k = 16` run near 2.7 s. Three repetitions per point, the run order shuffled with a seed (the md5 of the seed and the point), so a load that changes during the sweep is spread over the k values rather than over one end of them.

## 4 The pipeline: the price, and what a lossy route does instead

Thirty points, three repetitions each, one host of `multiproc` (one lossy point has two: an interrupted sweep wrote one row twice, and the duplicate was dropped). N = 800 tokens, WORK = 3500, the second stage slow.

On lossless routes:

| k | cap | tokens/s | delivery | wall (s) | reps |
|---|---|---|---|---|---|
| 16 | 1 | 850 | 1.000 | 0.941 | 3 |
| 16 | 8 | 822 | 1.000 | 0.974 | 3 |
| 16 | 64 | 829 | 1.000 | 0.965 | 3 |
| 8 | 1 | 1647 | 1.000 | 0.486 | 3 |
| 8 | 8 | 1627 | 1.000 | 0.492 | 3 |
| 8 | 64 | 1635 | 1.000 | 0.489 | 3 |
| 4 | 1 | 3707 | 1.000 | 0.216 | 3 |
| 4 | 8 | 3495 | 1.000 | 0.229 | 3 |
| 4 | 64 | 3313 | 1.000 | 0.241 | 3 |
| 2 | 1 | 7053 | 1.000 | 0.113 | 3 |
| 2 | 8 | 7003 | 1.000 | 0.114 | 3 |
| 2 | 64 | 6829 | 1.000 | 0.117 | 3 |
| 1 | 1 | 12698 | 1.000 | 0.063 | 3 |
| 1 | 8 | 13314 | 1.000 | 0.060 | 3 |
| 1 | 64 | 12298 | 1.000 | 0.065 | 3 |

On lossy routes:

| k | cap | tokens/s | delivery | wall (s) | reps |
|---|---|---|---|---|---|
| 16 | 1 | 1077 | 0.050 | 0.037 | 3 |
| 16 | 8 | 636 | 0.057 | 0.074 | 2 |
| 16 | 64 | 930 | 0.121 | 0.105 | 3 |
| 8 | 1 | 1605 | 0.070 | 0.034 | 3 |
| 8 | 8 | 1734 | 0.091 | 0.043 | 3 |
| 8 | 64 | 1718 | 0.158 | 0.068 | 3 |
| 4 | 1 | 344 | 0.024 | 0.044 | 3 |
| 4 | 8 | 3409 | 0.140 | 0.035 | 3 |
| 4 | 64 | 3675 | 0.246 | 0.058 | 3 |
| 2 | 1 | 7057 | 0.269 | 0.031 | 3 |
| 2 | 8 | 5595 | 0.245 | 0.038 | 3 |
| 2 | 64 | 5698 | 0.375 | 0.046 | 3 |
| 1 | 1 | 14015 | 0.499 | 0.029 | 3 |
| 1 | 8 | 11847 | 0.540 | 0.035 | 3 |
| 1 | 64 | 15054 | 0.781 | 0.039 | 3 |

The lossless panel of `lab/stale/figures/pipe.svg` is these numbers, and it says one thing: the wall time of the whole run follows k. 0.060 s at k = 1 and 0.974 s at k = 16 are a ratio of 16.2 for a slow unit 16 times slower, at every capacity, with all 800 tokens delivered and no gap at any stage. The chain runs at the slow stage's rate because each stage's outbound ring of 8 fills and its `send_tok` waits for room: the stage upstream of the slow one is answered Full 121 000 to 154 000 times over a k = 16 run, against 4 300 to 11 300 at k = 1, at every capacity, and the slow stage itself never is.

The spin counts say the work was where it was asked to be: at k = 16 the slow stage spins 44 800 000 iterations and the other three 2 800 000 each, exactly 16.00 times as much, at cap 1, 8 and 64 alike. So the k-fold wall time is the k-fold work of one stage, and no other stage's work changed.

The lossy panel is the other answer. The run does not get slower: 0.029 s at k = 1 and 0.037 s at k = 16 for cap 1, and the slow stage spins only 2 400 000 iterations at k = 16 instead of 44 800 000, because it is never given the tokens. What falls is delivery: 0.499 of the stream reaches the leader at k = 1 and 0.050 at k = 16 with cap 1, 0.540 and 0.121 with cap 64. A lossy route buys the fast stages their speed with the slow stage's input, and the price is paid in tokens, not in time.

The numbers do not show a threshold where one regime turns into the other: at every k the lossless route delivers all N and the lossy route delivers part of it, and the capacities 1, 8 and 64 differ by less than a factor of three except at k = 4 cap 1, where one repetition out of three delivered 0.010 and the median fell to 0.024.

## 5 The iteration: convergence time, and the age of the blocks a sweep used

Five points, three repetitions each, one host of `multiproc`. WORK = 680000, ITERS = 64 sweeps of the budget, the first worker slow, medians over the repetitions:

| k | converged at sweep | convergence (s) | wall (s) | p99 block age (sweeps) | max block age | final max error | reps |
|---|---|---|---|---|---|---|---|
| 1 | 16 | 0.034 | 0.144 | 2 | 3 | 3.82e-17 | 3 |
| 2 | 16 | 0.058 | 0.257 | 32 | 59 | 3.82e-17 | 3 |
| 4 | 16 | 0.118 | 0.501 | 128 | 186 | 3.82e-17 | 3 |
| 8 | 16 | 0.244 | 1.000 | 256 | 428 | 3.82e-17 | 3 |
| 16 | 16 | 0.493 | 2.060 | 512 | 933 | 3.82e-17 | 3 |

The convergence time follows k, and it is the *time*, not the sweep count: the leader saw its four blocks come within 1e-10 of `x*` at sweep 16 at every k, because the slow worker's sweeps are what the coupling needs, and each of its sweeps costs k times as much. 0.034 s at k = 1 and 0.493 s at k = 16 is a ratio of 14.5; the dotted line in `lab/stale/figures/iter.svg` is k times.

The blocks' age is where the slowness goes. At k = 1 a fast worker's p99 block age is 2 sweeps and its maximum 3: the workers advance together. At k = 16 the same worker's p99 is 512 sweeps and its maximum 933: the fast workers run a thousand sweeps past the slow one, on blocks that old. The slow worker's own age is *negative* (its peers are ahead of it): at k = 16 its mean is -509 sweeps over 195 samples, which is why the same table's `mean` column for that worker is negative and its p99 is 0.

Every point converged: the final max error is 3.8e-17 at k = 1 and at k = 16 against the Gaussian-elimination solution, and the leader reached 1e-10 before its budget at every k, so the staleness never cost the answer. That is the falsifiable part: a run that failed to converge would show that staleness of this size breaks asynchronous Jacobi on a diagonally dominant system. It does not, in 64 sweeps and at these sizes.

## 6 The serialized contrast

The same two programs at k = 1 and k = 8 on `reference`, the backend that runs the four workers as threads of one process through its baton, three repetitions each.

The iteration:

| label | k | convergence (s) | wall (s) | p99 block age | max block age | reps |
|---|---|---|---|---|---|---|
| multiproc | 1 | 0.034 | 0.144 | 2 | 3 | 3 |
| multiproc | 8 | 0.244 | 1.000 | 256 | 428 | 3 |
| reference | 1 | 0.442 | 0.884 | 2 | 2 | 3 |
| reference | 8 | 0.771 | 1.520 | 2 | 2 | 3 |

The pipeline (cap 8, lossless):

| label | k | tokens/s | delivery | wall (s) | reps |
|---|---|---|---|---|---|
| multiproc | 1 | 13314 | 1.000 | 0.060 | 3 |
| multiproc | 8 | 1627 | 1.000 | 0.492 | 3 |
| reference | 1 | 9229 | 1.000 | 0.087 | 3 |
| reference | 8 | 4648 | 1.000 | 0.172 | 3 |

The baton masks both effects. In the pipeline, k = 8 costs 2.0 times the wall time (0.087 s to 0.172 s) where `multiproc` pays 8.2 times (0.060 s to 0.492 s): the stages were never running at once, so the slow stage's extra work only adds its own share of the serial stream rather than starving the others. In the iteration, k = 8 costs 1.75 times (0.442 s to 0.771 s) against 7.2 times on `multiproc` (0.034 s to 0.244 s), and the p99 block age is 2 sweeps at both k: the baton runs one step at a time, so no worker can run ahead of another and no block can be old. The 2.0 and 1.75 are of the order of the arithmetic share of the slow worker: 8 times the work of one of four workers is 1 + 7/4 = 2.75 of the serial stream, and the iteration's coupling is not uniform, so its ratio is smaller.

The price of the mask is the absolute time. At k = 1 the serialized iteration takes 0.442 s against 0.034 s, and the serialized pipeline 0.087 s against 0.060 s: the same program, whose trame semantics do not change, is several times slower when its workers cannot run at once. Slowness that a serialized backend hides is still paid for, once, in every run.

## 7 The suite, and what it says

`lab/stale/validate.sh` runs itself once per directory of `src/backends/` with a launcher, inside that backend's shell, and then the tree-wide rules. Its output on this machine, on 2026-11-28:

```
PASS  build: both examples under --cfg trame_checked
PASS  slow_pipe split=1 k=8 cap=8 lossless: sink 800/800, 0 gaps
PASS  slow_pipe split=1 k=8: every stage forwarded what it received
PASS  slow_pipe split=1 k=8 cap=8 lossy: sink 73 + missing 727 = 800
PASS  slow_pipe split=1 k=8: every stage forwarded what it received
PASS  slow_pipe split=2 k=8 cap=8 lossless: sink 800/800, 0 gaps
PASS  slow_pipe split=2 k=8: every stage forwarded what it received
PASS  slow_iter split=1 k=1: final max error 3.816e-17 < 1e-10
PASS  slow_iter split=1 k=1: converged at sweep 16
PASS  slow_iter split=1 k=1: inside its time cap
PASS  slow_iter split=1 k=1: every worker did at least 64 sweeps
PASS  slow_iter split=1 k=8: final max error 3.816e-17 < 1e-10
PASS  slow_iter split=1 k=8: converged at sweep 16
PASS  slow_iter split=1 k=8: inside its time cap
PASS  slow_iter split=1 k=8: every worker did at least 64 sweeps
PASS  slow_iter split=1 k=8: concurrent workers, 509 sweeps against 65 on the slow unit
PASS  slow_iter split=2 k=8: final max error 3.816e-17 < 1e-10
PASS  slow_iter split=2 k=8: converged at sweep 88
PASS  slow_iter split=2 k=8: inside its time cap
PASS  slow_iter split=2 k=8: every worker did at least 64 sweeps
PASS  slow_iter split=2 k=8: concurrent workers, 503 sweeps against 65 on the slow unit
PASS  build: both examples under --cfg debug_dump
PASS  dump pipe: verify.py VERIFIED (2669372 record(s))
PASS  dump pipe: diagnose.py names no fatal event, no deadlock, no unfinished step, and JOIN was reached
PASS  dump iter: verify.py VERIFIED (33245 record(s))
PASS  dump iter: diagnose.py names no fatal event, no deadlock, no unfinished step, and JOIN was reached
PASS  dump iter: w0 at 47 steps/s vs w2 at 907 steps/s (19.2x) — the slow unit's workers diverge
PASS  audit: manifest step masks, step count and stop step
PASS  audit: slow_iter's sweep calls parallel! over 16 positional items (jacobi_row in the binary)
```

The block is the multi-process backend's child verbatim, with its `SKIP` lines and its verdict line left out (the line names the backend, which the tree's rule keeps out of this file); its verdict is `0 failed check(s)`, and so are the other backend's and the suite's. The other backend's `--split 2` cases are skipped, because its launcher runs one host.

Two verdicts are worth naming. The debug dumps of both programs verify with 0 violations (2 669 372 records for the pipeline, 33 245 for the iteration), and `check/debug/diagnose.py` answers `CLEAN` on both: no fatal event, no deadlock, no unfinished step, JOIN reached, and 3.8 M records of the pipeline's 98 % Full ratio on `w0 -> w1` where the backpressure is. The iteration's dump also names the divergence the sweep measures: `w0 at 47 steps/s vs w2 at 907 steps/s (19.2x)`.

The iteration's two-host case converges (3.8e-17 at k = 8 with two workers per host, the hop `w1 -> w2` crossing the host boundary) and the pipeline's delivers all 800 tokens across it, so neither program is written against one host. The two leaders of a two-host iteration stop their workers at one global sweep count, not two: each tells the other the fewest sweeps its own workers have done (`View` on the peer channel), and both stop when that number reaches the budget.

## 8 What the numbers cannot show

These are the criteria that would refute the reading, and the limits of what a run of this suite establishes.

A throughput ratio that does not approach k by k = 16 on a lossless route would refute "a lossless chain runs at the slow stage's rate"; the per-stage spin counts say which stage set the rate, and a slow stage with idle peers would show a ratio above one while the wall time stood still. A p99 block age of zero at k = 16 on `multiproc` would refute "the fast workers run ahead on stale data" and would mean the workers synchronize somewhere the program does not. A convergence time that grew more slowly than k would mean the iteration is not limited by the slow worker's sweeps.

A block's age is measured at the sweep that uses it, so a block arriving after a sweep is counted at the next one, and a worker's own block is never counted (it is not stale against itself). A peer that has sent nothing yet reads as iteration 0, which overstates its age in the first sweeps of a run.

`reference`'s staleness is not zero at k = 1: a worker scheduled in turn finds its peers' blocks one or two sweeps old. That is the baton, not a slow unit, which is why the contrast is at k = 1 and k = 8 only.

Nothing here measures a real slow unit: `k` multiplies an iteration count of arithmetic on one core, not a cache miss, a page fault or a network hop. Nothing here measures more than two hosts, more than four workers, or a route between two machines (the two-host case is two groups of ranks on one machine). The machine was shared with other sessions, so the absolute rates are not a quiet-machine figure; the ratios are within one session, one load and a shuffled order.

`parallel!`'s use is established statically: `lab/stale/validate.sh` finds the item function in the built binary and the call to `parallel!` in the source. The debug dump records no items, so no run proves that the fold ran in parallel, and the vector lowering of the item body is a build feature this sweep does not set.

## 9 Provenance

The commands, the machine, and the files every number comes from.

```
lab/stale/validate.sh                       # the suite: build, oracles, driver, dumps, audit, the name rule
nix develop .#<backend> --command lab/stale/run.sh <backend> multiproc --pipe      # the pipe sweep
nix develop .#<backend> --command lab/stale/run.sh <backend> multiproc --iter      # the iteration sweep
nix develop .#<backend> --command lab/stale/run.sh <backend> multiproc --dumps     # the k = 8 dumps
nix develop .#<backend> --command lab/stale/run.sh <backend> reference --contrast  # the serialized contrast
Rscript lab/stale/analyze.R --pipe lab/stale/data/slow_pipe.tsv --iter lab/stale/data/slow_iter.tsv --out-dir lab/stale
```

Machine: AMD Ryzen 5 PRO 4650U, 6 cores and 12 hardware threads, 12 of them available to a launch; `rustc 1.98.1 (48a229cea 2026-09-01)` in the sweep's shells, which the data files carry; the driver check runs under the pinned nightly that `trame-driver` links against. A launch of `multiproc` costs a fixed 2.3 s on an idle machine whatever the run costs, 0.5 s of it the launcher's rank probe, and several times that under load, so the sweep was run in pieces and took longer than the runs it measures; `/proc/loadavg` read between 5.8 and 10.9 on 12 threads while it ran (the iteration's data file records 5.78 at its start, `uptime` 10.45 during the pipeline's).

Files: `lab/stale/data/slow_pipe.tsv` and `lab/stale/data/slow_iter.tsv` (one row per configuration and repetition, behind comment lines that carry the command, the git revision, the rustc version, the CPU, the label, the seed and the calibration), their summaries `-summary.tsv` and `slow_pipe-share.tsv` (medians over the repetitions and the count of them, written by `analyze.R`), the figures `lab/stale/figures/pipe.svg` and `lab/stale/figures/iter.svg`, the dumps of one `k = 8` run of each in `lab/stale/dumps/` with the text output of `fsm.py`, `stats.py`, `verify.py` and `diagnose.py`, and `lab/stale/validate.sh`.
