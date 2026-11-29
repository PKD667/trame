#!/usr/bin/env python3
"""Mutation test of verify.py: a clean synthetic run must verify, and each single-point mutant of it
must yield exactly its expected findings (no miss, no extra). Run by checks.debug-dump; stdlib only.

The run (one host, three ranks: rank 0 is w0 with two agents, rank 1 is w1, rank 2 the leader):
  w0 steps a (R=F0 W=F0), b (R=F1 W=F1), c (R=POOL); a and b overlap on two agents (disjoint fields).
  w1 steps s (R=F0 W=F0) and its stop step `stop`.
  routes: w0->w1 Ping (lossless), w1->Leader Report (lossy), Leader->w0 Cmd.
"""

import copy
import os
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import read  # noqa: E402

N = read.NAMES
POOL = 1 << 63
T0 = 1_700_000_000_000_000_000
PING, REPORT, CMD = 0x1000, 0x1001, 0x1002


def manifest(masks=True):
    def worker(wid, steps, has_stop):
        w = {"id": wid, "state": f"demo::W{wid}", "steps": [s for s, _, _ in steps], "has_stop": has_stop}
        if masks:
            w["step_info"] = [{"name": s, "reads": r, "writes": wr} for s, r, wr in steps]
        return w

    def route(rid, frm, to, tag, ty, lossy, out_i, in_i):
        return {"id": rid, "from": frm, "to": to, "tag": tag, "type": ty, "size": 4, "cap": 2,
                "lossy": lossy, "from_out_idx": out_i, "to_in_idx": in_i}

    return {"version": 1, "host": 0, "hosts": 1, "pool": "demo::Pool",
            "workers": [worker(0, [("a", 1, 1), ("b", 2, 2), ("c", POOL, 0)], False),
                        worker(1, [("s", 1, 1), ("stop", 1, 1)], True)],
            "routes": [route(0, "w0", "w1", PING, "demo::Ping", False, 0, 0),
                       route(1, "w1", "Leader", REPORT, "demo::Report", True, 0, None),
                       route(2, "Leader", "w0", CMD, "demo::Cmd", False, None, 0)]}


def r(t, op, a=0, b=0, agent=0):
    return [t, op, a, b, agent]


def clean():
    """rank -> list of [t, op, a, b, agent]."""
    return {
        0: [r(0, "STEP_START", 0), r(5, "STEP_START", 1, agent=1), r(10, "STEP_END", 0, 0),
            r(15, "STEP_END", 1, 0, agent=1), r(20, "SEND", PING, 0), r(22, "RECV_HIT", CMD, 0),
            r(30, "STEP_START", 2), r(40, "STEP_END", 2, 2)],
        1: [r(25, "RECV_HIT", PING, 0), r(26, "STEP_START", 0), r(28, "SEND", REPORT, 0),
            r(29, "STEP_END", 0, 2), r(60, "STEP_START", 1), r(61, "STEP_END", 1, 2)],
        2: [r(18, "LEADER_SEND", CMD, 0), r(44, "EDIT_HOLD", 1, 1), r(45, "EDIT", 1, 1),
            r(50, "EDIT_HOLD", 2, 0), r(52, "EDIT", 2, 0), r(55, "STOP"),
            r(58, "LEADER_RECV", REPORT, 1), r(70, "JOIN", 2)],
    }


def write(d, ranks, man, short=None):
    import json
    with open(os.path.join(d, "manifest-h0.json"), "w") as f:
        json.dump(man, f)
    for rank, recs in ranks.items():
        recs = sorted(recs, key=lambda x: x[0])
        count = len(recs) if short != rank else len(recs) + 5
        with open(os.path.join(d, f"h0-r{rank}.dump"), "wb") as f:
            f.write(read.HEADER.pack(read.MAGIC, read.VERSION, 0, rank, 42, 1 << 20, read.REC_SIZE, count, T0))
            for t, op, a, b, agent in recs:  # t in ms, written in ns
                f.write(read.RECORD.pack(round(t * 1_000_000), a, b, rank, 0, agent, N[op]))


def find(ranks, rank, t, op):
    for x in ranks[rank]:
        if x[0] == t and x[1] == op:
            return x
    raise KeyError((rank, t, op))


def mutant(fn, man=None):
    ranks = copy.deepcopy(clean())
    fn(ranks)
    return ranks, man or manifest()


def run(ranks, man, short=None, strict=False, eps=None):
    import json
    with tempfile.TemporaryDirectory(prefix="trame-verify-") as d:
        write(d, ranks, man, short)
        args = [sys.executable, os.path.join(HERE, "verify.py"), d, "--json"] + (["--strict"] if strict else []) + (
            ["--epsilon-us", str(eps)] if eps is not None else [])
        p = subprocess.run(args, capture_output=True, text=True)
        if p.returncode not in (0, 1):
            raise SystemExit(f"verify.py crashed: {p.stderr}")
        return p.returncode, json.loads(p.stdout)


def clauses(res, kind):
    return sorted({f["clause"] for f in res[kind]})


def set_(rank, at, op, **kw):
    def f(ranks):
        x = find(ranks, rank, at, op)
        for k, v in kw.items():
            x[{"t": 0, "a": 2, "b": 3}[k]] = v
    return f


def retype(rank, t, op, new):
    return lambda ranks: find(ranks, rank, t, op).__setitem__(1, new)


def add(rank, *recs):
    return lambda ranks: ranks[rank].extend(recs)


def drop(rank, t, op):
    return lambda ranks: ranks[rank].remove(find(ranks, rank, t, op))


def both(*fs):
    def f(ranks):
        for g in fs:
            g(ranks)
    return f


CASES = [
    # name, mutation, expected violations, expected suspects
    ("S1 self-overlap", add(0, r(2, "STEP_START", 0, agent=2), r(3, "STEP_END", 0, 0, agent=2)), ["S1"], []),
    ("S4 edit inside a step", both(set_(2, 44, "EDIT_HOLD", t=24), set_(2, 45, "EDIT", t=27)), ["S4"], []),
    ("P2 pool edit inside a pool step", set_(2, 52, "EDIT", t=35), ["P2"], []),
    ("S8 restart after Err, same agent", set_(1, 29, "STEP_END", b=3), ["S8"], []),
    ("S8x start after Err, other agent", set_(0, 15, "STEP_END", b=3), [], ["S8x"]),
    ("DONE restart", add(0, r(46, "STEP_START", 2, agent=1), r(47, "STEP_END", 2, 0, agent=1)), ["DONE"], []),
    # Full means the frame was not sent, so the leader's receive of it is a phantom too.
    ("T2 Full on a lossy route", retype(1, 28, "SEND", "SEND_FULL"), ["T2", "T3"], []),
    ("T2 undeclared route", set_(0, 20, "SEND", b=5), ["T2"], []),
    # The Ping w1 receives was then never sent: T3 as well.
    ("T2 wrong tag", set_(0, 20, "SEND", a=0x9999), ["T2", "T3"], []),
    ("T3 undeclared incoming route", set_(1, 25, "RECV_HIT", b=3), ["T3"], []),
    ("T3 phantom frame", add(1, r(25, "RECV_HIT", PING, 0)), ["T3"], []),
    ("LIFE end without start", drop(0, 0, "STEP_START"), ["LIFE"], []),
    ("LIFE bad status", set_(0, 10, "STEP_END", b=7), ["LIFE"], []),
    ("E2 open step at JOIN", drop(1, 61, "STEP_END"), ["E2"], []),
    ("S5 ordinary step after STOP", add(0, r(56, "STEP_START", 1, agent=1), r(57, "STEP_END", 1, 0, agent=1)), [], ["S5"]),
]


def main():
    failures = []

    def expect(name, ranks, man, viol, susp, short=None, eps=None):
        code, res = run(ranks, man, short, eps=eps)
        got_v, got_s = clauses(res, "violations"), clauses(res, "suspects")
        want_code = 1 if viol else 0
        if got_v != sorted(viol) or got_s != sorted(susp) or code != want_code:
            failures.append(f"{name}: violations {got_v} suspects {got_s} exit {code}; "
                            f"want {sorted(viol)} {sorted(susp)} exit {want_code}\n  {res['violations'] + res['suspects']}")
        return res

    expect("clean", clean(), manifest(), [], [])
    for name, fn, viol, susp in CASES:
        ranks, man = mutant(fn)
        expect(name, ranks, man, viol, susp)

    # S1 conflict: the same overlapping a/b run, with b now writing a's field.
    man = manifest()
    man["workers"][0]["step_info"][1]["writes"] = 3
    expect("S1 conflict", clean(), man, ["S1"], [])
    # Without masks the conflict cannot be seen, and the output says so.
    res = expect("S1 conflict, no masks", clean(), manifest(masks=False), [], [])
    if res["masks"]:
        failures.append("no-masks manifest reported as having masks")
    # Incomplete records: an unmatched end on a host with a DROP record is skipped, not reported.
    ranks, man = mutant(both(drop(0, 0, "STEP_START"), add(0, r(80, "DROP", 3, agent=255))))
    res = expect("skip on DROP", ranks, man, [], [])
    if not res["skipped"]:
        failures.append("skip on DROP: no skipped check reported")
    # A truncated file: header promises more than the file holds.
    res = expect("skip on truncation", *mutant(drop(1, 61, "STEP_END")), [], [], short=1)
    if not res["skipped"]:
        failures.append("skip on truncation: no skipped check reported")
    # Clock alignment: the leader's EDIT (rank 2) 50 us inside w1's step (rank 1) is two files, so
    # inside the default 100 us epsilon it proves nothing; with epsilon 0 it is S4.
    near = both(set_(2, 44, "EDIT_HOLD", t=25), set_(2, 45, "EDIT", t=26.05))
    expect("S4 within epsilon", *mutant(near), [], [])
    expect("S4 within epsilon, epsilon 0", *mutant(near), ["S4"], [], eps=0)
    # --strict turns a suspect into a failure.
    code, _ = run(*mutant(CASES[4][1]), strict=True)
    if code != 1:
        failures.append(f"--strict on a suspect exits {code}, want 1")

    total = len(CASES) + 8
    if failures:
        print("\n".join(failures))
        print(f"verify self-test: {len(failures)} of {total} cases FAILED")
        return 1
    print(f"verify self-test: ok ({total} cases: clean run, {len(CASES) + 1} mutants, no-masks, DROP, truncation, two epsilon cases, --strict)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
