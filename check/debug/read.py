#!/usr/bin/env python3
"""Read trame debug dumps (docs/debug.md): the record format as a module, and the reader.

A dump file is a 52-byte header followed by fixed 32-byte records, all little-endian:

  magic "TRAMEDMP" (8 bytes) | format version u32 = 1 | host u16 | rank u16 | launch id u64 |
  arena size u64 | record size u32 = 32 | count u64 | t0 wall clock u64 (ns since the epoch)

Each record is one event:

  t u64 (ns since the process's launch) | a u64 | b u64 | rank u32 | host u16 | agent u8 | op u8

`t0` aligns files approximately: their wall clocks are one kernel clock within a host, and cross-host
alignment is as good as the hosts' clock sync. The op table below says what `a` and `b` mean per op.

A directory holds one dump per process, named `h<host>-r<rank>.dump` (older runs: `rank<rank>.dump`),
and one symbol manifest per host, `manifest-h<host>.json` (docs/debug.md): the workers, their steps
and the topology's routes, so the tools can print names instead of raw tags and indices.

Usage as a module (this file has no CLI):

  import read
  header, records = read.read_dump("path/to/h0-r0.dump")
  dumps = read.read_dir("path/to/out")          # every dump, sorted by (host, rank)
  symbols = read.read_manifests("path/to/out")  # the manifest-h*.json sidecars ({} when none)
"""

from __future__ import annotations

import glob
import json
import os
import struct
import sys
from collections import namedtuple

MAGIC = b"TRAMEDMP"
VERSION = 1
REC_SIZE = 32

HEADER = struct.Struct("<8sIHHQQIQQ")  # magic version host rank launch arena rec_size count t0
RECORD = struct.Struct("<QQQIHBB")  # t a b rank host agent op
HEADER_LEN = HEADER.size  # 52

U64_MAX = 0xFFFFFFFFFFFFFFFF

# The op table: op -> (code, what a is, what b is). The codes are fixed (docs/debug.md).
OPS = {
    "STEP_START": (1, "step index", "0"),
    "STEP_END": (2, "step index", "status code (0 progress, 1 wait, 2 done, 3 error, 4 fresh)"),
    "SEND": (3, "message type tag (io::tag of the payload type)", "outgoing route id (worker_route numbering)"),
    "SEND_FULL": (4, "message type tag", "outgoing route id, as SEND"),
    "RECV_HIT": (5, "message type tag", "first incoming route id of the type (worker_incoming numbering)"),
    "RECV_MISS": (6, "message type tag", "0"),
    # Since the Wave 2 runtime update a WAIT is recorded AFTER the STEP_END that declared it:
    # a is a flag word (bit 0 frame, bit 1 room) and b is the room mask, bit k = outgoing route k.
    # A v1 dump records the WAIT right BEFORE the STEP_END, with a in 0/1/2 (void/room/frame) and
    # b the room's type tag; the readers' WAIT interval measures both layouts (docs/debug.md).
    "WAIT": (7, "flags: bit0 frame, bit1 room", "room mask: bit k = outgoing route k"),
    "WAKE": (8, "epoch before the idle", "epoch after the wake"),
    "EDIT": (9, "target: 1 worker, 2 pool", "worker index, 0 for the pool"),
    "STOP": (10, "0", "0"),
    "JOIN": (11, "workers of the run", "0"),
    "PEER_SEND": (12, "host sent to", "peer message tag"),
    "PEER_DRAIN": (13, "messages moved into pending", "arrivals so far"),
    "PEER_WAIT": (14, "0", "0"),
    "SHARE": (15, "bytes shared", "0"),
    "RELAY_IN": (16, "lane's route id (the route's index in the topology)", "frame bytes"),
    "RELAY_OUT": (17, "lane's route id, as RELAY_IN", "frame bytes"),
    "EPOCH_BUMP": (18, "epoch word's byte offset in the window", "epoch value after the bump"),
    "DROP": (19, "records dropped after the arena filled", "0"),
    "MARK": (20, "user marker", "0"),
    "LEADER_SEND": (21, "message type tag", "to_worker_idx | (full << 32)"),
    "LEADER_RECV": (22, "message type tag", "hit (1) or miss (0)"),
    "PANIC": (23, "worker index, u64::MAX for unknown", "0"),
    "REFUSED": (24, "code 1..=11 (REFUSED_NAMES)", "detail"),
    "DEADLOCK": (25, "worker index or u64::MAX", "waiting step mask"),
    "EDIT_HOLD": (26, "target: 1 worker, 2 pool", "worker index, 0 for the pool"),
}
NAMES = {name: code for name, (code, _, _) in OPS.items()}
BY_CODE = {code: name for name, (code, _, _) in OPS.items()}

# REFUSED a-codes (docs/debug.md): a start/edit the runtime refused, with why.
REFUSED_NAMES = {
    1: "UnknownWorker",
    2: "Duplicate",
    3: "ZeroCapacity",
    4: "TwoOwners",
    5: "PoolType",
    6: "Alloc",
    7: "Share",
    8: "PoolUnset",
    9: "Unset",
    10: "CpuFeature",
    11: "Backend",
}

STEP_END_STATUS = {0: "progress", 1: "wait", 2: "done", 3: "error", 4: "fresh"}

Header = namedtuple("Header", "version host rank launch arena record_size count t0 path")
Record = namedtuple("Record", "t a b rank host agent op path")


def op_name(code):
    """The op's name, or f"op{code}" for a code this reader does not know."""
    return BY_CODE.get(code, f"op{code}")


def read_dump(path):
    """One dump file: (Header, [Record]) in file order. ValueError when the file is not a dump.

    Hardened against truncated and partial files: a short header raises ValueError; a header that
    promises more records than the file holds yields the records that are there (a stderr warning
    says what was cut), never a struct.error. Zeroed records (op 0: an arena slot another thread was
    mid-writing when a SIGUSR1 dump caught it) are skipped.
    """
    with open(path, "rb") as f:
        blob = f.read()
    if len(blob) < HEADER_LEN:
        raise ValueError(f"{path}: truncated dump: {len(blob)} byte(s), the header alone needs {HEADER_LEN}")
    magic, version, host, rank, launch, arena, rec_size, count, t0 = HEADER.unpack_from(blob, 0)
    if magic != MAGIC:
        raise ValueError(f"{path}: not a trame debug dump (magic {magic!r})")
    if version != VERSION:
        raise ValueError(f"{path}: format version {version}, this reader reads {VERSION}")
    if rec_size != REC_SIZE:
        raise ValueError(f"{path}: record size {rec_size}, this reader reads {REC_SIZE}")
    header = Header(version, host, rank, launch, arena, rec_size, count, t0, str(path))
    avail = (len(blob) - HEADER_LEN) // REC_SIZE
    if avail < count:
        print(f"read: {path}: TRUNCATED: header says {count} record(s), the file holds {avail} "
              f"({count - avail} lost — the run was killed or the copy was cut short)", file=sys.stderr)
    records = []
    for i in range(min(count, avail)):
        t, a, b, r, h, agent, op = RECORD.unpack_from(blob, HEADER_LEN + i * REC_SIZE)
        if op == 0:  # a zeroed slot, never a real event
            continue
        records.append(Record(t, a, b, r, h, agent, op, str(path)))
    return header, records


def dump_paths(directory):
    """The directory's dump files: h<host>-r<rank>.dump, or rank<rank>.dump when the directory has
    only the legacy naming. .tmp files (a dump being written) are never read."""
    paths = sorted(p for p in glob.glob(os.path.join(directory, "h*-r*.dump")) if not p.endswith(".tmp"))
    if not paths:
        paths = sorted(p for p in glob.glob(os.path.join(directory, "rank*.dump")) if not p.endswith(".tmp"))
    return paths


def read_dir(directory):
    """Every dump of a directory: [(Header, [Record])], sorted by (host, rank).

    Warns on stderr when the directory mixes several launches (t0 values more than 60 s apart): the
    tools merge them into one timeline, which is almost never what a reader wants.
    """
    dumps = []
    for path in dump_paths(directory):
        try:
            dumps.append(read_dump(path))
        except ValueError as e:
            print(f"read: skipping {e}", file=sys.stderr)
    dumps.sort(key=lambda d: (d[0].host, d[0].rank))
    t0s = sorted({h.t0 for h, _ in dumps})
    for a, b in zip(t0s, t0s[1:]):
        if b - a > 60_000_000_000:
            print(f"read: {directory}: several launches in one directory (t0s {t0s} differ by > 60 s); "
                  f"the tools read them as one run — split the directory if that is not so", file=sys.stderr)
            break
    return dumps


def read_manifests(directory):
    """Every manifest-h<host>.json of a directory as a Symbols; an empty Symbols when there are none."""
    return Symbols.load(directory)


# The v1/flags split for WAIT's b: a type tag is a full 64-bit hash, a room mask in practice a
# handful of bits (the runtime allows up to 64, so 2^20 is a heuristic, not a bound of the format).
ROOM_MASK_MAX = 1 << 20


def wait_layout(rec):
    """How one WAIT record encodes what it waits on: "flags" (Wave 2: the WAIT follows its STEP_END,
    a bit0 frame / bit1 room, b a room mask) or "legacy" (v1: the WAIT precedes its STEP_END, a in
    0/1/2 = void/room/frame, b the room's type tag). The encodings overlap on a in {1, 2}; b tells
    them apart: a legacy room carries the payload type's tag (a full u64, in practice above
    ROOM_MASK_MAX) in b, a legacy frame has b == 0, and a flags b is a room mask."""
    if rec.a == 1:
        return "legacy" if rec.b > ROOM_MASK_MAX else "flags"
    if rec.a == 2:
        return "legacy" if rec.b == 0 else "flags"
    return "flags"  # a 0 is void in both, a 3 exists only in the flags layout


def wait_what(symbols, rec, worker, layout=None):
    """A WAIT record as what it waited on: "frame", "room[w0->w1 (Token)]", "void"."""
    if layout is None:
        layout = wait_layout(rec)
    if layout == "legacy":
        return {0: "void", 2: "frame"}.get(rec.a, f"room[{symbols.tag_name(rec.b)}]")
    parts = []
    if rec.a & 1:
        parts.append("frame")
    if rec.a & 2:
        routes = "|".join(symbols.out_route_desc(rec.host, worker, k) for k in range(64) if rec.b >> k & 1) or "?"
        parts.append(f"room[{routes}]")
    return "|".join(parts) if parts else "void"


def _short(type_name):
    """ring::Hop -> Hop"""
    return type_name.rsplit("::", 1)[-1]


def _node(name):
    """A manifest endpoint: "w3" -> ("w", 3); anything else (e.g. "leader") -> (name, None)."""
    if isinstance(name, str) and name.startswith("w") and name[1:].isdigit():
        return ("w", int(name[1:]))
    return (name, None)


class Symbols:
    """The manifest-h<host>.json sidecars of one directory (docs/debug.md): workers, steps, routes.

    All lookups degrade gracefully: with no manifests (or a host, worker, step or route the manifests
    do not name) every method falls back to the raw number, so a tool never crashes on partial data.
    """

    def __init__(self):
        self.manifests = {}  # host -> the parsed json dict
        self.workers = {}  # host -> {worker id: worker dict}
        self.routes = {}  # host -> [route dict]
        self.routes_by_id = {}  # host -> {RouteId: route dict}
        self.out_routes = {}  # host -> {(worker id, from_out_idx): route dict}
        self.in_routes = {}  # host -> {(worker id, to_in_idx): route dict}
        self.tags = {}  # tag -> {full type name}

    @classmethod
    def load(cls, directory):
        s = cls()
        for path in sorted(glob.glob(os.path.join(directory, "manifest-h*.json"))):
            try:
                with open(path) as f:
                    m = json.load(f)
            except (OSError, ValueError) as e:
                print(f"read: skipping manifest {path}: {e}", file=sys.stderr)
                continue
            host = m.get("host")
            if host is None:
                print(f"read: manifest {path} has no host field; skipped", file=sys.stderr)
                continue
            s.manifests[host] = m
            s.workers[host] = {w.get("id"): w for w in m.get("workers", []) if isinstance(w.get("id"), int)}
            s.routes[host] = m.get("routes", [])
            s.routes_by_id[host] = {r["id"]: r for r in m.get("routes", []) if isinstance(r.get("id"), int)}
            outs, ins = {}, {}
            for r in m.get("routes", []):
                kind, w = _node(r.get("from"))
                if w is not None and isinstance(r.get("from_out_idx"), int):
                    outs[(w, r["from_out_idx"])] = r
                else:
                    outs[("leader", r.get("from_out_idx"))] = r
                kind, w = _node(r.get("to"))
                if w is not None and isinstance(r.get("to_in_idx"), int):
                    ins[(w, r["to_in_idx"])] = r
                else:
                    ins[("leader", r.get("to_in_idx"))] = r
            s.out_routes[host] = outs
            s.in_routes[host] = ins
            for r in m.get("routes", []):
                tag, ty = r.get("tag"), r.get("type")
                if isinstance(tag, int) and isinstance(ty, str):
                    s.tags.setdefault(tag, set()).add(ty)
        return s

    def has(self, host=None):
        """True when manifests were found (for host, when given)."""
        return bool(self.manifests) if host is None else host in self.manifests

    def pool(self, host):
        return self.manifests.get(host, {}).get("pool")

    def worker_state(self, host, worker):
        """The worker's state type, e.g. "ring::Hop", or None."""
        w = self.workers.get(host, {}).get(worker)
        return w.get("state") if w else None

    def tag_full(self, tag):
        """The tag's full type name, or None when no manifest names it."""
        fulls = self.tags.get(tag)
        if fulls and len(fulls) == 1:
            return next(iter(fulls))
        return None

    def tag_name(self, tag):
        """The tag's short type name ("Token"); the full name when short names collide; else hex."""
        fulls = self.tags.get(tag)
        if not fulls:
            return f"{tag:#018x}"
        shorts = {_short(f) for f in fulls}
        if len(shorts) == 1:
            return shorts.pop()
        return f"{tag:#018x} (ambiguous: {', '.join(sorted(fulls))})"

    def step_name(self, host, worker, step_idx):
        """The step's name from the worker's manifest, or f"step{idx}"."""
        w = self.workers.get(host, {}).get(worker) if worker is not None else None
        steps = w.get("steps") if w else None
        if steps and isinstance(step_idx, int) and 0 <= step_idx < len(steps):
            return steps[step_idx]
        return f"step{step_idx}"

    def step_info(self, host, worker, step_idx):
        """(name, reads_mask, writes_mask) for a step, or (name, None, None) if manifest lacks masks."""
        name = self.step_name(host, worker, step_idx)
        w = self.workers.get(host, {}).get(worker) if worker is not None else None
        infos = w.get("step_info") if w else None
        if infos and isinstance(step_idx, int) and 0 <= step_idx < len(infos):
            info = infos[step_idx]
            return (info.get("name", name), info.get("reads"), info.get("writes"))
        return (name, None, None)

    def has_stop(self, host, worker):
        w = self.workers.get(host, {}).get(worker) if worker is not None else None
        return bool(w.get("has_stop")) if w else False

    def step_count(self, host, worker):
        w = self.workers.get(host, {}).get(worker) if worker is not None else None
        steps = w.get("steps") if w else None
        return len(steps) if steps else 0

    def out_route(self, host, worker, out_idx):
        return self.out_routes.get(host, {}).get((worker if worker is not None else "leader", out_idx))

    def in_route(self, host, worker, in_idx):
        return self.in_routes.get(host, {}).get((worker if worker is not None else "leader", in_idx))

    def _describe_route(self, host, route):
        if route is None:
            return None
        return f"{route.get('from')}->{route.get('to')} ({self.tag_name(route.get('tag', 0))})"

    def route_desc(self, host, route_id):
        """A route by its topology RouteId: "w0->w1 (Token)", or f"route{id}"."""
        return self._describe_route(host, self.routes_by_id.get(host, {}).get(route_id)) or f"route{route_id}"

    def out_route_pair(self, host, worker, out_idx):
        """A worker's outgoing route as just its endpoints: "w0->w1", or f"out{idx}". A route always
        carries exactly the sent type, so a SEND's detail needs no type twice."""
        r = self.out_routes.get(host, {}).get((worker if worker is not None else "leader", out_idx))
        return f"{r.get('from')}->{r.get('to')}" if r else f"out{out_idx}"

    def in_route_pair(self, host, worker, in_idx):
        """A worker's incoming route as just its endpoints, or f"in{idx}"."""
        r = self.in_routes.get(host, {}).get((worker if worker is not None else "leader", in_idx))
        return f"{r.get('from')}->{r.get('to')}" if r else f"in{in_idx}"

    def out_route_desc(self, host, worker, out_idx):
        """A worker's outgoing route by its worker_route index ("w0->w1 (Token)"), or f"out{idx}".
        `worker` None means the leader's outgoing routes."""
        routes = self.out_routes.get(host, {})
        r = routes.get((worker if worker is not None else "leader", out_idx))
        return self._describe_route(host, r) or f"out{out_idx}"

    def in_route_desc(self, host, worker, in_idx):
        """A worker's incoming route by its worker_incoming index, or f"in{idx}".
        `worker` None means the leader's incoming routes."""
        routes = self.in_routes.get(host, {})
        r = routes.get((worker, in_idx)) if worker is not None else routes.get(("leader", in_idx))
        return self._describe_route(host, r) or f"in{in_idx}"

    def worker_of(self, host, rank, agent, dumps):
        """Which manifest worker id a record's (host, rank, agent) is, or None for a leader.

        On a host that runs as one process (one rank in the directory, and one host altogether):
        agent 0 is the Leader, agent k+1 is worker k. On a host of several processes — or any host
        of a multi-host directory, or a lone rank above 0 — the per-host local rank decides: it is
        rank - the host's first rank; local ranks 0..n_workers-1 are the workers, and the last local
        rank is the Leader (None). n_workers comes from the host's manifest when it has one, else
        the directory's highest rank of the host is taken to be the Leader.
        """
        ranks = sorted(h.rank for h, _ in dumps if h.host == host)
        if len(ranks) == 1 and rank == 0 and not any(h.host != host for h, _ in dumps):
            return None if agent == 0 else agent - 1
        local = rank - ranks[0]
        n_workers = len(self.workers.get(host, {})) or max(len(ranks) - 1, 0)
        return None if not 0 <= local < n_workers else local


def describe(symbols, rec, worker):
    """One record as a short human string ("SEND Token w0->w1"), names resolved via the manifests.

    `worker` is Symbols.worker_of for the record's (host, rank, agent) — the caller caches it. A WAIT's
    detail reads the Wave 2 flag word (bit 0 frame, bit 1 room, b the room mask); a v1 dump's WAIT
    (recorded before its STEP_END, a in 0/1/2, b a tag) may therefore print the wrong word — --raw
    shows the integers.
    """
    h, w = rec.host, worker
    op = rec.op
    if op == NAMES["STEP_START"]:
        return symbols.step_name(h, w, rec.a)
    if op == NAMES["STEP_END"]:
        return f"{symbols.step_name(h, w, rec.a)} -> {STEP_END_STATUS.get(rec.b, rec.b)}"
    if op in (NAMES["SEND"], NAMES["SEND_FULL"]):
        return f"{symbols.tag_name(rec.a)} -> {symbols.out_route_pair(h, w, rec.b)}"
    if op == NAMES["RECV_HIT"]:
        return f"{symbols.tag_name(rec.a)} on {symbols.in_route_pair(h, w, rec.b)}"
    if op == NAMES["RECV_MISS"]:
        return f"{symbols.tag_name(rec.a)} miss"
    if op == NAMES["WAIT"]:
        parts = []
        if rec.a & 1:
            parts.append("frame")
        if rec.a & 2:
            routes = "|".join(symbols.out_route_desc(h, w, k) for k in range(64) if rec.b >> k & 1) or "?"
            parts.append(f"room[{routes}]")
        return "|".join(parts) if parts else "void"
    if op == NAMES["WAKE"]:
        return f"epoch {rec.a} -> {rec.b}"
    if op in (NAMES["EDIT"], NAMES["EDIT_HOLD"]):
        if rec.a == 3:  # an edit whose function did not run: the worker had a result (src/debug.rs)
            return "pool (not run)" if rec.b == U64_MAX else f"worker w{rec.b} (not run: the worker had a result)"
        target = {1: "worker", 2: "pool"}.get(rec.a, f"target{rec.a}")
        return f"{target} w{rec.b}" if rec.a == 1 else target
    if op == NAMES["STOP"]:
        return ""
    if op == NAMES["JOIN"]:
        return f"{rec.a} workers"
    if op == NAMES["PEER_SEND"]:
        return f"-> host{rec.a} {symbols.tag_name(rec.b)}"
    if op == NAMES["PEER_DRAIN"]:
        return f"{rec.a} moved, {rec.b} arrivals"
    if op == NAMES["PEER_WAIT"]:
        return "waiting for peer hosts"
    if op == NAMES["SHARE"]:
        return f"{rec.a} bytes"
    if op in (NAMES["RELAY_IN"], NAMES["RELAY_OUT"]):
        return f"{symbols.route_desc(h, rec.a)} {rec.b}B"
    if op == NAMES["EPOCH_BUMP"]:
        return f"offset {rec.a} -> epoch {rec.b}"
    if op == NAMES["DROP"]:
        return f"{rec.a} dropped"
    if op == NAMES["MARK"]:
        return f"mark {rec.a}"
    if op == NAMES["LEADER_SEND"]:
        full = " (full)" if rec.b >> 32 else ""
        return f"{symbols.tag_name(rec.a)} -> w{rec.b & 0xFFFFFFFF}{full}"
    if op == NAMES["LEADER_RECV"]:
        return f"{symbols.tag_name(rec.a)} {'hit' if rec.b else 'miss'}"
    if op == NAMES["PANIC"]:
        return "worker ?" if rec.a == U64_MAX else f"w{rec.a}"
    if op == NAMES["REFUSED"]:
        # b is the worker the refusal names, when it names one (src/debug.rs refused)
        name = REFUSED_NAMES.get(rec.a, f"code{rec.a}")
        return f"{name} (worker {rec.b})" if rec.b else name
    if op == NAMES["DEADLOCK"]:
        who = "worker ?" if rec.a == U64_MAX else f"w{rec.a}"
        return f"{who} waiting_step_mask={rec.b:#x}"
    return ""
