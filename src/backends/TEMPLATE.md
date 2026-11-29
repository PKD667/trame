# Backend template

The end-to-end checklist for a new backend: one directory of `src/backends/`, discovered by the flake, by `build.rs` and by every check on their own. The seam is the trait `Backend` in `src/backend.rs`; the clauses it has to keep are `CONTRACT.md`; the one file that describes the backends one by one is `README.md` beside this. A backend's name appears nowhere else outside `src/backends/` — the flake check `no-backend-names` (`nix/names.nix`) fails the build when it does, so this template lives here, where the names may be written.

## 1. Directory layout

    src/backends/<name>/
      mod.rs            the backend's modules, `Selected`, and the one cargo feature `<name>`
      backend.rs        the `Backend` impl (any file name; `mod.rs` decides)
      backend.nix       the descriptor: makes the directory a backend the flake sees (below)
      launch            executable launcher, the schema in §4; required
      serve             service launcher: `serve -- PROGRAM [ARGS...]`, foreground, ends with the program; required
      guarantees.tsv    one row per clause of CONTRACT.md, the schema in §5; required
      certificates.tsv  up to three authored rows, the schema in §5; optional
      skip.txt          programs of check/programs/ this backend does not run: `<program> <reason>` per line; optional
      validate.nix      this backend's validate verdicts (programs, tests, mutants), wired like seq's
      proofs/run.sh     TLC models with clause declarations, the schema in §5; optional, `model-checking` needs it
      mutants/          mutation catalogue, one .patch per mutant, the schema in §5; optional
      lab/              the backend's own lab experiments (`README.md`, Lab experiments by backend)
      tests_*.rs        launch tests cargo cannot reach (a launcher is a separate process)

`mod.rs` names no backend and imports none: `build.rs` writes `$OUT_DIR/backends.rs` declaring the one selected backend, and `src/backends/mod.rs` includes that. Zero or several features on is a `compile_error!` from the same generated file.

The descriptor `backend.nix` is a function of `pkgs` with the fields `packages`, `env`, `launchRuntime`, `maxMachines`, `splits`, `deterministic`, `cargoTests`, `bins`, `postInstall`, `cargo`, `ordinaryWord`, `validate`, `exclude` and `reference` (README, The descriptor). `deterministic = true` makes the backend's programs and mutants validate verdicts; `validate` wires the backend's own verdicts beyond the generic ones (a function of what `nix/validate.nix` passes — without it they silently never run); `exclude` lists paths under the directory that no build reads (git submodules); `reference = true` marks the one backend the tree's own tools and labs take when they need some backend; `ordinaryWord = true` exempts a name that is also an ordinary identifier from `no-backend-names` except as a path, a feature or `<name> backend`.

## 2. The `Backend` trait (`src/backend.rs`)

The surface calls these and nothing else in a backend. The comments in `backend.rs` name the CONTRACT.md clause each one keeps.

Required, no default — the minimum:

    launch   worker_me   worker_send   worker_recv   worker_offer   worker_route
    worker_room   worker_epoch   worker_idle   worker_now   worker_abandon
    leader_send   leader_recv   leader_edit   leader_stop   leader_wait
    leader_join   leader_join_traced

Defaults, overridden when they apply:

- `EXACT: bool = false` — true only when the backend follows `Sched::choose` exactly, one step at a time at service 1: that is what makes traces replayable and shares exact to a step (S2).
- `worker_incoming(ty)` defaults to `None`: the index of the worker's first incoming route of `ty`, which only the debug dump reads to name a received frame's route (src/debug.rs); a backend that does not number its receive side needs no override.
- `RUNS_PER_PROCESS: usize = usize::MAX` — a backend whose workers are processes of their own ends with the run; what ends the run for the leader ends it for good.
- Remote edit handshake (S4, P2): `worker_edit_request() = 0` and `worker_edit_held` (which is `unreachable!` as a default). A backend whose leader edits in another process asks for the fields it wants held; the agent loop holds them, answers `worker_edit_held(true)` once no step touching them runs, and gives them back when the request returns to 0. A backend whose leader edits in the workers' process never asks.
- Domain memory (M1, M6): `domain_alloc`, `has_domain`, `domain_contains`, `domain_dealloc`. A backend whose one process is the domain answers `None` / `false`; a shared domain answers allocations at addresses every process of the host sees, and a full domain answers null, which the allocation reports.
- Hosts and peers (F1, F6): `host`, `hosts`, `is_leader`, `share`, `peer_send`, `peer_wait`, `peer_recv`. A one-host backend answers 0 / 1 / true and has no peers; `peer_send` panics as a default.
- `workers(h)` and `host_available()` answer from `src/backends/supply.rs` until the hosts hold their own counts: what the launcher supplied, not what the backend invented.
- Stuck detection from another process (E2): `worker_mark_start`, `worker_mark_end`, `worker_mark_quiet` — the agent's turns, told under the worker's lock, a quiet mark never after a start that followed it. A backend whose workers share the leader's process decides stuckness itself and leaves them empty.
- `agree`, `worker_stamp`, `worker_stop_requested`: a one-process backend agrees with itself, stamps with `worker_now`, and is never remotely stopped.
- `worker_parallel`: runs a keyed `parallel!` fold (INTERFACE.md 5.4); the hook owns the key check, every `key(item) < slots.len()` before the item's own 256-item block runs. Default: `crate::__rt::dispatch_cpu`, which checks and folds in one pass over blocks and proves non-aliasing on contiguous-key runs so LLVM auto-vectorizes under `lanes-avx2`/`lanes-avx512` with bit-identical results, folding conflicting runs in input order.
- `worker_parallel_positional`: runs a positional `parallel!` fold (`key = index`, INTERFACE.md 5.4) after the surface has verified `items.len() <= slots.len()`: item i folds into slot i. Default: `crate::__rt::dispatch_positional`, one contiguous `run_contiguous` over `items` and `slots[..items.len()]`. An accelerator backend (GPU, FPGA, manycore) overrides either hook to dispatch `parallel!` on its device.

## 3. The hooks outside `Backend`

These are not trait methods, and a new backend meets them whether or not it wrote them:

- `build.rs` lists the directories of `src/backends/`, reads `CARGO_FEATURE_<NAME>`, and writes `$OUT_DIR/backends.rs`; a directory with no feature fails the build.
- `nix run .#manifest` writes the feature, the optional dependencies and the binaries (the descriptor's `cargo` field) between the `# >>> backends` markers of `Cargo.toml`. The flake verdict `manifest` fails when the committed file differs. Run it once after adding the directory.
- `Selected::agree` ordering: `agree` runs before the local plan checks (`src/launch.rs`, check) and is collective — every process of the launch calls it, in the same order, and every process gets the same answer. A one-process backend has nothing to agree on.
- The size probe (§4): `TRAME_PROBE`, `TRAME_PROBE_OUT`, `TRAME_PROBE_HOST`, `TRAME_PROBE_HOSTS`. It is the launch interface's, and any launcher that must ask the program for a size uses it.
- `TRAME_WORKERS` (the counts of hosts 0, 1, ... comma-separated) and `TRAME_AVAILABLE` (a number of bytes) are what the launcher supplies; `supply.rs` parses both and panics with the input on a malformed value.
- The debug dump's hooks (`src/debug.rs`, docs/debug.md has the full list): the boot path calls `debug::boot(rank, host)` once per process and `debug::write_manifest(host, hosts, &plan)` once per host, so the dump carries its symbols; the leader's paths call `debug::panicked(worker)` and `debug::deadlocked(worker, mask)` at a panic and at a stuck verdict, and the agent loop calls `debug::check_requested()` — the SIGUSR1 poll that snapshots a live run. With the `debug_dump` cfg on and `TRAME_DUMP_DIR` set (the run's `--out` by default), the dump records the boot and everything after; without either, nothing. A backend that never calls `debug::boot` records no dump, and one that skips `write_manifest` leaves the tools reading raw ids.
- `trame::Alloc` routes every builder's allocations into the domain; the debug dump's arena allocates with `System` directly so it lands in no domain and no worker's share (M8).

## 4. The launcher schemas

`launch` — the same interface on every backend:

    src/backends/<b>/launch [--split S] [--workers N,N,...] [--bind B] [--timeout T] --out DIR -- PROGRAM ARGS

It writes into DIR: `host<h>.out` and `host<h>.err` (host h's stdout and stderr, consecutive duplicate lines collapsed), `cpu.tsv` (header `host rank machine user_s sys_s wall_s`, one row per rank, from GNU time) and `config.txt` (the setup: argument vector, MCA files, versions, the full command line — whatever a reader needs to reproduce the run).

Exit codes: the program's status; 124 when `--timeout` ended the run; 2 when the backend refuses the host count or on a usage error; 3 when the size probe's run ended without launching a topology — the program ran once, exited 0, and that run is `host0.out` and `host0.err`. A test harness counts such a test as passed and never reruns it outside the launcher.

The size probe: the launcher runs the program once with `TRAME_PROBE=ranks`; the program answers `trame-ranks N` — that host's declared workers plus one for its leader — and exits 0 without launching. `TRAME_PROBE_OUT` names a file for the same line when stdout would be captured and lost; `TRAME_PROBE_HOST` inside `TRAME_PROBE_HOSTS` (comma-separated counts) says which host a differing-size launch is probing. The probe is the launcher's: a program does not write it, it calls `launch`, which answers. A launcher sets `TRAME_WORKERS` from `--workers` and `TRAME_DUMP_DIR` to the run's `--out` unless the environment names one.

`serve` — `serve -- PROGRAM [ARGS...]`, in the foreground with the program's stdio, ending with the program; on a one-process backend it is `exec`. Both are built packages: `nix build .#launch-<name>` gives `bin/launch` to run from any directory; the script in the backend's directory is the same program and runs in that backend's development shell.

## 5. The file schemas

`guarantees.tsv` — four tab-separated columns, no header, one row per clause of CONTRACT.md:

    clause<TAB>checked by<TAB>where<TAB>not checked

`clause` is a CONTRACT.md id; `checked by` is a comma list of method tokens from `check/vocabulary.tsv` (nothing else is refused); `where` is a space list of paths that exist in the tree; `not checked` is never empty — a clause with nothing lacking is a claim nobody audited. A row that claims `programs` must cite a program the backend runs: if every `check/programs/<name>.rs` it cites is in `skip.txt`, `check/guarantees.py` fails naming the backend, the clause and the skipped programs. `skip.txt` itself is checked too: each program must be `check/programs/<program>.rs`, and the reason is never empty.

`certificates.tsv` — header exactly, tab-separated:

    clause	status	claim	evidence	bound

at most three rows after it, `status` from the vocabulary's status tokens, `claim` and `bound` never empty, `evidence` a space list of `path[:line]` that exist in the tree. An authored row whose status adds a method class the generated row already has is refused as a duplicate.

`proofs/run.sh` — runs TLC on every model and writes the nixsci verdict into OUTDIR (`TLC=<bin> sh run.sh OUTDIR`). The MODELS heredoc carries the clause declaration in its fourth field:

    while IFS=: read -r name mod expect clauses; do ...
    done <<'MODELS'
    Epoch:MCEpoch:No error has been found:S3
    Lane:MCLane:No error has been found:F5,T1,T2,T3
    MODELS

The loop reads the first three fields and leaves the fourth to `check/certify.py`, which fails on a model that declares no clauses or declares something that is not a clause id of CONTRACT.md; the expected line holds no colon, so the fourth field is the last. `sh -n src/backends/<b>/proofs/run.sh` must stay clean.

`mutants/<id>.patch` — header, then a unified diff against `src/` (the runners apply it with `git apply --directory=src`):

    # violates: <rule>
    # expect: killed | killed: <why> | equivalent: <argument>
    # <what the mutation is>

`<rule>` is the specification rule the mutation breaks, named as the catalogue names it: an INTERFACE.md rule (`Full`, `Take`, `Abort`, `Launch checks`, ...), optionally with a clause in parentheses, or a CONTRACT.md clause id. `expect` is `killed` (some program must fail; a `: <why>` says which and how), or `equivalent: <argument>` (no output that T constrains can change, and the argument says why not). `check/mutants/mutate.sh` fails when the verdict contradicts the header — a `killed` mutant that survives, an `equivalent` one that dies, or a patch that does not apply or build, which is a failure of the catalogue, not a kill.

## 6. The commands, in order

    nix run .#manifest                                    # write the feature into Cargo.toml; verdict manifest fails on drift
    python3 check/guarantees.py --root .                  # the rows: clauses, paths, vocabulary, skip.txt cross-checks
    python3 check/certify.py --root . --out /tmp/cert     # the certificate builds from the rows and the inventory
    sh -n src/backends/<name>/proofs/run.sh               # the model script parses
    nix build .#checks.x86_64-linux.no-backend-names --no-link   # the name lives here and nowhere else
    nix develop .#<name> --command check/programs/run.sh <name>  # every program of check/programs, on each host count
    nix develop .#<name> --command check/mutants/mutate.sh <name>  # every mutant is killed or honestly equivalent
    nix flake check                                       # all of it, plus manifest, guarantees and the verdicts

A program of `check/programs/` the backend does not run goes in `skip.txt` with the reason, never out of the way silently: the guarantee row that claims `programs` must still cite a program that runs.
