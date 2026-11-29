"""The lab's side of the one judge of a program run: the rule itself is lab/lib/r1.py (CONTRACT.md R1), shared
with nix/validate.nix, the backends' validate-mutants.nix and check/programs/run.sh. This module adapts it to
a launch.Run (lab/lib/launch.py), whose stdout and stderrs the runners hold in memory, and reads the programs'
.panic and .expected files for the runners. Used by programs/run.py and mutants/run.py.

Environment (set by the closure): PROGRAMS (the program binaries), PANICS (optional: the directory of
<program>.panics files, the programs that must panic).
"""

from __future__ import annotations

import os
from pathlib import Path

import launch
import r1

normalise = r1.normalise
expected_for = r1.expected_for
read_expected = r1.read_expected


def programs() -> list[str]:
    """The programs of this build: the executable files of PROGRAMS, by name."""
    return sorted(p.name for p in Path(os.environ["PROGRAMS"]).iterdir() if os.access(p, os.X_OK))


def panic_line(name: str) -> str | None:
    """The line a program must print on stderr when it must panic (<name>.panics), else None."""
    if not os.environ.get("PANICS"):
        return None
    path = Path(os.environ["PANICS"]) / f"{name}.panics"
    return path.read_text().rstrip("\n") if path.exists() else None


def judge(res: launch.Run, got: str, expected: str | None, panic: str | None) -> str:
    """The verdict of one run: r1.judge's (ok, diff, exit, timeout), on the run's own hosts' stderr. The launch's
    own stderr is not a host's: a panic line there is not the program's."""
    return r1.judge(res.rc, [got], res.errs, expected, panic)
