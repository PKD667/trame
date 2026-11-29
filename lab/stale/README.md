# stale

Slow-unit drag and asynchronous staleness across 1, 2, and 4 hosts (`lab/bench/slow_pipe.rs` and `lab/bench/slow_iter.rs`).

Parameters: `k` (1, 4, 16), `pipe_n` (6000), `pipe_work` (2000), `iter_work` (8000), `iter_iters` (32), 5 replicates per host count.

Datasets: `slow_pipe` (`k`, `cap`, `lossy`, `wall_s`, `throughput_tok_s`, `sink_toks`, `sink_missing`, `delivery_ratio`) and `slow_iter` (`k`, `wall_s`, `converged`, `final_max_err`, `p99_staleness`, `max_staleness`), plus `cpu` and the common columns.

## Claims

None yet.

## Planned (no analysis yet)

- Lossless backpressure preserves 100% token delivery across all `k` and host counts, while throughput degrades proportionally to `1/k`.
- Asynchronous Jacobi converges to `< 1e-10` against Gaussian elimination across 1, 2, and 4 hosts while `p99_staleness` grows with `k`.

## Figures

- `stale-pipe`: median, min, and max lossless pipeline throughput (tokens/s) by series, machines, hosts, `k`, `cap`, and `lossy`.
- `stale-iter`: median, min, and max fast-worker `p99` block age (sweeps) by series, machines, hosts, and `k`.

## Run

    nix run .#stale-<b>-s1
    nix build .#draft.stale
