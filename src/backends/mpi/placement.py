"""The placement of a launch on this backend, shared by `launch` and `serve`: how many workers each host is
given, how many ranks each host needs, and the mpirun command that starts them (src/backends/README.md, Launch).

Hosts are numbered machine-major: machine m holds hosts m*S .. m*S+S-1 (S = hosts per machine), and the world
ranks are numbered host by host. Each host has its own count of ranks, so the slots of a machine are the sum over
its hosts and TRAME_MPI_NODE_RANKS (transport/nodes.rs) lists the ranks of each host."""

from __future__ import annotations

import atexit
import os
import re
import subprocess
import sys
import tempfile
from dataclasses import dataclass
from pathlib import Path

# nixsci's lab library is how a launcher talks to its job's hosts (NIX_DEPLOY_HOSTFILE); a launcher built
# outside it (nix/export.nix, on a cluster without nixsci on PYTHONPATH) still places with the stdlib command
# below.
try:
    from nixsci.lab import mpi
except ImportError:
    mpi = None


class Usage(Exception):
    """The caller asked for something that cannot be launched; the message says what."""


def fail(msg: str) -> None:
    raise Usage(msg)


class NoTopology(Exception):
    """The probe run ended without asking for ranks: the program launches no topology, and that run was all of it."""

    def __init__(self, p: subprocess.CompletedProcess):
        self.p = p


def ranks_of(program: list[str], hosts: int, host: int) -> int:
    # The count is written to a file (TRAME_PROBE_OUT, backend.rs), not to stdout, which a test harness captures.
    with tempfile.TemporaryDirectory() as d:
        probe = Path(d) / "ranks"
        env = {**os.environ, "TRAME_PROBE": "ranks", "TRAME_PROBE_HOSTS": str(hosts), "TRAME_PROBE_HOST": str(host),
               "TRAME_PROBE_OUT": str(probe)}
        p = subprocess.run(["mpirun", "--oversubscribe", "-n", "1", *[a for n in ("TRAME_PROBE", "TRAME_PROBE_HOSTS",
                            "TRAME_PROBE_HOST", "TRAME_PROBE_OUT") for a in ("-x", n)], *program],
                           capture_output=True, text=True, env=env)
        # Read inside the directory's lifetime; its absence is not silent: it is a probe run that reported no
        # rank count, handled once below.
        text = probe.read_text() if probe.exists() else None
    # One behavior for a probe that reports no rank count (no file, or a file without the line): a program that
    # exited 0 launched no topology (the documented exit 3, src/backends/README.md, Launch); any other end is
    # refused with one message and one exit code. No rank count is substituted for the missing one, not even from
    # the probe's own refusal (backend.rs `no_probe`): a program that talks to its peers before its launch must be
    # given its workers, and a launcher that cannot place it refuses.
    m = re.search(r"^trame-ranks (\d+)$", text, re.M) if text is not None else None
    if not m and p.returncode == 0:
        raise NoTopology(p)
    if not m:
        sys.stderr.write(p.stdout + p.stderr)
        fail("the program did not report its rank count (is it built for this backend?)")
    return int(m.group(1))


def machines() -> list[tuple[str, int | None]]:
    """The job's machines as (name, slots), slots None when the line names no count: NIX_DEPLOY_HOSTFILE (a nixsci
    job), else TRAME_HOSTFILE, OAR_NODEFILE (the file OAR itself names) or OAR_NODE_FILE (a hostfile, or OAR's node
    file, whose lines may repeat: names are deduplicated in order, and a `NAME slots=N` line keeps its count — a
    later `NAME slots=N` fills the count of an earlier line that named none). None of them set: [] — this machine
    alone."""
    path = next((os.environ[v] for v in ("NIX_DEPLOY_HOSTFILE", "TRAME_HOSTFILE", "OAR_NODEFILE", "OAR_NODE_FILE")
                 if os.environ.get(v)), None)
    if not path:
        return []
    out: list[tuple[str, int | None]] = []
    seen: dict[str, int] = {}
    for line in Path(path).read_text().splitlines():
        words = line.split()
        if not words:
            continue
        n = next((re.fullmatch(r"(?:slots=)?(\d+)", w) for w in words[1:]), None)
        n = int(n.group(1)) if n else None
        if words[0] in seen:
            # A repeat names a machine already listed: keep the order, and take the count if the first line had none.
            i = seen[words[0]]
            if n is not None and out[i][1] is None:
                out[i] = (words[0], n)
            continue
        seen[words[0]] = len(out)
        out.append((words[0], n))
    return out


def machine_slots() -> list[int | None]:
    """Per machine, the slots its hostfile line names (`NAME slots=N` or `NAME N`), or None."""
    return [s for _, s in machines()] or [None]


def stdlib_command(ranks: int, bind: str, export: list[str], names: list[str], slots: list[int]) -> list[str]:
    """The mpirun words without nixsci: --oversubscribe on one machine, a hostfile of the job's machines (one slot
    count per machine) on several, the exported variables, and the launch agent when one is set."""
    cmd = ["mpirun"]
    if len(names) <= 1:
        cmd.append("--oversubscribe")
    cmd += ["-n", str(ranks)]
    if names:
        fd, path = tempfile.mkstemp(prefix="trame-hostfile-")
        with os.fdopen(fd, "w") as f:
            f.write("".join(f"{n} slots={s}\n" for n, s in zip(names, slots)))
        # `serve` execvp's this command, so the file must live past the process; `launch` runs it and exits, and
        # atexit removes the file then — after mpirun has read it.
        atexit.register(os.unlink, path)
        cmd += ["--hostfile", path]
    # --map-by slot places consecutive ranks on one host up to its slots: the rank blocks per host the placement
    # computed (TRAME_MPI_NODE_RANKS) depend on it, whatever MCA's mapping policy says otherwise.
    cmd += ["--map-by", "slot"]
    if bind and bind != "none":
        cmd += ["--bind-to", bind]
    cmd += [a for var in export for a in ("-x", var)]
    if os.environ.get("NIX_DEPLOY_AGENT"):
        cmd += ["--mca", "plm_rsh_agent", os.environ["NIX_DEPLOY_AGENT"]]
    return cmd


def usable_cores(machines_n: int) -> list[int]:
    """Per machine, the cores a process of it may run on (nproc follows the cpuset), asked on the machine itself."""
    ms = machines()
    if not ms:
        return [len(os.sched_getaffinity(0))]
    if mpi is not None and os.environ.get("NIX_DEPLOY_HOSTFILE"):
        cmd = mpi.command(machines_n, per_node=1)
    else:
        cmd = stdlib_command(machines_n, "none", [], [n for n, _ in ms], [1] * len(ms))
    cmd = cmd + ["--output", "tag", "nproc"]
    p = subprocess.run(cmd, capture_output=True, text=True)
    found = sorted((int(m.group(1)), int(m.group(2))) for m in re.finditer(r"^\[\d+,(\d+)\]<stdout>: ?(\d+)$", p.stdout, re.M))
    if len(found) != machines_n:
        fail(f"could not ask the {machines_n} machines for their cores (nproc): {p.stderr.strip()[-300:]}")
    return [n for _, n in found]


def counts_of(text: str, hosts: int, where: str) -> list[int]:
    try:
        counts = [int(x) for x in text.split(",")]
    except ValueError:
        counts = [0]
    if min(counts) < 1 or len(counts) not in (1, hosts):
        fail(f"{where} must be one worker count of 1 or more, or one per host ({hosts}), got {text!r}")
    return counts * hosts if len(counts) == 1 else counts


def workers_of(option: str | None, machines: int, split: int) -> list[int]:
    hosts = machines * split
    if option is not None:
        return counts_of(option, hosts, "--workers")
    if os.environ.get("TRAME_WORKERS"):
        return counts_of(os.environ["TRAME_WORKERS"], hosts, "TRAME_WORKERS")
    slots = machine_slots()
    cores = usable_cores(machines) if None in slots else slots
    slots = [cores[m] if n is None else n for m, n in enumerate(slots)]
    return [max(1, slots[h // split] // split) for h in range(hosts)]


@dataclass
class Placement:
    machines: int
    hosts: int
    workers: list[int]  # trame::workers(h), per host
    ranks: list[int]  # the ranks each host declares: its workers and its leader
    env: dict[str, str]
    cmd: list[str]  # mpirun and its options; the caller appends the program


def place(program: list[str], split: int, workers_opt: str | None, bind: str, extra_export: tuple[str, ...] = ()) -> Placement:
    """Decide the workers, ask each host's ranks of the program, and build the mpirun command.
    Raises NoTopology when the program launches none, and Usage when the job cannot be placed."""
    ms = machines()
    machines_n = max(1, len(ms))
    hosts = machines_n * split
    workers = workers_of(workers_opt, machines_n, split)
    ranks = [ranks_of(program, hosts, h) for h in range(hosts)]
    # The debug dump (docs/debug.md) travels with the launch that sets it, so a rank on another machine writes
    # beside its host's outputs too.
    env, export = dict(os.environ), ["TRAME_WORKERS", *extra_export,
                                     *(v for v in ("TRAME_DUMP_DIR", "TRAME_DUMP_BYTES") if v in os.environ)]
    env["TRAME_WORKERS"] = ",".join(map(str, workers))
    env.pop("TRAME_MPI_NODE_RANKS", None)
    if split > 1 or len(set(ranks)) > 1:
        env["TRAME_MPI_NODE_RANKS"] = ",".join(map(str, ranks))
        export.append("TRAME_MPI_NODE_RANKS")
    slots = [sum(ranks[m * split:(m + 1) * split]) for m in range(machines_n)]
    if mpi is not None and os.environ.get("NIX_DEPLOY_HOSTFILE"):
        # mpi.command writes the hostfile with one slot count for every machine; these machines' counts differ.
        cmd = mpi.command(sum(ranks), per_node=max(slots), bind=bind, export=export)
        if "--hostfile" in cmd:
            hostfile = Path(cmd[cmd.index("--hostfile") + 1])
            hostfile.write_text("".join(f"{n} slots={s}\n" for n, s in zip(mpi.hosts(), slots)))
        # The same mapping guarantee as the stdlib command's --map-by slot (stdlib_command). mpi.command may
        # already carry it, and Open MPI 5 refuses the option given twice.
        if "--map-by" not in cmd:
            cmd += ["--map-by", "slot"]
    else:
        # nixsci absent, or the machines named outside its job (TRAME_HOSTFILE, OAR_NODE_FILE): mpi.command reads
        # NIX_DEPLOY_HOSTFILE only, so the stdlib command places on the machines found above.
        cmd = stdlib_command(sum(ranks), bind, export, [n for n, _ in ms], slots)
    return Placement(machines_n, hosts, workers, ranks, env, cmd)
