import statistics

import tables as t

pipe_groups = t.grouped(
    t.rows("slow_pipe"),
    lambda r: (t.series(r), r["machines"], r["hosts"], r["k"], r["cap"], r["lossy"]),
    lambda rs: statistics.median(r["throughput_tok_s"] for r in rs),
)
t.table(
    "stale-pipe",
    ["series", "machines", "hosts", "k", "cap", "lossy"],
    pipe_groups,
    ["throughput_tok_s_median", "throughput_tok_s_min", "throughput_tok_s_max"],
)

iter_groups = t.grouped(
    t.rows("slow_iter"),
    lambda r: (t.series(r), r["machines"], r["hosts"], r["k"]),
    lambda rs: statistics.median(r["p99_staleness"] for r in rs),
)
t.table(
    "stale-iter",
    ["series", "machines", "hosts", "k"],
    iter_groups,
    ["p99_staleness_median", "p99_staleness_min", "p99_staleness_max"],
)
t.done()
