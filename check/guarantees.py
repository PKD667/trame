#!/usr/bin/env python3
"""The guarantee rows: what each backend checks of CONTRACT.md, and what it does not.

The rows are `src/backends/<backend>/guarantees.tsv`, one file per backend (clause, checked by, where, not
checked), written by hand and kept honest by this script. The check `guarantees` (nix/validate.nix) fails when:

  - a clause of CONTRACT.md has no row for a backend, or a row names a clause that is not in CONTRACT.md;
  - a cited path (`where`) does not exist in the tree the check reads;
  - a row's methods or lacks are empty (a clause with nothing lacking is a claim nobody audited);
The report a reader sees is built by the CI from these rows and the locked runs (`check/report.py`); nothing
generated is committed.

A row is prose. The check cannot tell an honest "not checked" from a dishonest one; it keeps the inventory
from rotting, and drift between the tree and the words.

The `checked by` cell is a `, `-separated list over a closed vocabulary: `check/vocabulary.tsv` holds the
canonical method tokens, and a token outside it is refused, as is an empty cell or an empty token. The
certificate (`check/certify.py`) reads the same vocabulary and the same cells, so no row can mean one thing
to the check and another to the certificate.

Usage:
  check/guarantees.py check --root DIR   verify; exit 1 and print why on any failure
"""

import argparse
import os
import re
import sys

CLAUSE = re.compile(r"^\*\*([A-Z]\d+) ([^*]+)\.\*\*")
MARK_START = "<!-- guarantees:start -->"
MARK_END = "<!-- guarantees:end -->"
COLS = ("clause", "checked_by", "where", "not_checked")
VOCAB = "check/vocabulary.tsv"  # read from the tree --root points at, so the check and the tree agree
SKIP = "skip.txt"  # in the backend's directory: one program name, then a space and the reason


def vocabulary(root):
    """The closed vocabularies of check/vocabulary.tsv: {clause, method, status: [tokens in file order]}.
    A line outside the three sections is an error: the file is the one source both checks read."""
    path = os.path.join(root, VOCAB)
    if not os.path.isfile(path):
        raise SystemExit(f"{VOCAB} is missing from the tree: the vocabulary is the certificate's source")
    out = {"clause": [], "method": [], "status": []}
    for i, line in enumerate(open(path), 1):
        line = line.rstrip("\n")
        if not line.strip() or line.startswith("#"):
            continue
        cols = line.split("\t")
        if len(cols) != 2 or cols[0] not in out or not cols[1].strip():
            raise SystemExit(f"{VOCAB}:{i}: want '<section><TAB><token>' with section in {sorted(out)}")
        out[cols[0]].append(cols[1].strip())
    return out


def canonical_methods(cell, errors, where):
    """The method tokens of one `checked by` cell: a `, `-separated list of canonical tokens of the
    vocabulary; an empty cell, an empty token or a token outside the vocabulary is refused."""
    out = []
    if not cell.strip():
        errors.append(f"{where}: `checked by` is empty")
        return out
    for token in (t.strip() for t in cell.split(",")):
        if not token:
            errors.append(f"{where}: `checked by` has an empty token")
        elif token not in VOCAB_CACHE["method"]:
            errors.append(f"{where}: '{token}' is not a canonical method token of {VOCAB}")
        elif token not in out:
            out.append(token)
    return out

VOCAB_CACHE = {"method": []}  # set by main once; canonical_methods reads it


def clauses(root):
    """The clauses of CONTRACT.md, in its order: id and title."""
    out = []
    with open(os.path.join(root, "CONTRACT.md")) as f:
        for line in f:
            m = CLAUSE.match(line)
            if m:
                out.append((m.group(1), m.group(2).rstrip()))
    return out


def backend_dir(root):
    return os.path.join(root, "src", "backends")


def backends(root):
    """Every backend that the flake sees (a directory with backend.nix); each must carry guarantees.tsv."""
    bd = backend_dir(root)
    names = sorted(n for n in os.listdir(bd) if os.path.isfile(os.path.join(bd, n, "backend.nix")))
    missing = [n for n in names if not os.path.isfile(os.path.join(bd, n, "guarantees.tsv"))]
    return names, missing


def rows(root, name, errors):
    """The rows of one backend's tsv, each CLAUSE-id, checked_by, where, not_checked."""
    path = os.path.join(backend_dir(root), name, "guarantees.tsv")
    out = []
    with open(path) as f:
        for i, line in enumerate(f, 1):
            line = line.rstrip("\n")
            if not line.strip():
                continue
            cols = line.split("\t")
            if len(cols) != len(COLS):
                errors.append(f"{name}/guarantees.tsv:{i}: {len(cols)} columns, want {len(COLS)} (tab-separated)")
                continue
            out.append(dict(zip(COLS, cols)))
    return out


def check_paths(root, name, row, errors):
    where = row["where"].split()
    if not where:
        errors.append(f"{name} {row['clause']}: no path cited in `where`")
    for p in where:
        if not os.path.lexists(os.path.join(root, p)):
            errors.append(f"{name} {row['clause']}: cited path not in the tree: {p}")


def skips(root, name, errors):
    """The programs a backend does not run (src/backends/<name>/skip.txt): {program: reason}. A name that
    is not check/programs/<name>.rs, or a line without a reason, is an error: the file subtracts from the
    programs the `programs` method claims, so both sides must name real programs and say why."""
    path = os.path.join(backend_dir(root), name, SKIP)
    if not os.path.isfile(path):
        return {}
    out = {}
    for i, line in enumerate(open(path), 1):
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        parts = line.split(None, 1)
        prog, reason = parts[0], (parts[1].strip() if len(parts) > 1 else "")
        if not reason:
            errors.append(f"{name}/{SKIP}:{i}: {prog} names no reason: the reason is for the reader")
        if not os.path.isfile(os.path.join(root, "check", "programs", prog + ".rs")):
            errors.append(f"{name}/{SKIP}:{i}: {prog} is not check/programs/{prog}.rs")
        out[prog] = reason
    return out


def check_skips(name, skip, methods, row, errors):
    """A row that claims `programs` must cite a program the backend runs. If every `check/programs/<name>.rs`
    its `where` cites is skipped in skip.txt, the claim rests on programs that never run: an error."""
    if "programs" not in methods:
        return
    cited = [p for p in row["where"].split() if re.fullmatch(r"check/programs/[^/]+\.rs", p)]
    skipped = [p for p in cited if os.path.basename(p)[: -3] in skip]
    if cited and len(skipped) == len(cited):
        errors.append(
            f"{name} {row['clause']}: `programs` claimed but every program it cites is skipped in "
            f"{name}/{SKIP}: {', '.join(os.path.basename(p)[: -3] for p in skipped)}"
        )


def check_rows(root, name, rows_, clause_ids, errors):
    ids = [r["clause"] for r in rows_]
    for cid in set(clause_ids) - set(ids):
        errors.append(f"{name}: no row for {cid}")
    for cid in sorted(set(ids) - set(clause_ids)):
        errors.append(f"{name}: row for {cid}, which CONTRACT.md does not state")
    for r in rows_:
        if not r["checked_by"].strip():
            errors.append(f"{name} {r['clause']}: `checked by` is empty")
        if not r["not_checked"].strip():
            errors.append(f"{name} {r['clause']}: `not checked` is empty: nothing lacking is a claim nobody audited")
        check_paths(root, name, r, errors)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--root", default=".", help="the tree the rows cite paths in")
    args = ap.parse_args()
    errors = []
    vocab = vocabulary(args.root)
    VOCAB_CACHE["method"] = vocab["method"]
    # The clause section is extracted from CONTRACT.md and never retyped: it must be exactly its clauses.
    contract_ids = [c for c, _ in clauses(args.root)]
    if list(vocab["clause"]) != contract_ids:
        errors.append(
            f"{VOCAB}: the clause section is not CONTRACT.md's clause list; regenerate it from the file"
        )
    names, missing = backends(args.root)
    for name in missing:
        errors.append(f"{name}: src/backends/{name}/guarantees.tsv is missing: a backend carries its own rows")
    clause_ids = [c for c, _ in clauses(args.root)]
    if not clause_ids:
        errors.append("CONTRACT.md states no clause: the extractor found nothing")
    data = {}
    # A backend with no tsv is an error already; its rows cannot be read.
    pdir = os.path.join(args.root, "check", "programs")
    all_programs = {f[:-3] for f in os.listdir(pdir) if f.endswith(".rs")} if os.path.isdir(pdir) else set()
    for name in [n for n in names if n not in missing]:
        data[name] = rows(args.root, name, errors)
        skip = skips(args.root, name, errors)
        check_rows(args.root, name, data[name], clause_ids, errors)
        row_methods = [canonical_methods(r["checked_by"], errors, f"{name} {r['clause']}") for r in data[name]]
        for r, methods in zip(data[name], row_methods):
            check_skips(name, skip, methods, r, errors)
        # A row may also claim `programs` on the bare directory, `check/programs`: then the programs it
        # means are all of them, so a backend that skips every one claims a method that runs nothing.
        if all_programs and skip.keys() >= all_programs and any("programs" in m for m in row_methods):
            errors.append(
                f"{name}: {SKIP} skips every program of check/programs, and a row claims `programs`: "
                "the method would run nothing"
            )

    for e in errors:
        print(e)
    if errors:
        sys.exit(1)
    print(
        f"ok: {len(clause_ids)} clauses x {len(names)} backends; rows, paths, vocabulary and "
        "skip.txt cross-checks verified"
    )


if __name__ == "__main__":
    main()
