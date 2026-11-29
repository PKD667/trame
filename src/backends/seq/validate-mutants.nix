# The mutants-seq check (check/mutants/README.md): each patch of ./mutants is applied alone to
# the seq backend, built, and run on every program with a step limit. A `killed` mutant must fail some
# program; an `equivalent` one must not. Deterministic: the step limit (TRAME_SEQ_STEP_LIMIT) counts steps,
# not seconds, so a mutant that loops is killed by its count. The wall clock (60 s per run) is a crash guard.
{ pkgs, v, cargoHomeWith, vendor, trameSrc, mutantsDir, programs, launch }:
let
  lib = pkgs.lib;
  limit = "1000000"; # a guard against looping mutants. Not a measured bound: no step count of a program is recorded in the tree
  patches = builtins.filter (n: lib.hasSuffix ".patch" n) (builtins.attrNames (builtins.readDir mutantsDir));
  skips = builtins.filter (n: lib.hasSuffix ".skip" n) (builtins.attrNames (builtins.readDir mutantsDir));
in
v.check {
  name = "mutants-seq";
  property = "every mutant of the seq backend that the catalogue expects killed fails some program, and every one expected equivalent passes all (check/mutants/README.md; INTERFACE.md section 5 rules named in each patch header)";
  model = "one patch at a time, applied to the seq backend of the checked build (--cfg trame_checked). A kill is a program's stdout differing, exit non-zero, or a step limit of ${limit} steps. It shows the catalogue detects these violations in these programs, not that the programs cover every rule";
  subject = trameSrc;
  checker = pkgs.cargo;
  runtime = [ pkgs.rustc pkgs.gcc pkgs.coreutils pkgs.gnugrep pkgs.gnused pkgs.gawk pkgs.git pkgs.diffutils pkgs.bash pkgs.findutils pkgs.python3 ];
  scope = {
    mutants = builtins.length patches;
    skipped = builtins.length skips;
    programs = builtins.length programs;
    step_limit = limit;
    backend = "seq";
  };
  command = ''
    ${cargoHomeWith vendor trameSrc "."}
    export RUSTFLAGS='--cfg trame_checked' TRAME_SEQ_STEP_LIMIT=${limit}
    export HOME="$TMPDIR"
    mkdir -p "$out/counterexamples"
    tsv="$out/kills.tsv"; : > "$tsv"
    holds=true; items=""; gaps=""
    for f in ${lib.concatStringsSep " " (map (p: "${mutantsDir}/${p}") patches)}; do
      id="$(basename "$f" .patch)"
      expect="$(grep -m1 '^# expect:' "$f" | sed 's/^# expect: *//')"
      rm -rf "$TMPDIR/src"; cp -r ${trameSrc} "$TMPDIR/src"; chmod -R u+w "$TMPDIR/src"
      cd "$TMPDIR/src"
      why=""
      if ! git apply --directory=src "$f" 2> "$TMPDIR/$id.apply"; then verdict=APPLY; why="$(head -c 300 "$TMPDIR/$id.apply")"
      elif ! cargo build -q --no-default-features --features seq --examples > "$TMPDIR/$id.build" 2>&1; then verdict=BUILD; why="$(grep -m1 error "$TMPDIR/$id.build")"
      else
        verdict=survived
        for p in ${lib.concatStringsSep " " programs}; do
          rc=0; run="$TMPDIR/$id.$p"; panic=""; progdir="$TMPDIR/src/check/programs"
          [ -f "$progdir/$p.panics" ] && panic="$(cat "$progdir/$p.panics")"
          ${launch}/bin/launch --timeout 60 --out "$run" -- "$TMPDIR/target/debug/examples/$p" > /dev/null 2> "$run.launch" || rc=$?
          # The one judge of a run (lab/lib/r1.py, CONTRACT.md R1), as check/programs/run.sh: a .panics program
          # must exit non-zero with its panic line on some host's stderr; any other exits 0; stdout against
          # .expected when it exists. Any verdict but ok kills the mutant.
          panicArgs=""; [ -n "$panic" ] && panicArgs="--panics $progdir/$p.panics"
          expArgs=""; [ -f "$progdir/$p.expected" ] && expArgs="--expected $progdir/$p.expected --mode each"
          v="$(python3 ${../../../lab/lib/r1.py} --rc "$rc" --run "$run" --hosts 1 $panicArgs $expArgs)"
          if [ "$v" != ok ]; then
            verdict=killed; why="program $p: $v (exit $rc)"; break
          fi
        done
      fi
      printf '%s\t%s\t%s\t%s\n' "$id" "$expect" "$verdict" "$why" >> "$tsv"
      kind="''${expect%%:*}"
      case "$kind:$verdict" in
        killed:killed|equivalent:survived) ;;
        *) holds=false
           printf 'mutant %s: expects %s, got %s\n%s\n' "$id" "$expect" "$verdict" "$why" > "$out/counterexamples/$id.txt"
           items="$items{\"id\":\"$id\",\"artifact\":\"counterexamples/$id.txt\"},"
           ;;
      esac
      cd "$TMPDIR"
    done
    for s in ${lib.concatStringsSep " " (map (p: "${mutantsDir}/${p}") skips)}; do
      id="$(basename "$s" .skip)"
      gaps="$gaps{\"id\":\"$id\",\"why\":\"no patch: $(grep -m1 '^# skip:' "$s" | sed 's/^# skip: *//' | tr -d '"\\' | head -c 200)\"},"
    done
    items="[''${items%,}]"; gaps="[''${gaps%,}]"
    printf '{"holds":%s,"gaps":%s,"counterexamples":%s}\n' "$holds" "$gaps" "$items" > "$out/outcome.json"
  '';
}
