#!/usr/bin/env python3
"""Print one merged chronological timeline from a directory of trame debug dumps (docs/debug.md).

The files are aligned on their headers' wall clock (t0), which is one kernel clock within a host and
as good as the hosts' clock sync across hosts (docs/debug.md, honesty). The printed t is nanoseconds
from the earliest aligned point in the directory, so it is comparable across files; --since and
--until filter on that same number.

Each record prints with a human-readable detail column beside its op — names resolved from the
directory's manifest-h<host>.json sidecars when present ("SEND Token w0->w1", "WAIT frame|room[...]"),
raw ids where the manifests are silent. --raw shows the raw a/b integers instead.

Usage:
  check/debug/timeline.py DIR [--host N ...] [--rank N ...] [--agent N ...] [--op NAME|N ...]
                             [--since NS] [--until NS] [--limit N] [--raw]

  --host    only these hosts (repeatable)
  --rank    only these ranks (the process, its rank in the launch)
  --agent   only these agent ids (threads of the process; 0 is the main thread)
  --op      only these ops, by name (SEND, RECV_HIT, ...) or by code
  --since   drop records before this t (ns, inclusive)
  --until   drop records at or after this t (ns)
  --raw     print the raw a/b integers instead of the resolved detail

Stdlib only, like check/guarantees.py.
"""

from __future__ import annotations

import argparse
import sys
import os

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import read  # noqa: E402  (the suite is run as a script; its directory holds read.py)


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0], epilog="docs/debug.md")
    p.add_argument("dir", help="a directory of h<host>-r<rank>.dump files (or legacy rank*.dump)")
    p.add_argument("--host", type=int, action="append", help="only this host (repeatable)")
    p.add_argument("--rank", type=int, action="append", help="only this rank (repeatable)")
    p.add_argument("--agent", type=int, action="append", help="only this agent id (repeatable)")
    p.add_argument("--op", action="append", help="only this op, by name or code (repeatable)")
    p.add_argument("--since", type=int, help="drop records before this t (ns)")
    p.add_argument("--until", type=int, help="drop records at or after this t (ns)")
    p.add_argument("--limit", type=int, default=0, help="print at most this many records (0: all)")
    p.add_argument("--raw", action="store_true", help="show the raw a/b integers instead of the detail")
    a = p.parse_args(argv)

    ops = set()
    for name in a.op or []:
        ops.add(name.upper() if not name.isdigit() else int(name))

    dumps = read.read_dir(a.dir)
    if not dumps:
        return p.error(f"{a.dir}: no dump files")

    symbols = read.read_manifests(a.dir)
    if not symbols.has():
        print("# no manifest-h*.json sidecars: detail columns fall back to raw ids", file=sys.stderr)

    # Which manifest worker each (host, rank, agent) is — one lookup per triple, cached.
    workers = {}

    def worker_of(r):
        key = (r.host, r.rank, r.agent)
        if key not in workers:
            workers[key] = symbols.worker_of(r.host, r.rank, r.agent, dumps)
        return workers[key]

    # Every record with its aligned wall clock (t0 + t) and the directory's zero point.
    zero = min(h.t0 for h, _ in dumps)
    rows = []
    for h, records in dumps:
        for r in records:
            if a.host and r.host not in a.host:
                continue
            if a.rank and r.rank not in a.rank:
                continue
            if a.agent and r.agent not in a.agent:
                continue
            if ops and (r.op not in ops and read.op_name(r.op) not in ops):
                continue
            wall = h.t0 + r.t
            t = wall - zero
            if a.since is not None and t < a.since:
                continue
            if a.until is not None and t >= a.until:
                continue
            rows.append((wall, r))
    rows.sort(key=lambda wr: wr[0])

    mode = "raw a/b" if a.raw else "detail (names via the manifests)"
    print(f"# timeline of {a.dir}: {len(rows)} record(s), t in ns from the earliest aligned point; {mode}")
    if a.raw:
        print(f"{'t':>12}  {'rank':>4} {'host':>4} {'ag':>3}  {'op':<12} {'a':>18} {'b':>18}")
    else:
        print(f"{'t':>12}  {'rank':>4} {'host':>4} {'ag':>3}  {'op':<12} detail")
    for i, (wall, r) in enumerate(rows):
        if a.limit and i >= a.limit:
            print(f"... {len(rows) - i} more")
            break
        if a.raw:
            print(f"{wall - zero:>12}  {r.rank:>4} {r.host:>4} {r.agent:>3}  {read.op_name(r.op):<12} {r.a:>18} {r.b:>18}")
        else:
            detail = read.describe(symbols, r, worker_of(r))
            print(f"{wall - zero:>12}  {r.rank:>4} {r.host:>4} {r.agent:>3}  {read.op_name(r.op):<12} {detail}")


if __name__ == "__main__":
    sys.exit(main())
