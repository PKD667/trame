# What a program's own flake takes from trame (src/backends/README.md, The export): `lib.<system>.backend NAME`, NAME
# being a backend's own name. A program names a backend by that string and nothing else: its cargo feature, its build
# inputs, its environment, its runtime and its launcher come from here, from the backend's descriptor.
{ pkgs, tree, build }:
let
  inherit (tree) lib backendDir descriptors;
  known = builtins.attrNames descriptors;

  # The debug analysis suite (check/debug, docs/debug.md), one bin per tool: a program's shell or packages adds
  # this and reads its runs' dump directories.
  debugTools = pkgs.runCommand "trame-debug-tools" { nativeBuildInputs = [ pkgs.makeWrapper ]; } ''
    install -dm755 $out/libexec/debug $out/bin
    install -m644 ${../check/debug}/*.py $out/libexec/debug/
    for f in $out/libexec/debug/*.py; do
      makeWrapper ${pkgs.python3}/bin/python3 $out/bin/$(basename "$f" .py) --add-flags "$f"
    done
  '';

  # A derivation with bin/NAME that serves `binary` on the backend: the backend's `serve`, with its runtime on PATH.
  launcherFor = backend: d: { name, binary }: pkgs.runCommand name { nativeBuildInputs = [ pkgs.makeWrapper pkgs.python3 pkgs.bash ]; } ''
    install -Dm755 ${backendDir + "/${backend}/serve"} $out/libexec/serve
    ${lib.optionalString (builtins.pathExists (backendDir + "/${backend}/placement.py")) ''
      install -Dm644 ${backendDir + "/${backend}/placement.py"} $out/libexec/placement.py
    ''}
    patchShebangs $out/libexec/serve
    makeWrapper $out/libexec/serve $out/bin/${name} \
      --prefix PATH : ${lib.makeBinPath d.launchRuntime} --prefix PYTHONPATH : ${build.labPy} \
      --add-flags "-- ${binary}"
  '';
in
backend: { checked ? true, debugDump ? false }:
  if !(builtins.elem backend known) then
    throw "trame: no backend `${backend}`; the backends are: ${lib.concatStringsSep ", " known}"
  else
    let
      d = descriptors.${backend};
      # A checked build compiles with `--cfg trame_checked` (INTERFACE.md 3.1): without it `#[trame::state]` and
      # `parallel!` do not compile. debugDump adds `--cfg debug_dump` (docs/debug.md): the program writes its dump
      # records. A program with its own RUSTFLAGS appends to `env.RUSTFLAGS`, not replaces it.
      flags = lib.optional checked "--cfg trame_checked" ++ lib.optional debugDump "--cfg debug_dump";
    in {
      # The cargo features to build with, on the program's package: `buildNoDefaultFeatures = true` and these.
      # `trame/<name>` names the feature of the dependency, so the program's Cargo.toml need not.
      feature = backend;
      buildFeatures = [ "trame/${backend}" ];
      buildNoDefaultFeatures = true;
      # What the build needs (nativeBuildInputs) and sets (env).
      nativeBuildInputs = d.packages;
      env = d.env // lib.optionalAttrs (flags != [ ]) { RUSTFLAGS = lib.concatStringsSep " " flags; };
      # What a launched program needs on its PATH.
      runtime = d.launchRuntime;
      # launcher { name, binary }: bin/NAME starts `binary` in the foreground on the backend, ranks and hosts decided
      # by the backend. stdin, stdout and stderr are the program's leader's.
      launcher = launcherFor backend d;
      # The debug tools (check/debug): stats, timeline, ... over a run's dump directory (docs/debug.md).
      inherit debugTools;
    }
