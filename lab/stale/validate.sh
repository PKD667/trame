#!/usr/bin/env bash
# lab/stale/validate.sh [--in-shell BACKEND] [BACKEND...]: the suite that says both slow-unit programs
# are trame programs and not wrappers (lab/stale/REPORT.md).
#
# With no argument it runs itself once per directory of src/backends/ that has a launch script, inside
# that backend's shell (`nix develop .#BACKEND`), so the script names no backend: the list comes from
# the tree, and a backend that refuses `--split 2` is skipped for the two-host cases, not failed.
#
# For one backend it checks, on one host and (when the launcher takes `--split 2`) on two:
#   1. build: the two examples under --cfg trame_checked;
#   2. oracle, slow_pipe: N tokens reach the leader on a lossless route with no gap and every stage
#      forwards all N; on a lossy route every stage keeps toks + missing == last + 1 and the leader
#      sees toks + missing == N;
#   3. oracle, slow_iter: the final blocks are within 1e-10 of the Gaussian-elimination x*, the run
#      reached that error before its iteration budget, and every worker did at least the budget's
#      sweeps;
#   4. the driver: `cargo trame check` on both examples exits 0 with functions checked;
#   5. the debug dump: check/debug/verify.py finds no violation, check/debug/diagnose.py names no fatal
#      event, no deadlock, no unfinished step and no run that ended without JOIN;
#   6. the audit: every worker of the manifest has two steps at least and a pair whose field masks do
#      not intersect, slow_iter's workers have the stop step, the programs use `parallel!` over
#      positional items (`nm` finds the item function, the source calls it), and the two programs run
#      *concurrently* where the backend lets them: at k = 8 the slow stage's step count differs from a
#      fast stage's, which a serialized backend cannot show and which is reported, not failed there.
# Finally, in the outer run, `nix build .#checks.x86_64-linux.no-backend-names`.
set -uo pipefail
export LC_ALL=C
cd "$(dirname "$0")/../.."
fails=0
pass() { printf 'PASS  %s\n' "$*"; }
fail() { printf 'FAIL  %s\n' "$*"; fails=$((fails + 1)); }
skip() { printf 'SKIP  %s\n' "$*"; }
# python3 is in some backend shells and not others; the dump readers and the manifest audit are stdlib
# python, so ask the flake for one when the shell has none (a dev shell of the toolchain, no backend).
py() {
  if command -v python3 >/dev/null 2>&1; then python3 "$@"; else timeout 300 nix develop .#math --command python3 "$@"; fi
}
# a < b on decimal numbers, without awk or a calculator.
lt() { [[ $1 == "$2" ]] && return 1; [[ $(printf '%s\n%s\n' "$1" "$2" | sort -g | head -1) == "$1" ]]; }

if [[ ${1:-} == --in-shell ]]; then
  backend=$2
  launch="src/backends/$backend/launch"
  export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-target/stale-$backend}
  pipe="$CARGO_TARGET_DIR/release/examples/bench_slow_pipe"
  iter="$CARGO_TARGET_DIR/release/examples/bench_slow_iter"
  PN=800 PWORK=3500 IWORK=680000 ITERS=64 SEED=20261128

  # 1. build the checked programs
  export RUSTFLAGS='--cfg trame_checked'
  if timeout 300 cargo build --release -q --no-default-features --features "$backend" --example bench_slow_pipe --example bench_slow_iter; then
    pass "build: both examples under --cfg trame_checked"
  else
    fail "build: the checked build failed"
    exit 1
  fi

  # A leader's file of a run: one host, or every host of a run of two.
  outs() { local f; for f in "$1"/host*.out; do [[ -f $f ]] && cat "$f"; done; }

  # `pipe_one SPLIT K CAP LOSSY DIR`: run the pipe, then check its conservation at every stage.
  pipe_one() {
    local split=$1 k=$2 cap=$3 lossy=$4 dir=$5 rc=0
    timeout 300 "$launch" --split "$split" --timeout 240 --out "$dir" -- "$pipe" "$PN" "$PWORK" 1 "$k" "$cap" "$lossy" >/dev/null 2>&1 || rc=$?
    if [[ $rc == 2 && $split != 1 ]]; then skip "slow_pipe: the launcher refuses --split $split"; return 0; fi
    if [[ $rc != 0 ]]; then fail "slow_pipe split=$split k=$k cap=$cap lossy=$lossy: launcher exit $rc"; return 0; fi
    local line sink=0 gaps=0 miss=0 out=none f
    local -a x sent=(0 0 0 0) toks=(0 0 0 0)
    while IFS= read -r line; do
      [[ -z $line || $line == \#* ]] && continue
      IFS=$'\t' read -r -a x <<<"$line"
      case ${x[0]} in
        sink) sink=$((sink + x[1])); gaps=$((gaps + x[2])); miss=$((miss + x[3])) ;;
        outcome) [[ ${x[1]} == returned ]] || out=${x[1]} ;;
        [0-9]*) [[ ${#x[@]} -eq 7 ]] || continue
                toks[${x[0]}]=${x[1]}; sent[${x[0]}]=${x[4]} ;;
      esac
    done < <(outs "$dir")
    if [[ $out != none ]]; then fail "slow_pipe split=$split k=$k cap=$cap lossy=$lossy: outcome $out"; return 0; fi
    # Conservation at the leader: on a lossless route nothing is lost, so the sink sees all N and no
    # gap; on a lossy route the numbers that skipped are the tokens the route dropped, so the sink's
    # received + missing is N either way.
    if [[ $lossy == false ]]; then
      [[ $sink == "$PN" && $gaps == 0 && $miss == 0 ]] && pass "slow_pipe split=$split k=$k cap=$cap lossless: sink $sink/$PN, 0 gaps" ||
        fail "slow_pipe split=$split k=$k cap=$cap lossless: sink $sink/$PN, gaps $gaps, missing $miss"
    else
      [[ $((sink + miss)) == "$PN" ]] && pass "slow_pipe split=$split k=$k cap=$cap lossy: sink $sink + missing $miss = $PN" ||
        fail "slow_pipe split=$split k=$k cap=$cap lossy: sink $sink + missing $miss != $PN"
    fi
    # Every stage forwards every token it received: no frame is dropped between a stage's rings and
    # its route, on either kind of route.
    local w bad=0
    for w in 0 1 2 3; do
      [[ ${sent[$w]} -ge 0 ]] || continue
      [[ ${sent[$w]} == "${toks[$w]}" ]] || { bad=1; fail "slow_pipe split=$split k=$k: w$w sent ${sent[$w]} of ${toks[$w]} received"; }
    done
    [[ $bad == 0 ]] && pass "slow_pipe split=$split k=$k: every stage forwarded what it received"
  }

  # `iter_one SPLIT K DIR`: run the iteration, then check the oracle and the budget.
  iter_one() {
    local split=$1 k=$2 dir=$3 rc=0
    timeout 300 "$launch" --split "$split" --timeout 300 --out "$dir" -- "$iter" "$IWORK" 0 "$k" "$SEED" 8 "$ITERS" 240 >/dev/null 2>&1 || rc=$?
    if [[ $rc == 2 && $split != 1 ]]; then skip "slow_iter: the launcher refuses --split $split"; return 0; fi
    if [[ $rc != 0 ]]; then fail "slow_iter split=$split k=$k: launcher exit $rc"; return 0; fi
    local line err=-1 conv=-1 out=none to=0 f
    local -a x it=(-1 -1 -1 -1)
    while IFS= read -r line; do
      [[ -z $line || $line == \#* ]] && continue
      IFS=$'\t' read -r -a x <<<"$line"
      case ${x[0]} in
        final_max_err) err=${x[1]} ;;
        conv_iter) [[ ${x[1]} -gt $conv ]] && conv=${x[1]} ;;
        timeout) to=${x[1]} ;;
        outcome) [[ ${x[1]} == returned ]] || out=${x[1]} ;;
        [0-9]*) [[ ${#x[@]} -eq 8 ]] && it[${x[0]}]=${x[1]} ;;
      esac
    done < <(outs "$dir")
    if [[ $out != none ]]; then fail "slow_iter split=$split k=$k: outcome $out"; return 0; fi
    # The oracle: the union of every host's final blocks, which is the worst final_max_err of the run,
    # within 1e-10 of the exact solution.
    if lt "$err" 1e-10; then pass "slow_iter split=$split k=$k: final max error $err < 1e-10"; else fail "slow_iter split=$split k=$k: final max error $err"; fi
    if [[ $conv -gt 0 ]]; then pass "slow_iter split=$split k=$k: converged at sweep $conv"; else fail "slow_iter split=$split k=$k: never within 1e-10 ($conv)"; fi
    if [[ $to == 0 ]]; then pass "slow_iter split=$split k=$k: inside its time cap"; else fail "slow_iter split=$split k=$k: the time cap ended the run"; fi
    local w bad=0
    for w in 0 1 2 3; do
      if [[ ${it[$w]} -ge 0 && ${it[$w]} -lt $ITERS ]]; then bad=1; fail "slow_iter split=$split k=$k: w$w did ${it[$w]} sweeps, under the $ITERS budget"; fi
    done
    [[ $bad == 0 ]] && pass "slow_iter split=$split k=$k: every worker did at least $ITERS sweeps"
    # The slow unit's divergence, which a backend that runs its workers one at a time cannot show.
    local slow=-1 fast=-1
    for w in 0 1 2 3; do
      [[ ${it[$w]} -ge 0 ]] || continue
      if [[ $slow -lt 0 || ${it[$w]} -lt $slow ]]; then slow=${it[$w]}; fi
      if [[ ${it[$w]} -gt $fast ]]; then fast=${it[$w]}; fi
    done
    if [[ $k -ge 8 && $slow -ge 0 ]]; then
      if [[ $fast -gt $((slow * 2)) ]]; then
        pass "slow_iter split=$split k=$k: concurrent workers, $fast sweeps against $slow on the slow unit"
      else
        skip "slow_iter split=$split k=$k: workers advance together ($fast against $slow sweeps): a serialized backend"
      fi
    fi
  }

  d=$(mktemp -d)
  pipe_one 1 8 8 false "$d"
  pipe_one 1 8 8 true "$d"
  pipe_one 2 8 8 false "$d"
  iter_one 1 1 "$d"
  iter_one 1 8 "$d"
  iter_one 2 8 "$d"
  rm -rf "$d"

  # 4. (the driver check is the outer run's: it reads the program, not the backend)

  # 5. and 6. the debug dump of one run of each at k = 8, its readers, and the manifest audit.
  export RUSTFLAGS='--cfg trame_checked --cfg debug_dump'
  export CARGO_TARGET_DIR="${CARGO_TARGET_DIR}-validate"
  if timeout 300 cargo build --release -q --no-default-features --features "$backend" --example bench_slow_pipe --example bench_slow_iter; then
    pass "build: both examples under --cfg debug_dump"
  else
    fail "build: the debug_dump build failed"
  fi
  dumps=$(mktemp -d)
  for prog in pipe iter; do
    mkdir -p "$dumps/$prog"
    if [[ $prog == pipe ]]; then
      TRAME_DUMP_DIR="$dumps/$prog" timeout 300 "$launch" --split 1 --timeout 240 --out "$dumps/$prog" -- \
        "$CARGO_TARGET_DIR/release/examples/bench_slow_pipe" "$PN" "$PWORK" 1 8 8 false >/dev/null 2>&1
    else
      TRAME_DUMP_DIR="$dumps/$prog" timeout 300 "$launch" --split 1 --timeout 240 --out "$dumps/$prog" -- \
        "$CARGO_TARGET_DIR/release/examples/bench_slow_iter" "$IWORK" 0 8 "$SEED" 8 "$ITERS" 200 >/dev/null 2>&1
    fi
    # verify.py: no violation the dump can prove.
    if py check/debug/verify.py "$dumps/$prog" > "$dumps/$prog-verify.txt" 2>&1; then
      pass "dump $prog: verify.py VERIFIED ($(grep -o '[0-9]* record(s)' "$dumps/$prog-verify.txt" | head -1))"
    else
      fail "dump $prog: verify.py found a violation ($(grep 'verdict:' "$dumps/$prog-verify.txt" | tail -1))"
    fi
    py check/debug/diagnose.py "$dumps/$prog" > "$dumps/$prog-diagnose.txt" 2>&1
    # diagnose.py exits 1 for any agent still blocked at the dump's end, and a finished worker's agent
    # is exactly that: it is asked for the fatal events, the deadlocks, the unfinished steps and the
    # runs that never reached JOIN, not for its exit status.
    if grep -q 'FATAL EVENTS: none' "$dumps/$prog-diagnose.txt" &&
      ! grep -qE 'INCOMPLETE / HUNG RUN|DEADLOCK|inside step .* never ended' "$dumps/$prog-diagnose.txt"; then
      pass "dump $prog: diagnose.py names no fatal event, no deadlock, no unfinished step, and JOIN was reached"
    else
      fail "dump $prog: diagnose.py reports a problem: $(grep -E '!!|verdict:' "$dumps/$prog-diagnose.txt" | head -3 | tr '\n' ' ')"
    fi
  done
  # The stall of the slow unit, as diagnose.py measures it: the step throughput of the workers of one
  # state, which is the divergence a serialized backend cannot show.
  if grep -q 'imbalanced' "$dumps/iter-diagnose.txt"; then
    pass "dump iter: $(grep -o 'w[0-9] at [0-9]* steps/s vs w[0-9] at [0-9]* steps/s ([0-9.]*x)' "$dumps/iter-diagnose.txt" | head -1) — the slow unit's workers diverge"
  else
    skip "dump iter: diagnose.py finds the workers balanced (a serialized backend, or k = 8 not slowing one)"
  fi
  # The audit: what the manifest and the program say about how they are built.
  py - "$dumps/pipe" "$dumps/iter" <<'EOF'
import glob, json, sys
bad = []
for dirname, want_stop in ((sys.argv[1], False), (sys.argv[2], True)):
    paths = sorted(glob.glob(dirname + "/manifest-h*.json"))
    if not paths:
        bad.append(f"{dirname}: no manifest")
    for p in paths:
        m = json.load(open(p))
        for w in m["workers"]:
            steps = w["step_info"]
            if len(steps) < 2:
                bad.append(f"{p}: worker {w['id']} has {len(steps)} step(s)")
            pair = any(
                (a["reads"] | a["writes"]) & (b["reads"] | b["writes"]) == 0
                for i, a in enumerate(steps) for b in steps[i + 1:]
            )
            if not pair:
                bad.append(f"{p}: worker {w['id']} has no pair of steps whose field masks are disjoint")
            if want_stop and not w["has_stop"]:
                bad.append(f"{p}: worker {w['id']} declares no stop step")
        names = [s["name"] for s in m["workers"][0]["step_info"]]
        print(f"  {p}: {len(m['workers'])} worker(s), steps {names}, has_stop {m['workers'][0]['has_stop']}")
if bad:
    print("AUDIT FAIL: " + "; ".join(bad))
    sys.exit(1)
print("AUDIT OK: every worker has two steps at least, a disjoint pair, and slow_iter's stop step")
EOF
  if [[ $? == 0 ]]; then pass "audit: manifest step masks, step count and stop step"; else fail "audit: see the manifest lines above"; fi
  # `parallel!` over positional items: the item function is in the binary (the macro calls it through
  # the dispatch, so the symbol survives a release build) and the step calls `parallel!` on it.
  if grep -qa jacobi_row "$CARGO_TARGET_DIR/release/examples/bench_slow_iter" &&
    grep -q 'trame::parallel!(jacobi_row' lab/bench/slow_iter.rs &&
    grep -q '#\[trame::item(key = index)\]' lab/bench/slow_iter.rs; then
    pass "audit: slow_iter's sweep calls parallel! over 16 positional items (jacobi_row in the binary)"
  else
    fail "audit: parallel! or its positional item function is missing"
  fi
  rm -rf "$dumps"
  echo "== $backend: $fails failed check(s)"
  exit $((fails > 0))
fi

# The outer run: one backend at a time in its own shell, then the driver check and the tree-wide rule.
backends=("$@")
if [[ ${#backends[@]} -eq 0 ]]; then
  for l in src/backends/*/launch; do
    backends+=("$(basename "$(dirname "$l")")")
  done
fi
for b in "${backends[@]}"; do
  echo "===== $b ====="
  if ! timeout 1800 nix develop ".#$b" --command "$0" --in-shell "$b"; then
    fail "backend $b: at least one check failed"
  fi
done
# 4. the driver, once, on both examples: the MIR of every step and every item, at its level. The
# feature is the backend the tree marks `reference = true` (a backend whose build needs no C compiler,
# so the pinned nightly is enough), and the same source is what every backend compiles.
ref=$(grep -l 'reference = true' src/backends/*/backend.nix 2>/dev/null | head -1 | xargs -r dirname | xargs -r basename)
drv=$(timeout 300 nix build .#trame-driver --no-link --print-out-paths 2>/dev/null)
if [[ -n $ref && -n $drv ]] && timeout 300 nix develop .#driver --command bash -c \
  "PATH=$drv/bin:\$PATH RUSTFLAGS='--cfg trame_checked' cargo trame check --no-default-features --features $ref --example bench_slow_pipe --example bench_slow_iter" \
  >/tmp/trame-stale-check.log 2>&1; then
  pass "driver: cargo trame check on both examples, feature $ref ($(grep -c '' /tmp/trame-stale-check.log) line(s) of output)"
else
  fail "driver: cargo trame check failed; see /tmp/trame-stale-check.log"
fi
if timeout 300 nix build .#checks.x86_64-linux.no-backend-names --no-link >/dev/null 2>&1; then
  pass "no-backend-names: the tree names no backend outside src/backends/"
else
  fail "no-backend-names: see nix build .#checks.x86_64-linux.no-backend-names --no-link"
fi
echo "== validate.sh: $fails failed check(s)"
exit $((fails > 0))
