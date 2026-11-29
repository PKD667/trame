# The deterministic checks: nixsci validate verdicts (nix/validate.nix), and one style for the Rust sources
# (rustfmt.toml). check/rejections/ is left out of the style check: its cases carry line-anchored annotations.
{ pkgs, nixsci, tree, build, tc }:
let
  v = nixsci.lib.validate { inherit pkgs; };
  suite = v.suite (import ./validate.nix {
    inherit pkgs v;
    inherit (build) backends;
    inherit (tree) rejectionsSrc;
    inherit (tree) guaranteesSrc;
    inherit (tc) driverToolchain trameDriver;
  });

  # The unsafe registry, as a ratchet: every `unsafe` site must carry a SAFETY comment naming a clause, and the tree
  # adopts the backlog it has (check/proofs/unsafe-baseline.txt) while refusing to grow it. A new site without a
  # comment, or with one that names nothing, fails the build.
  unsafeSrc = pkgs.lib.fileset.toSource {
    root = ../.;
    fileset = pkgs.lib.fileset.unions [
      ../CONTRACT.md
      ../PROOFS.md
      ../check/proofs/unsafe-baseline.txt
      ../check/proofs/unsafe-registry.sh
      (pkgs.lib.fileset.maybeMissing ../.gitmodules)
      (pkgs.lib.fileset.difference (pkgs.lib.fileset.fileFilter (f: f.hasExt "rs") ../.)
        (pkgs.lib.fileset.maybeMissing ../check/rejections))
    ];
  };
  unsafe-registry = pkgs.runCommand "trame-unsafe-registry" { nativeBuildInputs = [ pkgs.bash pkgs.gnugrep pkgs.gnused pkgs.coreutils pkgs.findutils ]; } ''
    UNSAFE_BASELINE=${unsafeSrc}/check/proofs/unsafe-baseline.txt \
      sh ${unsafeSrc}/check/proofs/unsafe-registry.sh ${unsafeSrc} > "$TMPDIR/log" 2>&1 || {
        mkdir -p $out/counterexamples; cp "$TMPDIR/log" $out/counterexamples/log.txt; exit 1; }
    mkdir -p $out; cp "$TMPDIR/log" $out/log.txt
  '';

  # The debug dump's readers (check/debug, docs/debug.md) against a synthesized dump directory: two
  # hosts, one of one process and one of two ranks with the middle rank missing, a two-worker room-wait
  # deadlock cycle, a DEADLOCK verdict, no JOIN (a live snapshot), and one truncated file. Pure python3,
  # under a second; no backend, no build. Fails when any tool crashes, or when diagnose misses the
  # deadlock cycle, the truncated file or the missing JOIN.
  debugSrc = pkgs.lib.fileset.toSource {
    root = ../.;
    fileset = pkgs.lib.fileset.fileFilter (f: f.hasExt "py") ../check/debug;
  };
  debug-dump = pkgs.runCommand "trame-debug-dump" { nativeBuildInputs = [ pkgs.python3 ]; } ''
    cd ${debugSrc}/check/debug
    python3 - <<'EOF'
    import json, os, subprocess, sys, tempfile
    sys.path.insert(0, os.getcwd())
    import read

    N = read.NAMES

    def rec(t, op, a, b, rank, host, agent):
        return (t, a, b, rank, host, agent, N[op])

    def dump(path, host, rank, t0, records, count):
        with open(path, "wb") as f:
            f.write(read.HEADER.pack(read.MAGIC, read.VERSION, host, rank, 42, 1 << 20,
                                     read.REC_SIZE, count, t0))
            for r in records:
                f.write(read.RECORD.pack(*r))

    def manifest(path, host, workers, routes):
        with open(path, "w") as f:
            json.dump({"version": 1, "host": host, "hosts": 2, "pool": None,
                       "workers": workers, "routes": routes}, f)

    def side(wid):
        return {"id": wid, "state": "demo::Side", "steps": ["run"], "has_stop": False}

    def route(rid, frm, to, tag, name, out_i, in_i):
        return {"id": rid, "from": frm, "to": to, "tag": tag, "type": name, "size": 4,
                "cap": 2, "lossy": False, "from_out_idx": out_i, "to_in_idx": in_i}

    d = tempfile.mkdtemp(prefix="trame-debug-dump-")
    t0 = 1_700_000_000_000_000_000

    # Host 0: three ranks, workers on the first two and the leader on the last (the readers map a
    # multi-host directory's workers by local rank). Each worker's last record waits for room on its
    # route to the other: the cycle the tools must name.
    manifest(os.path.join(d, "manifest-h0.json"), 0, [side(0), side(1)],
             [route(0, "w0", "w1", 0x1000, "demo::Ping", 0, 0),
              route(1, "w1", "w0", 0x1001, "demo::Pong", 0, 0)])
    h0w0 = [
        rec(0, "STEP_START", 0, 0, 0, 0, 0),
        rec(10, "STEP_END", 0, 0, 0, 0, 0),
        rec(20, "SEND", 0x1000, 0, 0, 0, 0),
        rec(30, "STEP_START", 0, 0, 0, 0, 0),
        rec(40, "STEP_END", 0, 1, 0, 0, 0),
        rec(50, "WAIT", 2, 1, 0, 0, 0),
    ]
    dump(os.path.join(d, "h0-r0.dump"), 0, 0, t0, h0w0, len(h0w0))
    h0w1 = [
        rec(0, "STEP_START", 0, 0, 1, 0, 0),
        rec(10, "STEP_END", 0, 0, 1, 0, 0),
        rec(30, "STEP_START", 0, 0, 1, 0, 0),
        rec(40, "STEP_END", 0, 1, 1, 0, 0),
        rec(50, "WAIT", 2, 1, 1, 0, 0),
    ]
    dump(os.path.join(d, "h0-r1.dump"), 0, 1, t0, h0w1, len(h0w1))
    h0l = [rec(0, "SHARE", 1024, 0, 2, 0, 0), rec(500, "PEER_WAIT", 0, 0, 2, 0, 0)]
    dump(os.path.join(d, "h0-r2.dump"), 0, 2, t0, h0l, len(h0l))

    # Host 1: ranks 0 and 2, rank 1 missing; the last rank is the leader. The worker ends in a wait
    # step; the leader records a DEADLOCK verdict. No JOIN anywhere: a live snapshot, INCOMPLETE.
    manifest(os.path.join(d, "manifest-h1.json"), 1, [side(0)],
             [route(0, "w0", "Leader", 0x1002, "demo::Report", 0, None)])
    h1w = [rec(0, "STEP_START", 0, 0, 0, 1, 0), rec(20, "STEP_END", 0, 1, 0, 1, 0),
           rec(30, "WAIT", 1, 0, 0, 1, 0)]
    dump(os.path.join(d, "h1-r0.dump"), 1, 0, t0 + 2_000_000, h1w, len(h1w))
    h1l = [rec(0, "SHARE", 1024, 0, 2, 1, 0), rec(100, "DEADLOCK", 0, 1, 2, 1, 0)]  # rank 2: the leader
    dump(os.path.join(d, "h1-r2.dump"), 1, 2, t0 + 2_000_000, h1l, len(h1l))

    # Host 2: a header promising ten records over a file that holds three: truncated, and the tools
    # must report it, not crash.
    h2 = [rec(0, "STEP_START", 0, 0, 0, 2, 0), rec(5, "STEP_END", 0, 0, 0, 2, 0),
          rec(10, "STEP_START", 0, 0, 0, 2, 0)]
    dump(os.path.join(d, "h2-r0.dump"), 2, 0, t0 + 4_000_000, h2, 10)

    def run(script, *args):
        p = subprocess.run([sys.executable, script, *args], capture_output=True, text=True)
        return p

    p = run("diagnose.py", d, "--json")
    assert p.returncode == 1, "diagnose must find the problems: " + p.stdout + p.stderr
    rep = json.loads(p.stdout)
    assert rep["summary"]["join"] is False, "the missing JOIN was not reported"
    assert rep["summary"]["truncated"], "the truncated file was not reported: " + p.stdout
    assert any(t["file"] == "h2-r0.dump" and t["expected"] == 10 and t["present"] == 3
               for t in rep["summary"]["truncated"]), rep["summary"]["truncated"]
    assert any(f["kind"] == "DEADLOCK" for f in rep["fatal"]), rep["fatal"]
    assert any("w0" in c and "w1" in c for c in rep["cycles"]), rep["cycles"]
    assert rep["blocked"], "no blocked agent reported"

    p = run("diagnose.py", d, "--no-fail")
    assert p.returncode == 0 and "PROBLEMS FOUND" in p.stdout, p.stdout + p.stderr

    p = run("stats.py", d)
    assert p.returncode == 0, p.stdout + p.stderr
    assert "DEADLOCK: 1" in p.stdout, p.stdout

    p = run("timeline.py", d)
    assert p.returncode == 0, p.stdout + p.stderr
    assert "DEADLOCK" in p.stdout and "21 record(s)" in p.stdout, p.stdout

    p = run("timeline.py", d, "--op", "DEADLOCK")
    assert p.returncode == 0 and p.stdout.count("DEADLOCK") == 1, p.stdout + p.stderr

    for fmt in ([], ["--mermaid"], ["--dot"], ["--tla"]):
        p = run("fsm.py", d, *fmt)
        assert p.returncode == 0 and p.stdout, (fmt, p.stdout, p.stderr)
    p = run("verify.py", d, "--json")
    assert p.returncode in (0, 1) and json.loads(p.stdout)["skipped"], p.stdout + p.stderr

    print("debug-dump self-test: ok (deadlock cycle, truncated file, missing rank, no JOIN all reported)")
    EOF
    python3 verify_selftest.py
    mkdir -p $out
  '';

  # The dump on real runs: a backend's programs (check/programs) built with --cfg debug_dump, each run
  # through the backend's launch, which points TRAME_DUMP_DIR at its --out directory; every dump must
  # verify (check/debug/verify.py: no violation the dump can prove). Programs with an .h2.expected run
  # on two hosts where the launch splits a machine (--split 2). Fails on any violation, on a verifier
  # crash, or when fewer than 20 runs left a dump.
  dumpBins = name: build.backends.${name}.bins.overrideAttrs (o: {
    pname = "trame-${name}-bins-debug-dump";
    # buildRustPackage keeps RUSTFLAGS in env; override it there.
    env = (o.env or { }) // { RUSTFLAGS = "--cfg trame_checked --cfg debug_dump"; };
  });
  # The programs a backend cannot judge (src/backends/<name>/skip.txt), read as nix/validate.nix reads them.
  dumpSkipped = name:
    let f = ../src/backends + "/${name}/skip.txt";
    in if builtins.pathExists f
       then map (l: builtins.head (pkgs.lib.splitString " " l)) (pkgs.lib.filter (l: l != "") (pkgs.lib.splitString "\n" (builtins.readFile f)))
       else [ ];
  debugDumpReal = name: let b = build.backends.${name}; bins = dumpBins name; in
    pkgs.runCommand "trame-debug-dump-${name}" {
      nativeBuildInputs = [ pkgs.python3 pkgs.coreutils b.launch ] ++ b.d.packages ++ b.d.launchRuntime;
    } ''
      mkdir -p $out
      printf 'program\thosts\tlaunch_exit\tverify_exit\n' > $out/verify.tsv
      runs=0; bad=0
      one() {  # program hosts launch-args...
        local p=$1 h=$2; shift 2
        local d="$TMPDIR/$p-h$h" rc=0 vrc=-
        launch --timeout 60 "$@" --out "$d" -- "${bins}/programs/$p" > /dev/null 2>&1 < /dev/null || rc=$?
        # A loop, not ls or compgen: stdenv sets nullglob (an empty glob makes `ls` list the working
        # directory) and its bash has no compgen.
        dumped=
        for f in "$d"/*.dump; do [ -e "$f" ] && dumped=1; done
        if [ -n "$dumped" ]; then
          vrc=0; python3 ${debugSrc}/check/debug/verify.py "$d" > "$d.verify" 2>&1 || vrc=$?
          runs=$((runs + 1))
          if [ "$vrc" != 0 ]; then bad=$((bad + 1)); cat "$d.verify" >&2; mkdir -p $out/counterexamples; cp -r "$d" $out/counterexamples/; fi
        fi
        printf '%s\t%s\t%s\t%s\n' "$p" "$h" "$rc" "$vrc" >> $out/verify.tsv
      }
      for exe in ${bins}/programs/*; do
        p=$(basename "$exe")
        case " ${pkgs.lib.concatStringsSep " " (dumpSkipped name)} " in *" $p "*) continue ;; esac
        one "$p" 1
        # A launch that cannot split a machine refuses with exit 2 and leaves no dump.
        if [ -f "${bins}/share/expected/$p.h2.expected" ]; then one "$p" 2 --split 2; fi
      done
      echo "debug-dump-${name}: $runs dumped run(s) verified, $bad with violations" | tee $out/summary.txt
      [ "$bad" = 0 ] && [ "$runs" -ge 20 ]
    '';
  # SIMD math CI check: re-runs the R statistical analysis (check/math/analyze.R) on the raw paired
  # benchmark data, verifies the committed GitHub Markdown and summary TSV match the raw data,
  # verifies pure black-and-white SVGs, and asserts core bit-exact SIMD ops beat scalar (> 1.0x).
  rWithSvglite = pkgs.rWrapper.override { packages = [ pkgs.rPackages.svglite ]; };
  simdSrc = pkgs.lib.fileset.toSource {
    root = ../.;
    fileset = pkgs.lib.fileset.unions [
      ../check/math/analyze.R
      ../docs/benchmarks
    ];
  };
  simd-math = pkgs.runCommand "trame-simd-math" { nativeBuildInputs = [ rWithSvglite pkgs.diffutils pkgs.python3 ]; } ''
    mkdir -p "$TMPDIR/bench"
    Rscript ${simdSrc}/check/math/analyze.R \
      --input ${simdSrc}/docs/benchmarks/data/math-simd.tsv \
      --out-dir "$TMPDIR/bench"
    diff -u ${simdSrc}/docs/benchmarks/data/math-simd-summary.tsv "$TMPDIR/bench/data/math-simd-summary.tsv" \
      || { echo "math-simd-summary.tsv is out of date: run nix run .#bench-simd"; exit 1; }
    diff -u ${simdSrc}/docs/benchmarks/simd.md "$TMPDIR/bench/simd.md" \
      || { echo "docs/benchmarks/simd.md is out of date: run nix run .#bench-simd"; exit 1; }
    python3 - "$TMPDIR/bench/data/math-simd-summary.tsv" <<'EOF'
    import csv, sys
    rows = {(r["dtype"], r["function"]): float(r["speedup_median"]) for r in csv.DictReader(open(sys.argv[1]), delimiter="\t")}
    for dtype in ("f64", "f32"):
        for fn in ("exp", "ln", "sqrt", "tanh", "sin", "cos", "max", "min", "mul_add", "sum", "dot"):
            sp = rows.get((dtype, fn))
            assert sp is not None and sp > 1.0, f"{dtype}::{fn} SIMD speedup {sp} <= 1.0"
    print(f"simd-math: verified {len(rows)} bit-exact SIMD functions and pure B&W R figures")
    EOF
    mkdir -p $out
    cp -r "$TMPDIR/bench/." $out/
  '';
in
{
  inherit suite;
  checks = suite.checks // pkgs.lib.mapAttrs' (n: _: pkgs.lib.nameValuePair "debug-dump-${n}" (debugDumpReal n)) build.backends // {
    inherit unsafe-registry;
    inherit debug-dump;
    inherit simd-math;
    # The documents against the tree (check/docs/docs.rs): reads README.md, INTERFACE.md, docs/, crates/cli and the
    # sources, which the root crate's sandboxed source deliberately lacks (nix/tree.nix), so it is no crate test.
    docs = pkgs.runCommand "trame-docs" { nativeBuildInputs = [ pkgs.rustc pkgs.gcc ]; } ''
      cd ${pkgs.lib.fileset.toSource { root = ../.; fileset = pkgs.lib.fileset.gitTracked ../.; }}
      CARGO_MANIFEST_DIR=$PWD rustc --edition 2024 --test check/docs/docs.rs -o $TMPDIR/docs
      $TMPDIR/docs
      touch $out
    '';
    fmt = pkgs.runCommand "trame-fmt" { nativeBuildInputs = [ pkgs.rustfmt pkgs.findutils ]; } ''
      cd ${tree.fmtSrc}
      find . -name '*.rs' -print0 | xargs -0 rustfmt --check --edition 2024 --config-path rustfmt.toml
      touch $out
    '';
  };
}
