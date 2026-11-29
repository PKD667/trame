# Importing trame into your own program

This is the consumer-side guide: you have a crate of your own, in its own repository, and you want a distributed program built on trame. No backend is named here; `<backend>` stands for the one you build with, and `src/backends/README.md` lists the concrete names.

## The dependency

`Cargo.toml` of your crate:

```toml
[dependencies]
trame = { version = "0.1.0", path = "path/to/trame" }

[lints.rust]
unexpected_cfgs = { level = "warn", check-cfg = ['cfg(trame_checked)', 'cfg(debug_dump)'] }

[profile.release]
overflow-checks = true
```

The `[lints.rust]` entry silences the warnings of trame's two build cfgs, `trame_checked` (the compile-time checker) and `debug_dump` (the debug dump, docs/debug.md), which trame sets through `RUSTFLAGS` rather than features, so cargo would otherwise call them unexpected. The `[profile.release]` entry is required: the spec aborts on overflow in every build, and the backends were measured with the checks on.

`#[global_allocator]` of your program installs trame's allocator wrapper:

```rust
#[global_allocator]
static ALLOC: trame::Alloc = trame::Alloc::new(std::alloc::System);
```

`launch` refuses a program that does not (INTERFACE.md, Section 7).

## A program's own flake

A program's flake takes the backend from trame's lib and the rest is ordinary nix. A minimal one, with every field the export hands over:

```nix
{
  inputs = {
    flake-utils.url = "github:numtide/flake-utils";
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    crane.url = "github:ipetkov/crane";
    trame.url = "github:PKD667/trame";
  };
  outputs = { self, flake-utils, nixpkgs, crane, trame }:
    flake-utils.lib.eachDefaultSystem (system:
      let
        pkgs = nixpkgs.legacyPackages.${system};
        craneLib = crane.mkLib pkgs;
        # The backend: a build choice, one per build, made once and named by its string. The export
        # returns: buildFeatures ([ "trame/<backend>" ]), buildNoDefaultFeatures (true),
        # nativeBuildInputs (the backend's C toolchain and its packages), env (RUSTFLAGS with
        # --cfg trame_checked, plus --cfg debug_dump when debugDump = true), runtime (what a launched
        # program needs on its PATH), launcher ({ name, binary }: the run wrapper), debugTools.
        x = trame.lib.${system}.backend "<backend>" { checked = true; debugDump = false; };
        program = craneLib.buildPackage {
          src = craneLib.cleanCargoSource ./.;
          buildFeatures = x.buildFeatures;
          buildNoDefaultFeatures = x.buildNoDefaultFeatures;
          nativeBuildInputs = x.nativeBuildInputs;
          env = x.env;   # a program with its own RUSTFLAGS appends to x.env.RUSTFLAGS, not replaces
        };
      in {
        packages.default = program;
        # The run wrapper: bin/run starts the program on the backend, hosts and ranks decided there.
        apps.default = { type = "app"; program = "${x.launcher { name = "run"; binary = program; }}/bin/run"; };
        devShells.default = pkgs.mkShell {
          packages = x.nativeBuildInputs ++ x.runtime ++ [ x.debugTools ];  # x.debugTools: the dump readers, on PATH
        };
      });
}
```

`checked = true` puts `--cfg trame_checked` in `env.RUSTFLAGS`, so the program compiles as a checked build — the cfg only admits compilation, it runs no check; the check itself is `cargo trame check` (or `trame build --check`), below. `debugDump = true` adds `--cfg debug_dump` for the debug dump (docs/debug.md). `runtime`, `launcher` and `debugTools` are the run-time half: what a launched program needs on its PATH, the wrapper that starts it on the backend, and the dump readers.

## Selecting the backend

The backend is a build choice, one per build. Outside this repository you name it through a feature of your own crate that forwards trame's:

```toml
[features]
x = ["trame/x"]
```

then `cargo build --features x` builds your crate with the backend named `x`. Or pass `--features trame/<name>` to cargo directly. `--no-default-features` stays: trame declares no default, and a build with none is a compile error.

## The compile-time check

Build the `trame-driver` package from trame's flake once, put its `bin/` on `PATH` inside the `driver` development shell (which provides the pinned nightly `rustc` that `trame-driver` links against — the shell alone does not include `cargo-trame`), and run `cargo trame check` in your crate:

```sh
DRIVER=$(nix build --no-link --print-out-paths /path/to/trame#trame-driver)
nix develop /path/to/trame#driver --command sh -c \
  "PATH=$DRIVER/bin:\$PATH cargo trame check --no-default-features --features <backend>"
```

This is what runs the check: the driver (`cargo trame`) judges the MIR of every level, so an effect a level may not perform is a compile error, not a run-time surprise. A plain build with `RUSTFLAGS='--cfg trame_checked' cargo build ...` is not the check: the cfg only admits compilation — without the checker it lifts the unchecked-build error and checks nothing (INTERFACE.md, Checked builds). Note that `trame build --check` is for builds inside trame's own checkout; external crates run `cargo trame check` as above.

Cargo caches checked builds by fingerprint, so a re-run with unchanged sources finishes immediately without re-running the driver; `touch src/main.rs` forces a fresh pass, and `TRAME_DRIVER_DEBUG=1` prints every root and level checked. Auxiliary binaries (`--bin helper`) in the same crate still need `--no-default-features --features <backend>` because the package depends on trame.

Without nix, install the nightly toolchain pinned in `crates/driver/rust-toolchain.toml`, build `crates/driver` with `cargo build --release`, and put its `target/release` on `PATH`.

## Build, run

One host:

    RUSTFLAGS='--cfg trame_checked' cargo build --no-default-features --features <backend> --release
    ./target/release/<program>

One host with the direct binary is the one-process backend's happy path; a backend whose hosts are several operating-system processes starts them through its launch, as below.

## Several hosts, end to end

Every host runs the same binary and declares its own workers (`trame::host()` gives `HostId(h)`, `trame::hosts()` gives $H$). Both hosts declare every cross-host route with identical ends, message type, kind and capacity, naming a remote worker with `WorkerId::from((HostId(h), k))`:

```rust
use trame::{HostId, Leader, Topology, WorkerId};

let me_host = trame::host();
let hosts = trame::hosts();
let mut t = Topology::new();
let w = t.worker::<Stage>();
t.set(&w, move || Stage::new(me_host));
if hosts > 1 {
    let w0 = WorkerId::from((HostId(0), 0));
    let w1 = WorkerId::from((HostId(1), 0));
    t.route::<Act>(w0, w1, 2);   // declared identically on host 0 and host 1
    t.route::<Grad>(w1, w0, 2);
}
t.route::<Report>(w.id(), Leader, 4);
let run = t.launch().expect("launch");
let outcomes = run.join();       // `join(self)` consumes `run`
```

A two-node run on a cluster (Grid'5000 and its kin), from reservation to dump. `<backend>` is the backend and the feature of your crate that forwards it (above); run the commands in the environment that has your build (the development shell, or the trame CLI on PATH).

    # 1. Reserve two nodes. The job's machine list lands in OAR_NODEFILE (oarsub) — a hostfile whose
    #    lines may repeat and may name slots=N. The launcher reads the job's machines from
    #    NIX_DEPLOY_HOSTFILE (a nixsci deployment) when it is set, else from TRAME_HOSTFILE (a
    #    hostfile you wrote) or OAR_NODEFILE, else it runs on this machine alone.
    oarsub -l nodes=2,walltime=1 -I

    # 2. Build the program for the backend. Either the CLI (it sets the target dir the run step
    #    looks in, and the checked cfg):
    trame build --backend <backend>
    #    or plain cargo, with the target dir the launcher's run step finds the binary in:
    RUSTFLAGS='--cfg trame_checked' CARGO_TARGET_DIR=target/<backend> \
      cargo build --no-default-features --features <backend> --release

    # 3. Run across the job's two nodes, four workers on each. `--workers` (or TRAME_WORKERS) fixes
    #    what trame::workers(h) answers before the launch (one count for all hosts, or one per host,
    #    comma-separated); without it the counts come from a slots=N on the hostfile's line, then
    #    from the machine's usable cores divided by --split. Inside the trame checkout the CLI is
    #    `nix run .#trame`; from your own repository, the trame flake's:
    nix run github:PKD667/trame#trame -- run --backend <backend> --workers 4,4 \
      --out run-out ./target/<backend>/release/my-app

    # 4. A run that hangs: build with the dump (`trame build --backend <backend> --debug-dump`,
    #    docs/debug.md), rerun with the same --out — the launcher passes it to every process as
    #    TRAME_DUMP_DIR, so it must be on a filesystem all nodes share — and snapshot the live run:
    kill -USR1 <pid of the run>       # each process writes h<host>-r<rank>.dump into --out
    trame debug diagnose run-out      # names the worker that waits, on what, and the wait cycles

**Cluster nodes without Nix.** Where compute nodes have no Nix (for example standard HPC clusters with `module load` and offline compute nodes):
1. Run `cargo fetch` on the login/frontend node (which has network access), then build with `cargo build --offline --release --no-default-features --features <backend>` on a compute node.
2. When a backend's build binds C headers via `bindgen`, set `MPICC` and `LIBCLANG_PATH`, and if `bindgen` cannot find `stddef.h`, pass `BINDGEN_EXTRA_CLANG_ARGS="-I$(dirname $(find /usr/lib/gcc -name stddef.h | head -1)) -I/usr/include -I/usr/include/x86_64-linux-gnu"`.
3. Launch directly with the cluster launcher (`W + 1` ranks per host for a multi-process backend: `W` workers plus 1 leader per host, mapped by slot so each host's ranks are contiguous): `mpirun --mca plm_rsh_agent oarsh -x OAR_JOB_ID --host node0:2,node1:2 --map-by slot ./target/release/my-app` (pass `-x TRAME_DUMP_DIR=/shared/dumps` for `--cfg debug_dump` runs, then run `python3 path/to/trame/check/debug/diagnose.py /shared/dumps`).

Where the launcher does not relay SIGUSR1 to every node, send it per node (`ssh <node> pkill -USR1 -f my-app`). A snapshot of a run that never reached its join has no JOIN record; `trame debug diagnose` reports that as INCOMPLETE / HUNG RUN, which is the point, not an error of the tool.

`--split S` is the number of hosts per machine (the backend's launch accepts the values its documentation lists; a one-host backend accepts 1 only). The `trame run` wrapper passes `--split`, `--bind`, `--timeout` and `--out` through to the launch; the launch also takes `--workers` (the per-host counts, where `TRAME_WORKERS` is the environment's way in), so a walkthrough that wants it calls the launch directly — `src/backends/README.md` (Launch) has the interface. Over a dump directory, `trame debug stats DIR` gives per-op and per-agent counts and `trame debug timeline DIR` the merged timeline.

**The probe is a start-up side effect.** A launcher that must size its job before it starts the hosts runs your program once with `TRAME_PROBE=ranks` in the environment: the program is expected to answer `trame-ranks N` and exit 0 *without launching*. `main()` runs whole on that first invocation — open files, reserve ports, clear directories only after checking `TRAME_PROBE` is unset, or the probe's run of your program will do it twice. Details in `src/backends/README.md` (The size probe).

## Debugging

A run that hangs or misbehaves: build with the dump and read it — docs/debug.md, and `nix run .#trame -- debug <diagnose|stats|timeline> DIR` for a dump directory. Common gotchas for a distributed app, learned from the transformer-shaped ones:

- **Steps restart from the top after `Status::wait()`.** A step is a resumable state-machine tick, not a blocking coroutine: store your phase/tile counters in state fields and advance them only *after* a fallible `trame::send` returns `Ok(())`, never before.
- **Large numeric states and `split_at_mut`.** When a state holds many buffers (up to 63 fields per state), pack sibling arrays into one `Vec<f32>` field and borrow disjoint regions with `split_at_mut` rather than taking 40 separate `&mut Vec<f32>` step parameters.
- **Size every array at the launch.** Routes pre-allocate `cap * size_of::<M>()` bytes at launch, so a message type that is a fixed-size `#[trame::message]` struct of a known tile is what the topology can promise. A tensor whose size is known only at run time does not fit a route; tile it into fixed-size chunks and send the chunks.
- **Fan-in has no sender identity.** `recv::<M>()` returns the message only. Embed `from: u32` in the message struct, or use a distinct message type per sender, when the receiver must know who sent what.
- **Give cross-host rings and pipelines `cap >= 2`.** With one slot, the Release of a credit and the send that frees the slot are on the same hop, and an async Release credit stalls behind the send.
- **Reductions are hand-rolled.** There are no built-in collective ops: a ring for a sum, a tree for an all-gather, each a few steps over `send`/`recv`. Write them as steps of a state, not as a library.
- **Size the state against the share.** `trame::system::info().worker_bytes` is what this host's launch fixed for one worker, and `trame::system::left()` is what is left of it in the builder running now (a 64 KiB grace over the share is not refused). Spend `left()` exactly on the last structure you build and you are never refused; a size the share cannot hold ends the launch with `Refused::Share`.
- **`Bounded` is not a `Message`.** A `Bounded<T>` is an `Object` — it crosses between leaders with `peer_send` — but it is not plain data: a message type that holds one is refused by `#[trame::message]`. Copy the bytes into a fixed-size struct of plain fields and send that.

When a run hangs: `--debug-dump` in, then `trame debug diagnose DIR` names the worker that waits and on what (`frame`, `room` or a peer), `trame debug stats DIR` gives per-op and per-agent counts, and `trame debug timeline DIR` prints the merged timeline. `SIGUSR1` writes a dump of a run that is still going.

## SIMD math

`trame::math` is portable first: every function is one piece of scalar code giving the same bits on every backend. Where the host has vector units, the lane features turn the slice functions onto them, without changing a bit of the results:

```
cargo build --no-default-features --features <backend>,trame/lanes-avx2      # or trame/lanes-avx512
```

`trame::math::f64` and `trame::math::f32` **always** expose the fifteen slice forms — no lane feature is required to call them (`exp_slice`, `ln_slice`, `sqrt_slice`, `tanh_slice`, `sin_slice`, `cos_slice`, `floor_slice`, `ceil_slice`, `trunc_slice`, `round_ties_even_slice`, `max_slice`, `min_slice`, `mul_add_slice`, `sum_slice`, `dot_slice`). They are **out-of-place** so borrow rules stay clean inside steps:

```rust
exp_slice(xs: &[f32], out: &mut [f32]);                 // unary (same for f64)
max_slice(a: &[f32], b: &[f32], out: &mut [f32]);       // binary
mul_add_slice(a: &[f32], b: &[f32], c: &[f32], out: &mut [f32]); // ternary
let s: f32 = sum_slice(xs: &[f32]);                     // canonical-order sum
let d: f32 = dot_slice(a: &[f32], b: &[f32]);           // canonical-order dot product
```

Without a lane feature they run the exact scalar fallback; with `lanes-avx2` or `lanes-avx512` they dispatch to hardware SIMD while producing the **exact same bits** (measured speedups and R analyses in `docs/benchmarks/simd.md`). A binary built with a lane feature refuses to launch on a host that lacks the vector unit it needs (`Refused::CpuFeature`); the scalar build runs anywhere. In a flake build, add the lane feature to the build's features beside the backend's (`buildFeatures` in your own flake, `src/backends/README.md` for what a backend's build already sets).
