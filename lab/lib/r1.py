"""The one judge of a program run: the R1 rule (CONTRACT.md R1, Obs(B, P, G) ⊆ Obs(T, P, G)) as a pass/fail for
one run of a program of check/programs/. One rule, one implementation: nix/validate.nix (the programs-<backend>
verdicts), a backend's validate-mutants.nix and check/programs/run.sh call the command line below, and
lab/lib/judge.py calls judge() for a launch.Run (lab/lib/launch.py). Before this file the rule was implemented
four times, with drift (host 0's stderr only versus any host's).

The rule, one behavior per failure:
  timeout   the launch's --timeout ended the run (exit status 124)
  refused   the launch refused the job (exit status 2, and no host wrote anything)
  exit      a program with a <name>.panics line must end non-zero with that line — exactly, as a line — on some
            host's stderr; any other program must end 0. Anything else is exit.
  diff      the judged stdout differs from the expected text (the difference goes to stderr, for whoever watches)
  ok        none of the above
The judged stdout: mode "all" joins the hosts' stdout in host order (a program written for H hosts, judged
against its <name>.hH.expected); mode "each" compares every host's stdout on its own (a program whose every host
prints the same text). Both compare after normalise. The stderr rule is the stricter of the two this file
unifies — any host's stderr, not host 0's only, and not the launch's own stderr: CONTRACT.md R1 states the
property and not the parser, so the reading that accepts less is the one that holds.
"""

from __future__ import annotations

import difflib
import sys
from pathlib import Path


def normalise(stdout: str) -> str:
    """The text that is compared: trailing newlines dropped, one newline at the end, empty stays empty."""
    text = stdout.rstrip("\n")
    return text + "\n" if text else ""


def read_expected(directory: Path, name: str, panic: str | None) -> str | None:
    """<name>.expected as text. A program that must panic may have none (leader_panics): None then."""
    path = directory / f"{name}.expected"
    if path.exists():
        return path.read_text()
    if panic is None:
        raise SystemExit(f"{name}: no {name}.expected, and no {name}.panics")
    return None


def expected_for(directory: Path, name: str, hosts: int, panic: str | None) -> tuple[str, str | None] | None:
    """How a program is judged on `hosts` hosts: ("all", text) compares the hosts' outputs one after the other,
    ("each", text) compares every host's output on its own. None: the program is written for another count."""
    if hosts > 1:
        exact = directory / f"{name}.h{hosts}.expected"
        if exact.exists():
            return ("all", exact.read_text())
        if any(directory.glob(f"{name}.h*.expected")):
            return None
    elif any(directory.glob(f"{name}.h*.expected")) and not (directory / f"{name}.expected").exists():
        return None
    return ("each", read_expected(directory, name, panic))


def judged(stdouts: list[str | None], expected: str, mode: str) -> bool:
    """Does the run's stdout match the expected text (the module docstring's two modes)?"""
    if mode == "all":
        return normalise("".join(s or "" for s in stdouts)) == normalise(expected)
    return bool(stdouts) and all(normalise(s or "") == normalise(expected) for s in stdouts)


def show_diff(stdouts: list[str | None], expected: str, mode: str) -> None:
    """The difference of a diff verdict, to stderr: a diagnostic, not the verdict."""
    exp = normalise(expected).splitlines(keepends=True)
    if mode == "all":
        texts = [("<all hosts>", "".join(s or "" for s in stdouts))]
    else:
        texts = [(f"host{h}.out", s or "") for h, s in enumerate(stdouts)]
    for name, got in texts:
        sys.stderr.writelines(difflib.unified_diff(exp, normalise(got).splitlines(keepends=True),
                                                   fromfile="expected", tofile=name))


def judge(rc: int, stdouts: list[str | None], stderrs: list[str], expected: str | None, panic: str | None,
          mode: str = "each") -> str:
    """The verdict of one run: timeout, refused, exit, diff or ok (the module docstring). `stdouts` is the hosts'
    stdout in host order (None where a host wrote none), `stderrs` every host's stderr."""
    if rc == 124:
        return "timeout"
    if rc == 2 and not any(stdouts):
        return "refused"
    if panic is None and expected is None:
        raise SystemExit("r1: nothing to judge: no expected text and no panic line")
    if panic is not None:
        # A program that must panic: non-zero status, and the panic line on some host's stderr. Its stdout is
        # judged only when it has an .expected file.
        if rc == 0 or panic not in [line for err in stderrs for line in err.split("\n")]:
            return "exit"
    elif rc != 0:
        return "exit"
    if expected is None:
        return "ok"
    if judged(stdouts, expected, mode):
        return "ok"
    show_diff(stdouts, expected, mode)
    return "diff"


def main(argv: list[str]) -> None:
    rc: int | None = None
    run: Path | None = None
    hosts = 0
    expected: str | None = None
    panic: str | None = None
    mode = "each"
    it = iter(argv)
    while a := next(it, None):
        if a == "--rc":
            rc = int(next(it))
        elif a == "--run":
            run = Path(next(it))
        elif a == "--hosts":
            hosts = int(next(it))
        elif a == "--expected":
            expected = Path(next(it)).read_text()
        elif a == "--panics":
            panic = Path(next(it)).read_text().rstrip("\n")
        elif a == "--mode":
            mode = next(it)
        else:
            raise SystemExit(f"r1: unknown option {a!r}")
    if rc is None or run is None or hosts < 1:
        raise SystemExit("r1: --rc, --run and --hosts are required, and hosts >= 1")
    stdouts = [(run / f"host{h}.out").read_text() if (run / f"host{h}.out").exists() else None for h in range(hosts)]
    stderrs = [p.read_text() for p in sorted(run.glob("host*.err"), key=lambda p: int(p.stem[4:]))]
    print(judge(rc, stdouts, stderrs, expected, panic, mode))


if __name__ == "__main__":
    main(sys.argv[1:])
