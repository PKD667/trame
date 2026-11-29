#!/usr/bin/env bash
# Kill matrix of a backend's mutants against the debug-dump verifier (docs/debug.md, Verify).
# For the unpatched tree and each src/backends/<b>/mutants/*.patch: build check/programs with
# --cfg debug_dump, run each program, record whether its output matches .expected and what
# check/debug/verify.py finds in its dump. Writes a TSV to stdout.
# Usage (inside `nix develop .#<b>`): check/debug/mutants.sh <backend> [mutant ...] > matrix.tsv
set -u
b=${1:?backend}; shift
root=$(cd "$(dirname "$0")/../.." && pwd)
work=$(mktemp -d /tmp/trame-dump-mutants.XXXXXX)
trap 'rm -rf "$work"' EXIT
mutants=("$@")
if [ ${#mutants[@]} -eq 0 ]; then
  mutants=(none)
  for p in "$root"/src/backends/"$b"/mutants/*.patch; do mutants+=("$(basename "$p" .patch)"); done
fi
progs=()
for f in "$root"/check/programs/*.rs; do progs+=("$(basename "$f" .rs)"); done
printf 'mutant\tprogram\texit\toutput\tverdict\tviolations\tsuspects\n'
for m in "${mutants[@]}"; do
  tree="$work/$m"
  rsync -a --exclude target --exclude result --exclude .git "$root/" "$tree/"
  if [ "$m" != none ]; then
    patch -s -p1 -d "$tree/src" < "$root/src/backends/$b/mutants/$m.patch" || { printf '%s\t-\t-\t-\tPATCH-FAILED\t\t\n' "$m"; continue; }
  fi
  tgt="$work/target-$m"
  if ! (cd "$tree" && CARGO_TARGET_DIR="$tgt" RUSTFLAGS="--cfg trame_checked --cfg debug_dump" \
        cargo build -q --release --no-default-features --features "$b" --examples 2>"$work/$m.build.log"); then
    printf '%s\t-\t-\t-\tBUILD-FAILED\t\t\n' "$m"; continue
  fi
  for p in "${progs[@]}"; do
    bin="$tgt/release/examples/$p"
    [ -x "$bin" ] || continue
    d="$work/dump-$m-$p"; mkdir -p "$d"
    out=$(TRAME_DUMP_DIR="$d" timeout 20 "$bin" 2>/dev/null); code=$?
    exp="$root/check/programs/$p.expected"
    if [ -f "$exp" ]; then
      if [ "$out" = "$(cat "$exp")" ]; then o=same; else o=differs; fi
    else o=-; fi
    if ls "$d"/*.dump >/dev/null 2>&1; then
      read -r verdict viol susp < <(python3 "$root/check/debug/verify.py" "$d" --json 2>/dev/null | python3 -c '
import json, sys
try:
    r = json.load(sys.stdin)
except ValueError:
    print("VERIFY-CRASHED - -"); sys.exit()
v = sorted({f["clause"] for f in r["violations"]}); s = sorted({f["clause"] for f in r["suspects"]})
print("VIOLATION" if v else "SUSPECT" if s else "VERIFIED", ",".join(v) or "-", ",".join(s) or "-")')
    else
      verdict=NO-DUMP; viol=-; susp=-
    fi
    printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\n' "$m" "$p" "$code" "$o" "$verdict" "$viol" "$susp"
    rm -rf "$d"
  done
  rm -rf "$tree" "$tgt"
done
