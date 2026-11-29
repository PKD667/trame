#!/usr/bin/env python3
"""Root-cause analyzer for a directory of trame debug dumps (docs/debug.md): what hung, what refused,
what is starved, and why — names resolved via the manifest-h<host>.json sidecars.

Reads every dump in DIR and prints a prioritized report:

  1. run summary — hosts, records, span, dropped records, truncated files, whether JOIN was reached
     (no JOIN: INCOMPLETE / HUNG RUN — a SIGUSR1 snapshot or a crash);
  2. fatal events — PANIC, REFUSED (variant + hint), DEADLOCK (worker, steps, wait condition);
  3. hang analysis — for every agent still blocked at the dump's end, exactly what it waits on
     (frame vs room on which route), with wait cycles named as cycles;
  4. backpressure — routes with SEND_FULL ratios, capacity and what to widen;
  5. starvation — busy-polling (RECV_MISS without WAIT) and step-throughput imbalance;
  6. cross-host stalls — long PEER_WAIT gaps, RELAY_IN/RELAY_OUT asymmetry;
  7. edit pauses — long EDIT_HOLD -> EDIT durations.

Exit code 0 for a clean run, 1 when fatal/hang/deadlock issues were found (so a script can gate on
it; --no-fail forces 0). --json prints the report as one JSON object instead.

Usage: check/debug/diagnose.py DIR [--json] [--no-fail]   (also: trame debug diagnose DIR)

Stdlib only, like check/guarantees.py.
"""

from __future__ import annotations

import argparse
import json
import os
import sys
from collections import Counter, defaultdict

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import read  # noqa: E402  (the suite is run as a script; its directory holds read.py)

N = read.NAMES
MS = 1_000_000

# REFUSED variants (read.REFUSED_NAMES) to a first move. The codes say what the runtime refused;
# the dump does not say whose call it was — the hint names where to look.
REFUSED_HINTS = {
    1: "an edit or step names a worker index the plan does not have — check the worker count and every index against it",
    2: "the same worker id is declared twice — check the topology's worker list",
    3: "a route or pool was declared with capacity 0 — give it a capacity or drop it",
    4: "two owners claim one resource — check which worker each state/pool is assigned to",
    5: "a pool's element type does not match what the worker takes from it — check the pool's type",
    6: "the global allocator is not trame::Alloc — declare "
       "#[global_allocator] static ALLOC: trame::Alloc = trame::Alloc::new(std::alloc::System);",
    7: "a builder took more than its worker's share of the host's memory — shrink the builder, or "
       "raise the share (trame::system::info() in a builder answers it; the host's memory is "
       "declared with TRAME_AVAILABLE)", 
    8: "a worker takes from a pool that was never set — set the pool before the workers start",
    9: "state was read before it was set — check the step's writes and takes",
    10: "the binary needs CPU features this host lacks — rebuild for the host or drop the feature requirement",
    11: "the operation is unsupported by this backend — check the backend's documented surface",
}


def ms(ns):
    return f"{ns / MS:.3f}"


def analyze(directory, dumps, symbols):
    """The whole report as one dict. Every list is sorted worst-first; empty lists mean clean."""
    zero = min(h.t0 for h, _ in dumps)
    per_host_end = {}
    per_worker = defaultdict(list)
    total = 0
    dropped = 0
    truncated = []
    join = False
    fatal = []

    workers = {}

    def worker_of(r):
        key = (r.host, r.rank, r.agent)
        if key not in workers:
            workers[key] = symbols.worker_of(r.host, r.rank, r.agent, dumps)
        return workers[key]

    def where(r):
        w = worker_of(r)
        return f"host {r.host} " + (f"w{w}" if w is not None else "leader") + f" (rank {r.rank} agent {r.agent})"

    for h, records in dumps:
        try:
            present = (os.path.getsize(h.path) - read.HEADER_LEN) // read.REC_SIZE
        except OSError:
            present = len(records)
        if present < h.count:
            truncated.append({"file": os.path.basename(h.path), "expected": h.count, "present": present})
        for r in records:
            total += 1
            per_host_end[r.host] = max(per_host_end.get(r.host, 0), h.t0 + r.t)
            if r.op == N["DROP"]:
                dropped += r.a
            elif r.op == N["JOIN"]:
                join = True
            if r.op in (N["PANIC"], N["REFUSED"], N["DEADLOCK"]):
                text = read.describe(symbols, r, worker_of(r))
                if r.op == N["PANIC"]:
                    hint = "the run aborts at the leader's report; the panic message is in that worker's stderr"
                elif r.op == N["REFUSED"]:
                    hint = REFUSED_HINTS.get(r.a, "check the refusal's detail word and the launch's plan")
                else:
                    hint = ("the runtime declared this worker deadlocked: the steps in the mask never became "
                            "runnable — their wait conditions are what to check (see the hang analysis below)")
                fatal.append({"kind": read.op_name(r.op), "host": r.host, "rank": r.rank, "agent": r.agent,
                              "t_ms": (h.t0 + r.t - zero) / MS, "where": where(r), "text": text, "hint": hint})
            per_worker[(r.host, r.rank, r.agent)].append(r)

    # Missing ranks (docs/debug.md, Triggers): a host of several processes writes one dump per rank,
    # the workers at local ranks 0..W-1 and the leader at W. Fewer files than ranks means a rank
    # never wrote its dump: it was OOM-killed, or it crashed before its exit/SIGUSR1 dump.
    missing_ranks = []
    per_host_dumps = Counter(h.host for h, _ in dumps)
    for host in sorted(per_host_dumps):
        found = per_host_dumps[host]
        ranks = [h.rank for h, _ in dumps if h.host == host]
        if host not in symbols.manifests or (found <= 1 and (not ranks or ranks[0] == 0)):
            continue
        n_workers = len(symbols.workers.get(host, {}))
        if n_workers and found < n_workers + 1:
            missing_ranks.append(f"host {host} expected {n_workers + 1} rank dumps, found {found} — "
                                 "missing rank(s) likely OOM-killed (M6) or crashed before exit/SIGUSR1")

    # Alignment is per dump, never per host: a process's records count from its own launch (h.t0),
    # so wall = h.t0 + r.t and aligned = wall - zero — exactly how timeline.py merges the files.
    # Subtracting r.t from an absolute wall timestamp (or mixing hosts' t0s) answers nonsense like
    # 1.7e9 ms on a multi-host directory.
    per_host_end = {host: wall - zero for host, wall in per_host_end.items()}
    span = max(per_host_end.values()) if per_host_end else 0
    t0_of = {(h.host, h.rank): h.t0 for h, _ in dumps}

    def aligned_t(r):
        return t0_of[(r.host, r.rank)] + r.t - zero

    # --- hang analysis ---------------------------------------------------
    # An agent is blocked when its last record is a WAIT, a PEER_WAIT, or a STEP_END in the wait
    # status on a run that did not reach JOIN (or that recorded DEADLOCK). On a cleanly JOINed run
    # with no DEADLOCK, an extra agent thread of a multi-step worker may legitimately park in WAIT
    # while another agent finishes the worker or runs its stop step.
    has_deadlock = any(f["kind"] == "DEADLOCK" for f in fatal)
    blocked = []
    room_edges = []  # ((host, "w", from), (host, "w", to), route dict, host) for every room wait
    frame_waiters = []  # (worker, host, where-string)
    by_worker_id = {}  # (host, worker id) -> [(rank, agent)] for non-leader agents

    for (host, rank, agent), rs in sorted(per_worker.items()):
        if not rs:
            continue
        w = worker_of(rs[0])
        if w is not None:
            by_worker_id.setdefault((host, w), []).append((rank, agent))
        if join and not has_deadlock:
            continue
        last = rs[-1]
        since = max((per_host_end.get(host, aligned_t(last)) - aligned_t(last)) / MS, 0.0)
        kind = on = None
        if last.op == N["WAIT"]:
            kind = "wait"
            if read.wait_layout(last) == "legacy":
                # v1: a in 0/1/2 = void/room/frame, b the room's type tag
                on = {0: "waiting for nothing (wait(void))",
                      2: "waiting for a frame"}.get(last.a,
                      f"waiting for room on the route of {symbols.tag_name(last.b)}")
                if last.a == 2:
                    frame_waiters.append((w, host, where(last)))
            else:
                parts = []
                if last.a & 1:
                    parts.append("a frame")
                if last.a & 2:
                    for k in range(64):
                        if last.b >> k & 1:
                            route = _out_route(symbols, host, w, k)
                            parts.append(f"room on {symbols.out_route_desc(host, w, k)}")
                            if route is not None and str(route.get("to", "")).startswith("w"):
                                # The nodes carry their host: a host 1 cycle is found exactly like a
                                # host 0 one, and same-numbered workers of two hosts never collide.
                                room_edges.append(((host, "w", w), (host, "w", int(route["to"][1:])), route, host))
                on = "waiting for " + (" and ".join(parts) if parts else "nothing (wait(void))")
                if last.a & 1 and not (last.a & 2):
                    frame_waiters.append((w, host, where(last)))
        elif last.op == N["PEER_WAIT"]:
            kind = "wait"
            on = "waiting for peer host arrivals (the leader's idle)"
        elif last.op == N["STEP_END"] and last.b == 1:
            kind = "wait"
            on = (f"step '{symbols.step_name(host, w, last.a)}' ended in wait and no wake was recorded "
                  f"{'(v1 dump: the WAIT precedes the STEP_END)' if len(rs) > 1 and rs[-2].op == N['WAIT'] else ''}")
        elif not join and last.op == N["STEP_START"]:
            kind = "stuck"
            on = f"inside step '{symbols.step_name(host, w, last.a)}' (started, never ended)"
        elif not join and last.op not in (N["STOP"], N["JOIN"]):
            kind = "incomplete"
            on = (f"last record {read.op_name(last.op)} ({read.describe(symbols, last, w)}) at "
                  f"t+{ms(aligned_t(last))} ms — the run ended without JOIN")
        if kind:
            blocked.append({"host": host, "rank": rank, "agent": agent, "worker": w, "kind": kind,
                            "where": where(last), "blocked_on": on, "since_ms": since,
                            "t_ms": aligned_t(last) / MS})

    cycles = []
    for a, b, route, host in room_edges:
        if a == b:
            cycles.append((host, [a], [f"w{a[2]} waits for room on its own route "
                                       f"{symbols._describe_route(host, route)}"]))
    seen = set()  # (host, frozenset of the cycle's edges): the rotations of one cycle are one cycle

    def walk(start, node, path, labels, edges):
        for (na, nb, route, host) in room_edges:
            if na != node:
                continue
            label = f"w{na[2]} waits for room on {symbols._describe_route(host, route)}"
            if nb == start:
                if path:
                    key = (host, frozenset(edges + [(na, nb)]))
                    if key not in seen:
                        seen.add(key)
                        cycles.append((host, path + [start], labels + [label]))
            elif nb not in path and len(path) < 8:
                walk(start, nb, path + [nb], labels + [label], edges + [(na, nb)])

    for a, _, _, _ in room_edges:
        walk(a, a, [], [], [])
    # A cycle's text is capped at 16 edges; a longer one says how much is not shown.
    cycle_texts = []
    for host, path, labels in cycles:
        if len(path) < 2:
            continue
        text = " while ".join(labels[:16])
        if len(labels) > 16:
            text += f" … (+{len(labels) - 16} edge(s) not shown)"
        cycle_texts.append(f"host {host}: {text}")

    # Frame waiters whose feeders have ended or never sent: the wait can never fire.
    starved_frames = []
    for w, host, wh in frame_waiters:
        for route in symbols.routes.get(host, []):
            if read._node(route.get("to")) != ("w", w):
                continue
            frm_kind, fw = read._node(route.get("from"))
            if frm_kind != "w":
                continue
            senders = by_worker_id.get((host, fw), [])
            desc = symbols._describe_route(host, route)
            sent = any(any(r.op in (N["SEND"], N["SEND_FULL"]) and r.b == route.get("from_out_idx")
                           for r in per_worker[(host, rank, agent)]) for rank, agent in senders)
            sender_blocked = [b for b in blocked if b["host"] == host and b["worker"] == fw]
            if not sent:
                starved_frames.append(f"{wh} waits for a frame, but the sender of {desc} (w{fw}) never sent on it")
            elif sender_blocked:
                starved_frames.append(f"{wh} waits for a frame on {desc}, but its sender w{fw} is itself blocked: "
                                      + "; ".join(sorted({b['blocked_on'] for b in sender_blocked})))

    # --- backpressure ----------------------------------------------------
    sends, fulls = Counter(), Counter()
    for rs in per_worker.values():
        for r in rs:
            if r.op == N["SEND"]:
                sends[(r.host, worker_of(r), r.b)] += 1
            elif r.op == N["SEND_FULL"]:
                fulls[(r.host, worker_of(r), r.b)] += 1
    backpressure = []
    for (host, w, out_idx), n_full in fulls.items():
        n_send = sends.get((host, w, out_idx), 0)
        total_sends = n_send + n_full
        route = _out_route(symbols, host, w, out_idx)
        cap = route.get("cap") if route else None
        backpressure.append({
            "host": host, "worker": w, "route": symbols.out_route_desc(host, w, out_idx),
            "send": n_send, "send_full": n_full, "ratio": n_full / total_sends if total_sends else 0.0,
            "cap": cap,
            "hint": f"route capacity {cap}: raise cap, or check the receiver's throughput",
        })
    backpressure.sort(key=lambda e: -e["ratio"])

    # --- starvation ------------------------------------------------------
    starvation = []
    recv = defaultdict(lambda: [0, 0, 0])  # (host, rank, agent) -> [hit, miss, wait]
    for rs in per_worker.values():
        for r in rs:
            if r.op == N["RECV_HIT"]:
                recv[(r.host, r.rank, r.agent)][0] += 1
            elif r.op == N["RECV_MISS"]:
                recv[(r.host, r.rank, r.agent)][1] += 1
            elif r.op == N["WAIT"]:
                recv[(r.host, r.rank, r.agent)][2] += 1
    for (host, rank, agent), (hit, miss, wait) in sorted(recv.items()):
        if miss >= 100 and wait == 0:
            starvation.append(f"host {host} rank {rank} agent {agent}: {miss} RECV_MISS, {hit} RECV_HIT, no WAIT — "
                              "the step busy-polls (Status::Progress) instead of Status::wait().frame()")
    rates = defaultdict(dict)
    for (host, rank, agent), rs in per_worker.items():
        w = worker_of(rs[0]) if rs else None
        ends = [r for r in rs if r.op == N["STEP_END"]]
        starts = [r for r in rs if r.op == N["STEP_START"]]
        if w is None or not ends or not starts:
            continue
        span_w = max(r.t for r in ends) - min(r.t for r in starts)
        rates[(host, symbols.worker_state(host, w))][w] = len(ends) / span_w * 1e9 if span_w else float("inf")
    for (host, state), by_w in sorted(rates.items(), key=lambda kv: str(kv[0])):
        if state is None or len(by_w) < 2:
            continue
        lo_w = min(by_w, key=by_w.get)
        hi_w = max(by_w, key=by_w.get)
        if by_w[hi_w] > 3 * by_w[lo_w]:
            starvation.append(f"host {host}: workers of state {state} are imbalanced: w{lo_w} at "
                              f"{by_w[lo_w]:.0f} steps/s vs w{hi_w} at {by_w[hi_w]:.0f} steps/s "
                              f"({by_w[hi_w] / max(by_w[lo_w], 1e-9):.1f}x) — check what w{lo_w} waits on above")

    # --- cross-host stalls ------------------------------------------------
    peer_stalls = []
    peer = defaultdict(list)
    for rs in per_worker.values():
        for r in rs:
            if r.op in (N["PEER_SEND"], N["PEER_DRAIN"], N["PEER_WAIT"]):
                peer[(r.host, r.rank)].append(r)
    for (host, rank), rs in peer.items():
        rs.sort(key=lambda r: r.t)
        for r, s in zip(rs, rs[1:]):
            gap = s.t - r.t
            if r.op == N["PEER_WAIT"] and gap > 100 * MS:
                peer_stalls.append(f"host {host} rank {rank}: PEER_WAIT at t+{ms(r.t)} ms held {ms(gap)} ms "
                                   f"before {read.op_name(s.op)} — the peer host was late")
    relay = defaultdict(lambda: defaultdict(lambda: [0, 0]))  # route id -> host -> [frames, bytes]
    for rs in per_worker.values():
        for r in rs:
            if r.op in (N["RELAY_IN"], N["RELAY_OUT"]):
                kind = "in" if r.op == N["RELAY_IN"] else "out"
                relay[r.a][(r.host, kind)][0] += 1
                relay[r.a][(r.host, kind)][1] += r.b
    relay_asym = []
    for route_id, by_host in sorted(relay.items()):
        outs = {h: v for (h, k), v in by_host.items() if k == "out"}
        ins = {h: v for (h, k), v in by_host.items() if k == "in"}
        if outs and ins:
            out_n = sum(v[0] for v in outs.values())
            in_n = sum(v[0] for v in ins.values())
            if out_n != in_n:
                relay_asym.append(f"route {symbols.route_desc(sorted(outs)[0], route_id)} "
                                  f"(RouteId {route_id}): {out_n} frame(s) relayed out, {in_n} taken in — "
                                  f"{out_n - in_n} in flight or lost")
        elif outs or ins:
            relay_asym.append(f"RouteId {route_id}: only {'RELAY_OUT' if outs else 'RELAY_IN'} recorded "
                              f"(hosts {sorted(h for h, _ in by_host)}) — the peer host's dump is missing or empty")

    # --- edit pauses ------------------------------------------------------
    edits = []
    for (host, rank, agent), rs in per_worker.items():
        hold = None
        for r in rs:
            if r.op == N["EDIT_HOLD"]:
                hold = r
            elif r.op == N["EDIT"] and hold is not None:
                edits.append({"host": host, "rank": rank, "agent": agent, "held_ms": (r.t - hold.t) / MS,
                              "at_ms": (t0_of[(hold.host, hold.rank)] + hold.t - zero) / MS})
                hold = None
    edits.sort(key=lambda e: -e["held_ms"])

    report = {
        "dir": directory,
        "summary": {
            "hosts": sorted({h.host for h, _ in dumps}),
            "files": [os.path.basename(h.path) for h, _ in dumps],
            "records": total,
            "span_ms": span / MS,
            "dropped": dropped,
            "truncated": truncated,
            "join": join,
            "manifests": [f"manifest-h{h}.json" for h in sorted(symbols.manifests)],
            "pool": {f"h{h}": symbols.pool(h) for h in sorted(symbols.manifests)},
        },
        "fatal": fatal,
        "blocked": blocked,
        "missing_ranks": missing_ranks,
        "cycles": cycle_texts,
        "starved_frames": starved_frames,
        "backpressure": backpressure,
        "starvation": starvation,
        "peer_stalls": peer_stalls,
        "relay_asymmetry": relay_asym,
        "edit_pauses": edits,
    }
    return report


def _out_route(symbols, host, worker, out_idx):
    routes = symbols.out_routes.get(host, {})
    return routes.get((worker if worker is not None else "leader", out_idx))

# A route is cross-host when its manifest says so; the current manifest carries no host per endpoint,
# so the tools infer cross-hostness from RELAY_* activity instead (the asymmetry check above).


def render(report):
    """The report as prioritized human text."""
    s = report["summary"]
    out = []
    out.append(f"trame diagnose: {report['dir']}")
    out.append(f"  hosts {s['hosts']}, {len(s['files'])} file(s), {s['records']} record(s), span {ms(s['span_ms'] * MS)} ms")
    out.append(f"  manifests: {s['manifests'] or 'none (names fall back to raw ids)'}")
    if s["dropped"]:
        out.append(f"  DROPPED RECORDS: {s['dropped']} (the arena filled; the tail of the run is missing)")
    for t in s["truncated"]:
        out.append(f"  TRUNCATED FILE: {t['file']}: header says {t['expected']} record(s), file holds {t['present']}")
    if not s["join"]:
        out.append("  !! INCOMPLETE / HUNG RUN: no JOIN record — the run was snapshot by SIGUSR1, or it "
                   "crashed, or it is still hung (docs/debug.md, Triggers)")
    else:
        out.append("  JOIN reached")
    for m in report["missing_ranks"]:
        out.append(f"  !! MISSING RANKS: {m}")

    def section(title, items, empty="none"):
        out.append("")
        out.append(f"== {title}")
        if not items:
            out.append(f"  {empty}")
        for it in items:
            out.append(f"  - {it}")

    if report["fatal"]:
        out.append("")
        out.append("== 1. FATAL EVENTS")
        for f in report["fatal"]:
            out.append(f"  ! {f['kind']} at t+{f['t_ms']:.3f} ms, {f['where']}: {f['text']}")
            out.append(f"      hint: {f['hint']}")
    else:
        out.append("")
        out.append("== 1. FATAL EVENTS: none")

    out.append("")
    out.append("== 2. HANG ANALYSIS (agents blocked at the dump's end)")
    if not report["blocked"]:
        out.append("  none — every agent ended")
    for b in report["blocked"]:
        out.append(f"  ! {b['where']}: {b['blocked_on']} (in that state for ~{b['since_ms']:.1f} ms at the dump's end)")
    if report["cycles"]:
        out.append("  wait cycles (each waiter holds what the next needs):")
        for c in report["cycles"]:
            out.append(f"    ! {c}")
    for sf in report["starved_frames"]:
        out.append(f"  ! {sf}")

    out.append("")
    out.append("== 3. BACKPRESSURE (SEND_FULL ratios)")
    if not report["backpressure"]:
        out.append("  none — no SEND_FULL anywhere")
    for e in report["backpressure"]:
        out.append(f"  - host {e['host']} w{e['worker']} route {e['route']}: {e['send_full']}/{e['send'] + e['send_full']}"
                   f" sends hit a full route ({e['ratio'] * 100:.0f}%), cap {e['cap']}")
        out.append(f"      hint: {e['hint']}")

    section("4. STARVATION & BUSY-POLLING", report["starvation"])
    section("5. CROSS-HOST STALLS", report["peer_stalls"] + report["relay_asymmetry"])
    if report["edit_pauses"]:
        worst = report["edit_pauses"][0]
        total = sum(e["held_ms"] for e in report["edit_pauses"])
        lines = [f"{len(report['edit_pauses'])} EDIT_HOLD -> EDIT pause(s), longest {ms(worst['held_ms'] * MS)} ms "
                 f"(host {worst['host']} rank {worst['rank']} agent {worst['agent']}), sum {ms(total * MS)} ms"]
        lines += [f"{ms(e['held_ms'] * MS)} ms at t+{e['at_ms']:.3f} ms (host {e['host']} rank {e['rank']} agent {e['agent']})"
                  for e in report["edit_pauses"][:5]]
        section("6. EDIT PAUSES", lines)
    else:
        section("6. EDIT PAUSES", [], "none")

    fatal = (bool(report["fatal"]) or bool(report["blocked"]) or bool(report["missing_ranks"])
             or not report["summary"]["join"])
    out.append("")
    out.append(f"verdict: {'PROBLEMS FOUND (exit 1)' if fatal else 'CLEAN (exit 0)'}")
    return "\n".join(out)


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0], epilog="docs/debug.md")
    p.add_argument("dir", help="a directory of h<host>-r<rank>.dump files (or legacy rank*.dump)")
    p.add_argument("--json", action="store_true", help="print the report as one JSON object")
    p.add_argument("--no-fail", action="store_true", help="exit 0 even when problems were found")
    a = p.parse_args(argv)

    dumps = read.read_dir(a.dir)
    if not dumps:
        return p.error(f"{a.dir}: no dump files")
    symbols = read.read_manifests(a.dir)
    report = analyze(a.dir, dumps, symbols)

    if a.json:
        print(json.dumps(report, indent=2, sort_keys=True))
    else:
        print(render(report))
    if a.no_fail:
        return 0
    bad = (report["fatal"] or report["blocked"] or report["missing_ranks"] or not report["summary"]["join"])
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
