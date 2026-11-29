"""Runner for the slow-unit and staleness scaling experiment (lab/stale/README.md).

Runs bench_slow_pipe (lossless, cap = 8, slow = 1) and bench_slow_iter (async Jacobi, slow = 0)
through the backend's launch over H hosts (1, 2, or 4) and records typed rows into slow_pipe,
slow_iter, and cpu.
"""

from __future__ import annotations

import os
import tempfile
from pathlib import Path

import launch
from nixsci import lab

IMPL = "trame"


def parse_pipe(text: str, n_tokens: int) -> dict:
    wall = tps = None
    sink_toks = sink_missing = 0
    for line in text.splitlines():
        parts = line.strip().split("\t")
        if len(parts) >= 2:
            if parts[0] == "wall_s":
                wall = float(parts[1])
            elif parts[0] == "throughput_tok_s":
                tps = float(parts[1])
            elif parts[0] == "sink" and len(parts) >= 4:
                sink_toks = int(parts[1])
                sink_missing = int(parts[3])
    if wall is None or tps is None:
        raise SystemExit(f"stale/run.py: missing slow_pipe metrics in output:\n{text[-400:]}")
    return {
        "wall_s": wall,
        "throughput_tok_s": tps,
        "sink_toks": sink_toks,
        "sink_missing": sink_missing,
        "delivery_ratio": sink_toks / max(n_tokens, 1),
    }


def parse_iter(texts: list[str]) -> dict:
    walls, errs, p99s, maxs = [], [], [], []
    converged = False
    for text in texts:
        for line in text.splitlines():
            parts = line.strip().split("\t")
            if not parts:
                continue
            if parts[0] == "wall_s" and len(parts) >= 2:
                walls.append(float(parts[1]))
            elif parts[0] == "final_max_err" and len(parts) >= 2:
                errs.append(float(parts[1]))
            elif parts[0] == "converged" and len(parts) >= 2:
                converged = converged or (parts[1].lower() in ("1", "true", "yes"))
            elif parts[0].isdigit() and len(parts) >= 8:
                if int(parts[0]) != 0:
                    p99s.append(float(parts[5]))
                    maxs.append(int(parts[6]))
    if not walls or not p99s:
        raise SystemExit("stale/run.py: missing slow_iter metrics")
    return {
        "wall_s": max(walls),
        "converged": converged,
        "final_max_err": max(errs) if errs else 0.0,
        "p99_staleness": max(p99s),
        "max_staleness": max(maxs) if maxs else 0,
    }


def main() -> None:
    p = lab.params()
    backend = str(p["backend"])
    k = int(p.get("k", 1))
    timeout = int(p.get("timeout", 120))
    pipe_n = int(p.get("pipe_n", 6000))
    pipe_work = int(p.get("pipe_work", 2000))
    iter_work = int(p.get("iter_work", 8000))
    iter_iters = int(p.get("iter_iters", 32))
    bench_dir = Path(os.environ["BENCH"])

    machines = launch.machines()
    hosts = machines
    per_host = 4 // hosts

    with tempfile.TemporaryDirectory(prefix="trame-stale-") as td:
        # 1. slow_pipe (lossless, cap = 8, slow = 1)
        out_p = Path(td) / "pipe"
        rc = launch.run(
            [str(bench_dir / "bench_slow_pipe"), str(pipe_n), str(pipe_work), "1", str(k), "8", "false"],
            out=out_p,
            timeout=timeout,
        )
        if rc != 0:
            raise SystemExit(f"bench_slow_pipe failed with rc={rc}")
        last_host = out_p / f"host{hosts - 1}.out"
        pm = parse_pipe(last_host.read_text(), pipe_n)
        common_p = {
            "bench": "slow_pipe",
            "impl": IMPL,
            "backend": backend,
            "machines": machines,
            "hosts": hosts,
            "per_host": per_host,
        }
        lab.record("slow_pipe", {**common_p, "k": k, "cap": 8, "lossy": False, **pm})
        launch.record_cpu(out_p, common_p)

        # 2. slow_iter (async Jacobi, slow = 0)
        out_i = Path(td) / "iter"
        rc = launch.run(
            [str(bench_dir / "bench_slow_iter"), str(iter_work), "0", str(k), "20261128", "8", str(iter_iters), "30"],
            out=out_i,
            timeout=timeout,
        )
        if rc != 0:
            raise SystemExit(f"bench_slow_iter failed with rc={rc}")
        texts = [(out_i / f"host{h}.out").read_text() for h in range(hosts) if (out_i / f"host{h}.out").exists()]
        im = parse_iter(texts)
        common_i = {
            "bench": "slow_iter",
            "impl": IMPL,
            "backend": backend,
            "machines": machines,
            "hosts": hosts,
            "per_host": per_host,
        }
        lab.record("slow_iter", {**common_i, "k": k, **im})
        launch.record_cpu(out_i, common_i)


if __name__ == "__main__":
    main()
