#!/usr/bin/env python3
"""Check a trame debug dump against the scheduling and transport contract (docs/debug.md, Verify).

What a dump can prove. The dump is not the S9 trace: the S9 trace (sched.rs `Event`, checked by
`sched::check`) is recorded under the worker's slot lock and is linearizable by construction; the
dump is lock-free, one buffer per agent, with clock timestamps. Its records bound the model's events
(src/worker.rs, src/run.rs):

    Start_model <= STEP_START_dump <= STEP_END_dump <= End_model   (same step run)
    Hold_acquired <= EDIT_dump <= Release                           (EDIT is written inside the hold)
    Stop_model <= STOP_dump                                         (STOP is written after leader_stop)

and the records of one agent are in program order (file order). Within one file every time comes from
one clock (`Instant` since the process's launch). Across files the header's `t0` (wall clock sampled
at launch) aligns them only up to an error epsilon: an overlap or an order between records of two
files counts only past epsilon (`--epsilon-us`, default 100). Across hosts epsilon must cover the
hosts' clock sync. A finding is a *violation* when it follows from
these inequalities, a *suspect* when it needs an order the dump does not establish, and a check is
*skipped* on a host whose records are incomplete (a DROP record or a truncated file).

Violations (exit 1):
  S1   two dumped intervals of one worker overlap and the steps conflict (manifest `step_info` masks),
       or one step's dumped intervals overlap each other.
  S4   a worker edit's EDIT lies inside a dumped interval of a step of that worker.
  P2   a pool edit's EDIT lies inside a dumped interval of a step that reads the pool.
  S8   an agent starts a step after its own STEP_END returned Err (program order).
  DONE a step starts after a STEP_END of the same step returned Done (any agent: either a restart
       or two overlapping runs of one step, both forbidden by the model).
  T2   SEND_FULL on a lossy route; a SEND or SEND_FULL on a route the manifest does not declare for
       that worker, or with another type tag.
  T3   a RECV_HIT on an undeclared incoming route or with another type tag; more frames of one tag
       received on a host than were sent to it (hosts with complete records, local routes only).
  LIFE a STEP_END with no open STEP_START on its agent, or for another step; an agent starting a
       step while its previous one is open; a status code outside 0..3.
  E2   JOIN recorded on a host while a dumped step of that host is still open.
Suspects (exit 1 only with --strict):
  S5   a dumped STEP_START of an ordinary step after the dumped STOP of its host.
  S8x  a step of a worker starts on another agent after a STEP_END returned Err.
Not checked: T1 order (frames carry no sequence number), S2/S6 (the dump does not record the
wait conditions a start saw); `sched::check` on an S9 trace checks those (tests/conformance.rs).

Usage: check/debug/verify.py DIR [--json] [--strict] [--epsilon-us US]
Stdlib only.
"""

from __future__ import annotations

import argparse
import json
import os
import sys
from collections import Counter, defaultdict

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import read  # noqa: E402

POOL = 1 << 63  # sched.rs POOL
STATUS = {0: "Progress", 1: "Wait", 2: "Done", 3: "Err"}  # worker.rs end_code


def conflict(a, b):
    """Two (reads, writes) pairs conflict when one writes what the other reads or writes (S1)."""
    (r1, w1), (r2, w2) = a, b
    if None in (r1, w1, r2, w2):
        return False
    return bool(w1 & (r2 | w2) or w2 & (r1 | w1))


def verify_dir(directory, eps_ns=100_000):
    dumps = read.read_dir(directory)
    if not dumps:
        raise ValueError(f"{directory}: no dump files")
    sym = read.read_manifests(directory)
    N = read.NAMES
    findings, skipped = [], []

    def find(kind, clause, host, worker, t_ns, msg):
        findings.append({"kind": kind, "clause": clause, "host": host, "worker": worker,
                         "t_ms": round(t_ns / 1e6, 3), "message": msg})

    # Hosts whose records are incomplete: a DROP record, or a header promising more than the file holds.
    incomplete = {}
    for h, recs in dumps:
        avail = max(0, (os.path.getsize(h.path) - read.HEADER_LEN) // read.REC_SIZE)
        if avail < h.count:
            incomplete.setdefault(h.host, f"{os.path.basename(h.path)} truncated ({avail} of {h.count} records)")
        if any(r.op == N["DROP"] for r in recs):
            incomplete.setdefault(h.host, f"{os.path.basename(h.path)} dropped records (arena full)")
    for host, why in sorted(incomplete.items()):
        skipped.append({"host": host, "checks": ["LIFE (unmatched)", "E2", "T3 (counts)"], "why": why})

    zero = min(h.t0 for h, _ in dumps)
    INF = float("inf")

    def margin(fa, fb):
        """0 between records of one file (one process, one clock), eps across files."""
        return 0 if fa == fb else eps_ns

    # Pass 1, per file in file order (each agent's records in program order): step intervals, the
    # lifecycle checks that need no clock, and the point events.
    intervals = []            # dicts: host worker step s e fi agent code
    edits, stops, joins = [], {}, {}
    n = Counter()
    sent, got = Counter(), Counter()
    xhost_tags = defaultdict(set)
    for host, routes in sym.routes.items():
        for rt in routes:
            if isinstance(rt.get("from"), str) and rt["from"].startswith("h"):
                xhost_tags[host].add(rt.get("tag"))
    for fi, (h, recs) in enumerate(dumps):
        opened = {}            # agent -> interval
        failed = set()         # agents whose step returned Err
        wmap = {}
        for r in recs:
            op, host = r.op, r.host
            agent = (host, r.rank, r.agent)
            if agent not in wmap:
                wmap[agent] = sym.worker_of(host, r.rank, r.agent, dumps)
            w = wmap[agent]
            t = h.t0 + r.t - zero
            if r.agent == 255 and op in (N["STEP_START"], N["STEP_END"]):
                # Agent id 255 is shared by the 256th and later threads (docs/debug.md, Recording):
                # their records interleave, so there is no program order to pair them in.
                if not any(sk.get("agent") == 255 and sk["host"] == host for sk in skipped):
                    skipped.append({"host": host, "agent": 255, "checks": ["all step checks on agent 255"],
                                    "why": "agent id 255 is shared by threads 256 and later"})
                continue
            if op == N["STEP_START"]:
                n["starts"] += 1
                if agent in opened:
                    find("violation", "LIFE", host, w, t, f"agent {agent} starts {sym.step_name(host, w, r.a)} "
                         f"while {sym.step_name(host, w, opened[agent]['step'])} is open")
                if agent in failed:
                    find("violation", "S8", host, w, t, f"w{w} {sym.step_name(host, w, r.a)} starts on the agent whose step returned Err")
                iv = {"host": host, "worker": w, "step": r.a, "s": t, "e": INF, "fi": fi, "agent": agent, "code": None}
                opened[agent] = iv
                intervals.append(iv)
            elif op == N["STEP_END"]:
                n["ends"] += 1
                iv = opened.pop(agent, None)
                if iv is None:
                    if host not in incomplete:
                        find("violation", "LIFE", host, w, t, f"agent {agent} ends {sym.step_name(host, w, r.a)} with no open STEP_START")
                    continue
                if iv["step"] != r.a:
                    find("violation", "LIFE", host, w, t, f"agent {agent} ends {sym.step_name(host, w, r.a)} "
                         f"while {sym.step_name(host, w, iv['step'])} is open")
                iv["e"], iv["code"] = t, r.b
                if r.b == 3:
                    failed.add(agent)
                elif r.b not in STATUS:
                    find("violation", "LIFE", host, w, t, f"w{w} {sym.step_name(host, w, r.a)} ends with status code {r.b}")
            elif op == N["STOP"]:
                n["stops"] += 1
                stops.setdefault(host, (t, fi))
            elif op == N["EDIT"]:
                n["edits"] += 1
                if r.a in (1, 2):  # a=3: the function did not run, nothing to check (src/debug.rs edit_skipped)
                    edits.append((host, r.a, r.b, t, fi))
            elif op == N["JOIN"]:
                joins.setdefault(host, t)
            elif op in (N["SEND"], N["SEND_FULL"]):
                n["sends" if op == N["SEND"] else "fulls"] += 1
                tag, k = r.a, r.b
                rt = sym.out_route(host, w, k) if sym.has(host) else None
                if sym.has(host) and rt is None:
                    find("violation", "T2", host, w, t, f"w{w} sends on outgoing route {k}, which the manifest does not declare")
                    # Destination unknown: count it as local. Over-counting sends can hide a T3, never invent one.
                    if op == N["SEND"]:
                        sent[(host, tag)] += 1
                elif rt is not None:
                    if rt.get("tag") != tag:
                        find("violation", "T2", host, w, t, f"w{w} sends {sym.tag_name(tag)} on {sym.out_route_desc(host, w, k)}")
                    if op == N["SEND_FULL"] and rt.get("lossy"):
                        find("violation", "T2", host, w, t, f"Full on lossy route {sym.out_route_desc(host, w, k)}")
                    if op == N["SEND"] and not str(rt.get("to", "")).startswith("h"):
                        sent[(host, tag)] += 1
                elif op == N["SEND"]:
                    sent[(host, tag)] += 1
            elif op == N["LEADER_SEND"]:
                if not r.b >> 32:
                    sent[(host, r.a)] += 1
            elif op == N["RELAY_IN"]:
                rt = sym.routes_by_id.get(host, {}).get(r.a)
                if rt is not None:
                    sent[(host, rt.get("tag"))] += 1
            elif op == N["RECV_HIT"]:
                n["recvs"] += 1
                tag, k = r.a, r.b
                if sym.has(host):
                    rt = sym.in_route(host, w, k)
                    if rt is None:
                        find("violation", "T3", host, w, t, f"w{w} receives on incoming route {k}, which the manifest does not declare")
                    elif rt.get("tag") != tag:
                        find("violation", "T3", host, w, t, f"w{w} receives {sym.tag_name(tag)} on {sym.in_route_desc(host, w, k)}")
                got[(host, tag)] += 1
            elif op == N["LEADER_RECV"] and r.b == 1:
                got[(host, r.a)] += 1

    # Pass 2: interval checks, with margin 0 within a file and eps across files.
    by_worker = defaultdict(list)
    for iv in intervals:
        by_worker[(iv["host"], iv["worker"])].append(iv)
    for (host, w), ivs in by_worker.items():
        ivs.sort(key=lambda iv: iv["s"])
        name = lambda i: sym.step_name(host, w, i)  # noqa: E731
        active = []
        for iv in ivs:
            active = [a for a in active if a["e"] > iv["s"]]
            for a in active:
                overlap = min(a["e"], iv["e"]) - iv["s"]
                if overlap <= margin(a["fi"], iv["fi"]):
                    continue
                if a["step"] == iv["step"]:
                    find("violation", "S1", host, w, iv["s"], f"w{w} {name(iv['step'])} overlaps another run of itself")
                else:
                    mi, ma = sym.step_info(host, w, iv["step"])[1:], sym.step_info(host, w, a["step"])[1:]
                    if conflict(mi, ma):
                        find("violation", "S1", host, w, iv["s"],
                             f"w{w} {name(iv['step'])} (R={mi[0]:#x} W={mi[1]:#x}) overlaps conflicting "
                             f"{name(a['step'])} (R={ma[0]:#x} W={ma[1]:#x})")
            active.append(iv)
        # DONE: a run of a step that starts after a run of it returned Done.
        done = [iv for iv in ivs if iv["code"] == 2]
        for iv in ivs:
            for d in done:
                if d is not iv and d["step"] == iv["step"] and iv["s"] > d["e"] + margin(d["fi"], iv["fi"]):
                    find("violation", "DONE", host, w, iv["s"], f"w{w} {name(iv['step'])} starts after it returned Done")
                    break
        # S8x: a start on another agent after a step of the worker returned Err (the order across
        # agents is not established by the dump: a suspect).
        errs = [iv for iv in ivs if iv["code"] == 3]
        for iv in ivs:
            for e in errs:
                if e["agent"] != iv["agent"] and iv["s"] > e["e"] + margin(e["fi"], iv["fi"]):
                    find("suspect", "S8x", host, w, iv["s"], f"w{w} {name(iv['step'])} starts on another agent after a step of w{w} returned Err")
                    break
        # S5: an ordinary step that starts after the host's STOP (STOP is written after the model's
        # Stop, so this is a suspect, not a proof).
        if host in stops:
            st, sfi = stops[host]
            steps, has_stop = sym.step_count(host, w), sym.has_stop(host, w)
            for iv in ivs:
                is_stop = has_stop and steps and iv["step"] == steps - 1
                if not is_stop and iv["s"] > st + margin(sfi, iv["fi"]):
                    find("suspect", "S5", host, w, iv["s"], f"w{w} ordinary step {name(iv['step'])} starts after STOP")
    # S4 / P2: a step interval that contains an EDIT (written inside the hold, src/run.rs).
    for host, kind, target, p, efi in edits:
        if kind == 1:
            cands = by_worker.get((host, target), [])
        else:
            cands = [iv for (hh, _), ivs in by_worker.items() if hh == host for iv in ivs
                     if (sym.step_info(hh, iv["worker"], iv["step"])[1] or 0) & POOL]
        for iv in cands:
            m = margin(efi, iv["fi"])
            if iv["s"] + m < p < iv["e"] - m:
                if kind == 1:
                    find("violation", "S4", host, target, p, f"edit of w{target} runs while {sym.step_name(host, target, iv['step'])} runs")
                else:
                    find("violation", "P2", host, iv["worker"], p,
                         f"pool edit runs while w{iv['worker']} {sym.step_name(host, iv['worker'], iv['step'])} reads the pool")

    for (host, tag), k in sorted(got.items()):
        if host in incomplete or tag in xhost_tags.get(host, ()):
            continue
        if k > sent[(host, tag)]:
            find("violation", "T3", host, None, 0, f"host {host}: {k} frames of {sym.tag_name(tag)} received, {sent[(host, tag)]} sent")
    for iv in intervals:
        host = iv["host"]
        if iv["e"] == INF and host in joins and host not in incomplete:
            find("violation", "E2", host, iv["worker"], joins[host],
                 f"JOIN while w{iv['worker']} {sym.step_name(host, iv['worker'], iv['step'])} is open on agent {iv['agent']}")

    violations = [f for f in findings if f["kind"] == "violation"]
    suspects = [f for f in findings if f["kind"] == "suspect"]
    return {"dir": directory, "files": len(dumps), "events": sum(len(r) for _, r in dumps),
            "epsilon_us": eps_ns / 1000, "manifests": sorted(sym.manifests),
            "masks": any("step_info" in w for ws in sym.workers.values() for w in ws.values()),
            "counts": dict(n), "violations": violations, "suspects": suspects, "skipped": skipped}


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0], epilog="docs/debug.md")
    p.add_argument("dir", help="a directory of trame debug dumps")
    p.add_argument("--json", action="store_true", help="machine-readable output")
    p.add_argument("--strict", action="store_true", help="exit 1 on suspects too")
    p.add_argument("--epsilon-us", type=float, default=100.0,
                   help="clock alignment margin between records of two files (processes); default 100")
    a = p.parse_args(argv)
    try:
        res = verify_dir(a.dir, int(a.epsilon_us * 1000))
    except ValueError as e:
        return p.error(str(e))
    bad = bool(res["violations"]) or (a.strict and bool(res["suspects"]))
    if a.json:
        print(json.dumps(res, indent=2))
        return 1 if bad else 0
    c = res["counts"]
    print(f"trame verify: {res['dir']}")
    print(f"  {res['files']} file(s), {res['events']} record(s), manifests for hosts {res['manifests'] or 'none'}, "
          f"epsilon {res['epsilon_us']:g} us across files"
          f"{'' if res['masks'] else ' (no step masks: S1/P2 conflicts not checked)'}")
    print(f"  {c.get('starts', 0)} starts, {c.get('ends', 0)} ends, {c.get('sends', 0)} sends, "
          f"{c.get('fulls', 0)} full, {c.get('recvs', 0)} receives, {c.get('edits', 0)} edits, {c.get('stops', 0)} stops")
    for s in res["skipped"]:
        print(f"  skipped on host {s['host']}: {', '.join(s['checks'])} ({s['why']})")
    for f in res["violations"] + res["suspects"]:
        who = f"w{f['worker']}" if f["worker"] is not None else "-"
        print(f"  {f['kind']} [{f['clause']}] host {f['host']} {who} t+{f['t_ms']:.3f} ms: {f['message']}")
    if res["violations"]:
        print(f"verdict: VIOLATION ({len(res['violations'])} violation(s), {len(res['suspects'])} suspect(s))")
    elif res["suspects"]:
        print(f"verdict: SUSPECT ({len(res['suspects'])} suspect(s), no provable violation)")
    else:
        print("verdict: VERIFIED (no violation the dump can prove)")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
