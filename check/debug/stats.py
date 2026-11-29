#!/usr/bin/env python3
"""Summaries of a directory of trame debug dumps: per op, per agent, the longest WAIT intervals (with
what was waited on), SEND_FULL backpressure, PEER_* gaps, EDIT_HOLD pauses, leader events and
per-worker step throughput — names resolved via the manifest-h<host>.json sidecars (docs/debug.md).

What "worker" is here: a record's worker is its (host, rank, agent) triple. On a host that runs as one
process, agent 0 is the leader's main thread and agent k+1 is worker k; on a host of several
processes, a worker is a rank and the last rank is the leader (read.Symbols.worker_of).

Usage:
  check/debug/stats.py DIR [--top N]

  --top   how many rows the interval, gap and pause sections print (default 10)

Stdlib only, like check/guarantees.py.
"""

from __future__ import annotations

import argparse
import sys
import os
from collections import Counter, defaultdict

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import read  # noqa: E402  (the suite is run as a script; its directory holds read.py)


def ms(ns):
    """Nanoseconds as milliseconds, kept readable."""
    return f"{ns / 1_000_000:.3f}"


def wait_end(rs, i):
    """The index the WAIT at rs[i] ends at, per docs/debug.md: the next non-STEP_END record of the
    same agent — skipping one immediately following STEP_END, which is a v1 dump's WAIT-then-STEP_END
    layout. None: the dump ends while the agent still waits."""
    j = i + 1
    if j < len(rs) and rs[j].op == read.NAMES["STEP_END"]:
        j += 1  # legacy layout: the STEP_END belongs to the waited step, not the wake
    while j < len(rs) and rs[j].op == read.NAMES["STEP_END"]:
        j += 1
    return j if j < len(rs) else None


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0], epilog="docs/debug.md")
    p.add_argument("dir", help="a directory of h<host>-r<rank>.dump files (or legacy rank*.dump)")
    p.add_argument("--top", type=int, default=10, help="rows per interval/gap/pause section (default 10)")
    a = p.parse_args(argv)

    dumps = read.read_dir(a.dir)
    if not dumps:
        return p.error(f"{a.dir}: no dump files")

    symbols = read.read_manifests(a.dir)
    if not symbols.has():
        print("# no manifest-h*.json sidecars: names fall back to raw tags and indices", file=sys.stderr)

    workers = {}

    def worker_of(r):
        key = (r.host, r.rank, r.agent)
        if key not in workers:
            workers[key] = symbols.worker_of(r.host, r.rank, r.agent, dumps)
        return workers[key]

    def where(r):
        w = worker_of(r)
        return f"host {r.host} " + (f"w{w}" if w is not None else "leader") + f" (rank {r.rank} agent {r.agent})"

    per_op = Counter()
    per_agent = Counter()
    per_worker = defaultdict(list)
    for h, records in dumps:
        print(f"file {os.path.basename(h.path)}: rank {h.rank} host {h.host} {h.count} record(s), "
              f"arena {h.arena} bytes, t0 {h.t0}")
        for r in records:
            per_op[read.op_name(r.op)] += 1
            per_agent[(r.host, r.rank, r.agent)] += 1
            per_worker[(r.host, r.rank, r.agent)].append(r)

    print("\nper op:")
    for name, n in sorted(per_op.items()):
        print(f"  {name:<12} {n:>10}")

    print("\nper agent (host, rank, agent): records, worker")
    for (host, rank, agent), n in sorted(per_agent.items()):
        w = symbols.worker_of(host, rank, agent, dumps)
        name = symbols.worker_state(host, w) if w is not None else None
        label = (f"leader" if w is None else f"w{w}" + (f" {name}" if name else ""))
        print(f"  host {host} rank {rank} agent {agent}: {n:>10}  {label}")

    # The WAIT intervals: a WAIT to the agent's wake. What it waited on comes from the WAIT's flags
    # and room mask; a WAIT with no wake before the dump's end is a still-waiting agent, listed apart.
    waits, stuck = [], []
    for (host, rank, agent), rs in per_worker.items():
        w = symbols.worker_of(host, rank, agent, dumps)
        for i, r in enumerate(rs):
            if r.op != read.NAMES["WAIT"]:
                continue
            j = wait_end(rs, i)
            what = read.wait_what(symbols, r, w)
            if j is None:
                stuck.append((rank, host, agent, r.t, what))
            else:
                waits.append((rs[j].t - r.t, rank, host, agent, r.t, what, rs[j].op))
    waits.sort(reverse=True)
    print(f"\nlongest WAIT intervals (WAIT to the agent's wake): {len(waits)} in total")
    for gap, rank, host, agent, t, what, nxt in waits[: a.top]:
        print(f"  {ms(gap)} ms  host {host} rank {rank} agent {agent}  waited on {what} "
              f"at t+{ms(t)} ms, wake {read.op_name(nxt)}")
    if stuck:
        print(f"  still waiting at the dump's end ({len(stuck)}):")
        for rank, host, agent, t, what in stuck[: a.top]:
            print(f"    host {host} rank {rank} agent {agent}  waited on {what} at t+{ms(t)} ms")

    # SEND_FULL backpressure, routes resolved: the outgoing route's name and the manifest's capacity.
    sends = Counter()
    fulls = Counter()
    for rs in per_worker.values():
        for r in rs:
            if r.op == read.NAMES["SEND"]:
                sends[(r.host, r.rank, r.agent, r.b)] += 1
            elif r.op == read.NAMES["SEND_FULL"]:
                fulls[(r.host, r.rank, r.agent, r.b)] += 1
    print(f"\nSEND_FULL counts: {sum(fulls.values())} in total "
          f"({sum(sends.values())} SEND not full)")
    for (host, rank, agent, route), n in sorted(fulls.items(), key=lambda kv: -kv[1]):
        w = symbols.worker_of(host, rank, agent, dumps)
        desc = symbols.out_route_desc(host, w, route)
        cap = next((r.get("cap") for r in symbols.routes.get(host, [])
                    if w is not None and read._node(r.get("from")) == ("w", w) and r.get("from_out_idx") == route),
                   None)
        cap_s = f" cap {cap}" if cap is not None else ""
        print(f"  host {host} rank {rank} agent {agent} route {desc}{cap_s}: {n} full "
              f"/ {n + sends.get((host, rank, agent, route), 0)} sends")

    # The PEER_* gaps: between consecutive peer events of one rank (leader), in time order.
    peer = defaultdict(list)
    for h, records in dumps:
        for r in records:
            if r.op in (read.NAMES["PEER_SEND"], read.NAMES["PEER_DRAIN"], read.NAMES["PEER_WAIT"]):
                peer[(r.host, r.rank)].append(r)
    gaps = []
    for (host, rank), rs in peer.items():
        rs.sort(key=lambda r: r.t)
        for r, s in zip(rs, rs[1:]):
            gaps.append((s.t - r.t, host, rank, read.op_name(r.op), read.op_name(s.op), r.t))
    gaps.sort(reverse=True)
    print(f"\nlongest PEER_* gaps (between consecutive peer events of a rank): {len(gaps)} in total")
    for gap, host, rank, first, second, t in gaps[: a.top]:
        print(f"  {ms(gap)} ms  host {host} rank {rank}  {first} at t+{ms(t)} ms -> next {second}")

    # The EDIT_HOLD -> EDIT pauses: an edit held (workers quiesced) to the edit that releases it.
    pauses = []
    for (host, rank, agent), rs in per_worker.items():
        hold = None
        for r in rs:
            if r.op == read.NAMES["EDIT_HOLD"]:
                hold = r
            elif r.op == read.NAMES["EDIT"] and hold is not None:
                pauses.append((r.t - hold.t, host, rank, agent, hold.t))
                hold = None
    pauses.sort(reverse=True)
    if pauses:
        total = sum(g for g, *_ in pauses)
        print(f"\nEDIT_HOLD -> EDIT pauses: {len(pauses)} in total, longest {ms(pauses[0][0])} ms, "
              f"sum {ms(total)} ms")
        for gap, host, rank, agent, t in pauses[: a.top]:
            print(f"  {ms(gap)} ms  host {host} rank {rank} agent {agent}  held at t+{ms(t)} ms")
    else:
        print("\nEDIT_HOLD -> EDIT pauses: 0 in total")

    # Leader events: sends to workers (and how many hit a full route), panics, refusals, deadlocks.
    leader_sends = Counter()
    panics, refusals, deadlocks = [], [], []
    for rs in per_worker.values():
        for r in rs:
            if r.op == read.NAMES["LEADER_SEND"]:
                leader_sends[(r.host, r.rank, r.agent, r.a, r.b & 0xFFFFFFFF, bool(r.b >> 32))] += 1
            elif r.op == read.NAMES["PANIC"]:
                panics.append(r)
            elif r.op == read.NAMES["REFUSED"]:
                refusals.append(r)
            elif r.op == read.NAMES["DEADLOCK"]:
                deadlocks.append(r)
    total_ls = sum(leader_sends.values())
    full_ls = sum(n for (_, _, _, _, _, full), n in leader_sends.items() if full)
    print(f"\nLEADER_SEND: {total_ls} in total, {full_ls} full")
    for (host, rank, agent, tag, to, full), n in sorted(leader_sends.items()):
        if full:
            print(f"  host {host} rank {rank} agent {agent}: {symbols.tag_name(tag)} -> w{to}: {n} full")
    for name, events in (("PANIC", panics), ("REFUSED", refusals), ("DEADLOCK", deadlocks)):
        if events:
            print(f"{name}: {len(events)}")
            for r in events[: a.top]:
                print(f"  t+{ms(r.t)} ms  {where(r)}  {read.describe(symbols, r, worker_of(r))}")

    print("\nper-worker step throughput (steps of one (host, rank, agent)):")
    rates = defaultdict(dict)
    for (host, rank, agent), rs in sorted(per_worker.items()):
        w = symbols.worker_of(host, rank, agent, dumps)
        ends = [r for r in rs if r.op == read.NAMES["STEP_END"]]
        starts = [r for r in rs if r.op == read.NAMES["STEP_START"]]
        if not ends or not starts:
            continue
        span = max(r.t for r in ends) - min(r.t for r in starts)
        rate = (len(ends) / span * 1_000_000_000) if span else float("inf")
        name = symbols.worker_state(host, w) if w is not None else "leader"
        rates[name][w] = rate
        print(f"  host {host} rank {rank} agent {agent} ({name}): {len(ends)} steps in {ms(span)} ms "
              f"({rate:.0f} steps/s, {ms(span / max(len(ends), 1))} ms/step)")

    # Throughput imbalance between workers of the same state type: one starved worker shows as a
    # rate far under its peers'.
    for name, by_worker in sorted(rates.items()):
        if name in (None, "leader") or len(by_worker) < 2:
            continue
        lo_w = min(by_worker, key=by_worker.get)
        hi_w = max(by_worker, key=by_worker.get)
        lo, hi = by_worker[lo_w], by_worker[hi_w]
        if hi > 3 * lo:
            print(f"\nthroughput imbalance among workers of state {name}: "
                  f"w{lo_w} at {lo:.0f} steps/s vs w{hi_w} at {hi:.0f} steps/s "
                  f"({hi / max(lo, 1e-9):.1f}x)")


if __name__ == "__main__":
    sys.exit(main())
