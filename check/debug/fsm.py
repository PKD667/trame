#!/usr/bin/env python3
"""Extract the observed per-worker finite-state automaton from trame debug dumps (docs/debug.md).

Reads `manifest-h<host>.json` and `h*-r*.dump` files and reconstructs the observed state machine of
each worker (step executions, wait conditions, terminal states, transition counts, and median/max
dwell times), plus the observed inter-worker communication edges.

Output formats:
  (default)   compact text transition table per worker
  --mermaid   Mermaid stateDiagram-v2 (pasteable into Markdown / GitHub)
  --dot       Graphviz DOT automaton
  --tla       TLA+ behavioral skeleton (States, Init, Next, TypeOK) derived from observed transitions

Usage:
  check/debug/fsm.py DIR [--mermaid | --dot | --tla]

Stdlib only.
"""

from __future__ import annotations

import argparse
import os
import statistics
import sys
from collections import Counter, defaultdict

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import read  # noqa: E402


def sanitize(label):
    out = "".join(c if c.isalnum() or c == "_" else "_" for c in label)
    if not out or out[0].isdigit():
        out = "S_" + out
    return out


def extract(directory):
    dumps = read.read_dir(directory)
    if not dumps:
        raise ValueError(f"{directory}: no dump files")
    symbols = read.read_manifests(directory)
    N = read.NAMES

    # Per (host, worker): sequence of (state_label, t_ns)
    per_worker = defaultdict(list)
    comm_edges = Counter()  # (host, from_str, to_str, tag_str) -> count

    for h, recs in dumps:
        for r in recs:
            w = symbols.worker_of(r.host, r.rank, r.agent, dumps)
            if r.op == N["STEP_START"]:
                sname = symbols.step_name(r.host, w, r.a)
                per_worker[(r.host, w)].append((f"RUN({sname})", r.t))
            elif r.op == N["STEP_END"]:
                sname = symbols.step_name(r.host, w, r.a)
                if r.b == 0:
                    per_worker[(r.host, w)].append((f"PROGRESS({sname})", r.t))
                elif r.b == 2:
                    per_worker[(r.host, w)].append((f"DONE({sname})", r.t))
                elif r.b == 3:
                    per_worker[(r.host, w)].append((f"ERR({sname})", r.t))
            elif r.op == N["WAIT"]:
                what = read.wait_what(symbols, r, w)
                per_worker[(r.host, w)].append((f"WAIT({what})", r.t))
            elif r.op == N["DEADLOCK"]:
                per_worker[(r.host, r.a if r.a != (1 << 64) - 1 else None)].append(("DEADLOCK", r.t))
            elif r.op == N["PANIC"]:
                per_worker[(r.host, r.a if r.a != (1 << 64) - 1 else None)].append(("ABORT", r.t))
            elif r.op == N["SEND"] and symbols.has(r.host):
                rt = symbols.out_route(r.host, w, r.b)
                if rt:
                    comm_edges[(r.host, rt["from"], rt["to"], symbols.tag_name(r.a))] += 1

    automata = {}
    for key, seq in sorted(per_worker.items(), key=lambda kv: (kv[0][0], -1 if kv[0][1] is None else kv[0][1])):
        seq.sort(key=lambda x: x[1])
        transitions = defaultdict(list)  # (src, dst) -> [dwell_ns]
        states = []
        seen = set()
        for s, _ in seq:
            if s not in seen:
                seen.add(s)
                states.append(s)
        prev_s, prev_t = "INIT", seq[0][1] if seq else 0
        for s, t in seq:
            transitions[(prev_s, s)].append(max(0, t - prev_t))
            prev_s, prev_t = s, t
        automata[key] = {
            "state_type": symbols.worker_state(key[0], key[1]) or f"w{key[1]}",
            "states": ["INIT"] + states,
            "transitions": transitions,
        }
    return automata, comm_edges


def render_text(automata, comm_edges):
    for (host, w), a in automata.items():
        who = f"h{host}:w{w}" if w is not None else f"h{host}:leader"
        print(f"=== {who} ({a['state_type']}) ===")
        for (src, dst), dwells in sorted(a["transitions"].items()):
            med_us = statistics.median(dwells) / 1000.0
            max_us = max(dwells) / 1000.0
            print(f"  {src:<28} -> {dst:<28}  x{len(dwells):<5}  med {med_us:7.1f} us  max {max_us:7.1f} us")
    if comm_edges:
        print("=== observed communication edges ===")
        for (host, frm, to, tag), n in sorted(comm_edges.items()):
            print(f"  h{host} {frm} -> {to} [{tag}]: {n} frame(s)")


def render_mermaid(automata):
    print("stateDiagram-v2")
    for (host, w), a in automata.items():
        who = f"h{host}_w{w}" if w is not None else f"h{host}_leader"
        print(f"  state \"{who} ({a['state_type']})\" as {who} {{")
        for (src, dst), dwells in sorted(a["transitions"].items()):
            s_id = "[*]" if src == "INIT" else sanitize(f"{who}_{src}")
            d_id = sanitize(f"{who}_{dst}")
            if src != "INIT":
                print(f"    {s_id}: {src}")
            print(f"    {d_id}: {dst}")
            print(f"    {s_id} --> {d_id}: x{len(dwells)}")
        print("  }")


def render_dot(automata, comm_edges):
    print("digraph trame_fsm {")
    print('  rankdir=LR; node [shape=box fontname="monospace"]; edge [fontname="monospace"];')
    for (host, w), a in automata.items():
        who = f"h{host}_w{w}" if w is not None else f"h{host}_leader"
        print(f'  subgraph cluster_{who} {{ label="{who} ({a["state_type"]})";')
        for (src, dst), dwells in sorted(a["transitions"].items()):
            s_id = sanitize(f"{who}_{src}")
            d_id = sanitize(f"{who}_{dst}")
            print(f'    {s_id} [label="{src}"]; {d_id} [label="{dst}"];')
            print(f'    {s_id} -> {d_id} [label="x{len(dwells)}"];')
        print("  }")
    print("}")


def render_tla(automata):
    print("---- MODULE ObservedTrameFSM ----")
    print("\\* Auto-extracted observed state machine from trame debug dumps (check/debug/fsm.py).")
    print("EXTENDS Naturals")
    w_ids = [f"h{h}_w{w}" if w is not None else f"h{h}_leader" for (h, w) in automata]
    print(f"VARIABLES {', '.join(w_ids)}")
    print(f"vars == <<{', '.join(w_ids)}>>")
    print("")
    for (host, w), a in automata.items():
        wid = f"h{host}_w{w}" if w is not None else f"h{host}_leader"
        st_set = ", ".join(f'"{s}"' for s in a["states"])
        print(f"States_{wid} == {{{st_set}}}")
    print("")
    print("TypeOK ==")
    for (host, w) in automata:
        wid = f"h{host}_w{w}" if w is not None else f"h{host}_leader"
        print(f"  /\\ {wid} \\in States_{wid}")
    print("")
    print("Init ==")
    for (host, w) in automata:
        wid = f"h{host}_w{w}" if w is not None else f"h{host}_leader"
        print(f'  /\\ {wid} = "INIT"')
    print("")
    for (host, w), a in automata.items():
        wid = f"h{host}_w{w}" if w is not None else f"h{host}_leader"
        others = [o for o in w_ids if o != wid]
        unch = f" /\\ UNCHANGED <<{', '.join(others)}>>" if others else ""
        print(f"Step_{wid} ==")
        for (src, dst) in sorted(a["transitions"].keys()):
            print(f'  \\/ ({wid} = "{src}" /\\ {wid}\' = "{dst}"{unch})')
        print("")
    print("Next ==")
    for wid in w_ids:
        print(f"  \\/ Step_{wid}")
    print("")
    print("Spec == Init /\\ [][Next]_vars")
    print("====")


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0], epilog="docs/debug.md")
    p.add_argument("dir", help="a directory of trame debug dumps")
    g = p.add_mutually_exclusive_group()
    g.add_argument("--mermaid", action="store_true", help="emit Mermaid stateDiagram-v2")
    g.add_argument("--dot", action="store_true", help="emit Graphviz DOT")
    g.add_argument("--tla", action="store_true", help="emit TLA+ behavioral skeleton")
    a = p.parse_args(argv)

    try:
        automata, comm_edges = extract(a.dir)
    except ValueError as e:
        return p.error(str(e))

    if a.mermaid:
        render_mermaid(automata)
    elif a.dot:
        render_dot(automata, comm_edges)
    elif a.tla:
        render_tla(automata)
    else:
        render_text(automata, comm_edges)
    return 0


if __name__ == "__main__":
    sys.exit(main())
