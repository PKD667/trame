#!/usr/bin/env bash
# lab/stale/run.sh BACKEND [LABEL] [full|--pipe|--iter|--contrast|--dumps]: the slow-unit sweep (lab/stale/REPORT.md). BACKEND is
# a directory of src/backends/ with a launch script, and the sweep needs that backend's own shell on
# PATH (`nix develop .#BACKEND`), so the script names none: with no first argument it takes what the
# shell exports (TRAME_BACKEND). LABEL is what the data rows carry for this backend; the tree names no
# backend outside src/backends/, and REPORT.md records how a label is resolved to a directory.
#
# Full sweep (the default), one host:
#   slow_pipe: k in {1, 2, 4, 8, 16} x cap in {1, 8, 64} x lossy in {false, true}, slow = 1,
#   slow_iter: k in {1, 2, 4, 8, 16}, slow = 0,
# 3 repetitions per point, the run order shuffled with a logged seed. Then one run of each program at
# k = 8 built with --cfg debug_dump, and check/debug/{fsm,stats,verify,diagnose}.py over it.
#
# --pipe and --iter: the same plan for one program only, and no dump run; a launch costs this backend
# a fixed ~2.3 s whatever the run costs, so the whole plan in one call is more than one command's
# timeout allows, and this is how it is run.
# --contrast: the small sweep of a second backend (k in {1, 8}, cap 8, lossless routes, 3 repetitions),
# appended to the same two files, so one file holds both backends under their labels.
# --dumps: only the dump run and its readers.
#
# It writes lab/stale/data/{slow_pipe,slow_iter}.tsv, one row per configuration and repetition, behind
# comment lines: the command, git describe, rustc version, CPU, the calibration and the seed. Both
# programs print at the leader only, and a launcher writes a host's stdout to DIR/host<h>.out, so a row
# is read from those files (for a run of several hosts, all of them; the oracle takes the worst).
set -euo pipefail
cd "$(dirname "$0")/../.."
backend=${1:-${TRAME_BACKEND:-}}
label=${2:-backend}
mode=${3:-full}
[[ -n $backend ]] || {
  echo "usage: lab/stale/run.sh BACKEND [LABEL] [--contrast]   (or run it inside nix develop .#BACKEND)" >&2
  exit 2
}
launch="src/backends/$backend/launch"
[[ -x $launch ]] || { echo "run.sh: no launcher at $launch" >&2; exit 2; }
case $mode in
  full | --contrast | --dumps | --pipe | --iter) ;;
  *) echo "run.sh: unknown mode $mode" >&2; exit 2 ;;
esac
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-target/stale-$(printf %s "$backend" | md5sum | cut -c1-8)}
out=lab/stale/data
dumps=lab/stale/dumps
mkdir -p "$out" "$dumps"

# The calibration, fixed once and written into both files. One spin iteration costs about 20 ns here,
# so the pipe's slow stage costs N * WORK * k * 20 ns per token (k = 1: ~0.08 s, k = 16: ~0.95 s) and
# a slow_iter run costs about ITERS * WORK * 3 ns (k = 1: ~0.15 s, k = 16: ~2.5 s).
PN=800
PWORK=3500
IWORK=680000
ITERS=64
SEED=${SEED:-20261128}
# Three repetitions, not five: a launch of this sweep costs a fixed ~2.3 s on the multi-process backend
# (0.5 s of it the launcher's rank probe) whatever the run costs, so 150 launches is six minutes of
# nothing. Three repetitions keep the sweep near four minutes; REPORT.md quotes medians and spreads.
REPS=3
REPS_CONTRAST=3

export RUSTFLAGS='--cfg trame_checked'
timeout 300 cargo build --release -q --no-default-features --features "$backend" --example bench_slow_pipe --example bench_slow_iter
pipe="$CARGO_TARGET_DIR/release/examples/bench_slow_pipe"
iter="$CARGO_TARGET_DIR/release/examples/bench_slow_iter"

stamp() { date -u +%Y-%m-%dT%H:%M:%SZ; }
header() {
  printf '# command: lab/stale/run.sh BACKEND %s %s, run at %s\n' "$label" "$mode" "$(stamp)"
  printf '# git: %s\n' "$(git describe --always --dirty 2>/dev/null || echo unknown)"
  printf '# rustc: %s\n' "$(rustc --version)"
  printf '# cpu: %s\n' "$(grep -m1 'model name' /proc/cpuinfo | cut -d: -f2 | sed 's/^ //')"
  printf '# cores: %s\n' "$(nproc)"
  printf '# loadavg: %s\n' "$(cut -d' ' -f1-3 /proc/loadavg)"
  printf '# label: %s (REPORT.md resolves it to a directory of src/backends/)\n' "$label"
  printf '# seed: %s\n' "$SEED"
  printf '# calibration: pipe N=%s WORK=%s slow=1; iter WORK=%s ITERS=%s slow=0; reps=%s\n' \
    "$PN" "$PWORK" "$IWORK" "$ITERS" "$([[ $mode == full ]] && echo "$REPS" || echo "$REPS_CONTRAST")"
}
cols() {
  case $1 in
    *slow_pipe.tsv)
      printf '# columns: label k cap lossy rep n slow sink gaps missing wall_s throughput sent0..3 spins0..3 fulls0..3 outcome\n'
      printf 'label\tk\tcap\tlossy\trep\tn\tslow\tsink\tgaps\tmissing\twall_s\tthroughput\tsent0\tsent1\tsent2\tsent3\tspins0\tspins1\tspins2\tspins3\tfulls0\tfulls1\tfulls2\tfulls3\toutcome\n'
      ;;
    *slow_iter.tsv)
      printf '# columns: label k rep work iters conv_iter conv_s wall_s final_max_err timeout outcome, then per worker 0..3: iters n mean p50 p99 max\n'
      printf 'label\tk\trep\twork\titers\tconv_iter\tconv_s\twall_s\tfinal_max_err\ttimeout\toutcome\titers0\titers1\titers2\titers3\tn0\tn1\tn2\tn3\tmean0\tmean1\tmean2\tmean3\tp500\tp501\tp502\tp503\tp990\tp991\tp992\tp993\tmax0\tmax1\tmax2\tmax3\n'
      ;;
  esac
}
case $mode in
  full) : > "$out/slow_pipe.tsv"; : > "$out/slow_iter.tsv" ;;
  --pipe) [[ -s $out/slow_pipe.tsv ]] || : > "$out/slow_pipe.tsv" ;;
  --iter) [[ -s $out/slow_iter.tsv ]] || : > "$out/slow_iter.tsv" ;;
esac
for f in "$out/slow_pipe.tsv" "$out/slow_iter.tsv"; do
  if [[ ! -s $f ]]; then
    header >> "$f"
    cols "$f" >> "$f"
  fi
done

# One line from the standard output of a run: `pipe_row K CAP LOSSY REP DIR` and `iter_row K REP DIR`,
# read from the leader files of every host of the run.
pipe_row() {
  local k=$1 cap=$2 l=$3 rep=$4 dir=$5
  local sink=0 gaps=0 miss=0 wall=-1 thr=-1 out=none f line
  local -a x
  local sent=(-1 -1 -1 -1) spins=(-1 -1 -1 -1) fulls=(-1 -1 -1 -1)
  for f in "$dir"/host*.out; do
    [[ -f $f ]] || continue
    while IFS= read -r line; do
      if [[ -z $line || $line == \#* ]]; then continue; fi
      IFS=$'\t' read -r -a x <<<"$line"
      case ${x[0]} in
        sink) sink=$((sink + ${x[1]})); gaps=$((gaps + ${x[2]})); miss=$((miss + ${x[3]})) ;;
        wall_s) wall=${x[1]} ;;
        throughput_tok_s) thr=${x[1]} ;;
        outcome) [[ ${x[1]} == returned ]] || out=${x[1]} ;;
        [0-9]*) [[ ${#x[@]} -eq 7 ]] || continue
                sent[${x[0]}]=${x[4]}; spins[${x[0]}]=${x[5]}; fulls[${x[0]}]=${x[6]} ;;
      esac
    done < "$f"
  done
  if [[ $wall == -1 ]]; then
    printf '%s\t%s\t%s\t%s\t%s\t%s\t1\t-1\t-1\t-1\t-1\t-1' "$label" "$k" "$cap" "$l" "$rep" "$PN"
    printf '\t-1\t-1\t-1\t-1\t-1\t-1\t-1\t-1\t-1\t-1\t-1\t-1\t-1'
    printf '\t%s\n' "$out"
    return
  fi
  printf '%s\t%s\t%s\t%s\t%s\t%s\t1\t%s\t%s\t%s\t%s\t%s' "$label" "$k" "$cap" "$l" "$rep" "$PN" "$sink" "$gaps" "$miss" "$wall" "$thr"
  printf '\t%s' "${sent[@]}" "${spins[@]}" "${fulls[@]}"
  printf '\t%s\n' "$out"
}
iter_row() {
  local k=$1 rep=$2 dir=$3
  local ci=-1 cs=-1 wall=-1 err=-1 to=0 anyfail=0 out=none f line c
  local -a x
  local it=(-1 -1 -1 -1) n=(-1 -1 -1 -1) mean=(-1 -1 -1 -1) p50=(-1 -1 -1 -1) p99=(-1 -1 -1 -1) mx=(-1 -1 -1 -1)
  for f in "$dir"/host*.out; do
    [[ -f $f ]] || continue
    while IFS= read -r line; do
      if [[ -z $line || $line == \#* ]]; then continue; fi
      IFS=$'\t' read -r -a x <<<"$line"
      case ${x[0]} in
        converged) [[ ${x[1]} == 1 ]] || anyfail=1 ;;
        conv_iter) c=${x[1]}; if [[ $c == -1 ]]; then anyfail=1; elif [[ $ci == -1 || $c -gt $ci ]]; then ci=$c; fi ;;
        conv_s) cs=${x[1]} ;;
        wall_s) wall=${x[1]} ;;
        final_max_err) err=${x[1]} ;;
        timeout) to=${x[1]} ;;
        outcome) [[ ${x[1]} == returned ]] || out=${x[1]} ;;
        [0-9]*) [[ ${#x[@]} -eq 8 ]] || continue
                it[${x[0]}]=${x[1]}; n[${x[0]}]=${x[2]}; mean[${x[0]}]=${x[4]}
                p50[${x[0]}]=${x[5]}; p99[${x[0]}]=${x[6]}; mx[${x[0]}]=${x[7]} ;;
      esac
    done < "$f"
  done
  if [[ $anyfail == 1 ]]; then ci=-1; fi
  # The sweep count the budget stopped at: the fewest sweeps any worker did.
  local iters=-1 v
  for v in "${it[@]}"; do
    if [[ $v -ge 0 && ($iters -lt 0 || v -lt iters) ]]; then iters=$v; fi
  done
  printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s' "$label" "$k" "$rep" "$IWORK" "$iters" "$ci" "$cs" "$wall" "$err" "$to" "$out"
  printf '\t%s' "${it[@]}" "${n[@]}" "${mean[@]}" "${p50[@]}" "${p99[@]}" "${mx[@]}"
  printf '\n'
}

# The plan, then the order shuffled with the logged seed: the md5 of the seed and the point is the
# sort key, so the order is as reproducible as a seeded generator's and needs nothing but coreutils.
pipe_plan() {
  for k in 1 2 4 8 16; do
    for cap in 1 8 64; do
      for l in false true; do
        for rep in $(seq 1 "$REPS"); do plan+=("pipe $k $cap $l $rep"); done
      done
    done
  done
}
iter_plan() {
  for k in 1 2 4 8 16; do
    for rep in $(seq 1 "$REPS"); do plan+=("iter $k - - $rep"); done
  done
}
plan=()
if [[ $mode == --dumps ]]; then
  :
elif [[ $mode == full ]]; then
  pipe_plan
  iter_plan
elif [[ $mode == --pipe ]]; then
  pipe_plan
elif [[ $mode == --iter ]]; then
  iter_plan
else
  for k in 1 8; do
    for rep in $(seq 1 "$REPS_CONTRAST"); do plan+=("pipe $k 8 false $rep"); done
  done
  for k in 1 8; do
    for rep in $(seq 1 "$REPS_CONTRAST"); do plan+=("iter $k - - $rep"); done
  done
fi
mapfile -t order < <(for p in "${plan[@]}"; do
  printf '%s\t%s\n' "$(printf '%s %s' "$SEED" "$p" | md5sum | cut -c1-16)" "$p"
done | sort | cut -f2-)

# A point the file already holds is not run again (see the header: the sweep is resumable).
have() { [[ -f $1 ]] && grep -qF -- "$2" "$1"; }
i=0
for p in "${order[@]}"; do
  i=$((i + 1))
  read -r prog k cap l rep <<<"$p"
  case $mode in
    --pipe) have "$out/slow_pipe.tsv" "$(printf '%s\t%s\t%s\t%s\t%s\t' "$label" "$k" "$cap" "$l" "$rep")" && { echo "[$i/${#plan[@]}] $label $prog k=$k cap=$cap lossy=$l rep=$rep (have)" >&2; continue; } ;;
    --iter) have "$out/slow_iter.tsv" "$(printf '%s\t%s\t%s\t' "$label" "$k" "$rep")" && { echo "[$i/${#plan[@]}] $label $prog k=$k rep=$rep (have)" >&2; continue; } ;;
  esac
  d=$(mktemp -d)
  echo "[$i/${#plan[@]}] $label $prog k=$k cap=$cap lossy=$l rep=$rep" >&2
  case $prog in
    pipe)
      timeout 300 "$launch" --split 1 --timeout 240 --out "$d" -- "$pipe" "$PN" "$PWORK" 1 "$k" "$cap" "$l" >/dev/null 2>&1 ||
        echo "run.sh: pipe k=$k cap=$cap lossy=$l rep=$rep: launcher exit $?" >&2
      pipe_row "$k" "$cap" "$l" "$rep" "$d" >> "$out/slow_pipe.tsv"
      ;;
    iter)
      timeout 300 "$launch" --split 1 --timeout 300 --out "$d" -- "$iter" "$IWORK" 0 "$k" "$SEED" 8 "$ITERS" 200 >/dev/null 2>&1 ||
        echo "run.sh: iter k=$k rep=$rep: launcher exit $?" >&2
      iter_row "$k" "$rep" "$d" >> "$out/slow_iter.tsv"
      ;;
  esac
  rm -rf "$d"
done

# One run of each program at k = 8 with the debug dump on, and the dump's readers (full sweep only).
if [[ $mode == full || $mode == --dumps ]]; then
  export RUSTFLAGS='--cfg trame_checked --cfg debug_dump'
  export CARGO_TARGET_DIR="${CARGO_TARGET_DIR}-dump"
  timeout 300 cargo build --release -q --no-default-features --features "$backend" --example bench_slow_pipe --example bench_slow_iter
  rm -rf "$dumps/pipe-k8" "$dumps/iter-k8"
  mkdir -p "$dumps/pipe-k8" "$dumps/iter-k8"
  TRAME_DUMP_DIR="$PWD/$dumps/pipe-k8" timeout 300 "$launch" --split 1 --timeout 240 --out "$dumps/pipe-k8" -- \
    "$CARGO_TARGET_DIR/release/examples/bench_slow_pipe" "$PN" "$PWORK" 1 8 8 false >/dev/null 2>&1 || true
  TRAME_DUMP_DIR="$PWD/$dumps/iter-k8" timeout 300 "$launch" --split 1 --timeout 240 --out "$dumps/iter-k8" -- \
    "$CARGO_TARGET_DIR/release/examples/bench_slow_iter" "$IWORK" 0 8 "$SEED" 8 "$ITERS" 200 >/dev/null 2>&1 || true
  for prog in pipe iter; do
    python3 check/debug/fsm.py "$dumps/$prog-k8" > "$dumps/$prog-k8-fsm.txt" 2>&1 || true
    python3 check/debug/stats.py "$dumps/$prog-k8" > "$dumps/$prog-k8-stats.txt" 2>&1 || true
    python3 check/debug/verify.py "$dumps/$prog-k8" > "$dumps/$prog-k8-verify.txt" 2>&1 || true
    python3 check/debug/diagnose.py "$dumps/$prog-k8" > "$dumps/$prog-k8-diagnose.txt" 2>&1 || true
  done
fi
echo "done: $out/slow_pipe.tsv $out/slow_iter.tsv" >&2
