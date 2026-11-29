# `trame build|run|debug` (crates/cli/trame): the backend as a flag, the program started by that backend's launch,
# and the debug tools (check/debug, docs/debug.md) over a run's dump directory.
{ pkgs, driverToolchain, trameDriver, build }:
let
  launches = pkgs.linkFarm "trame-launches"
    (pkgs.lib.mapAttrsToList (n: b: { name = n; path = "${b.launch}/bin"; }) build.backends);
in
pkgs.runCommand "trame-cli" { nativeBuildInputs = [ pkgs.makeWrapper ]; } ''
  install -Dm755 ${../crates/cli/trame} $out/bin/trame
  patchShebangs $out/bin/trame
  # Every tool of check/debug, installed whole: one added there is picked up here without a change.
  install -dm755 $out/libexec/debug
  install -m644 ${../check/debug}/*.py $out/libexec/debug/
  wrapProgram $out/bin/trame \
    --prefix PYTHONPATH : ${build.labPy} \
    --prefix PATH : ${trameDriver}/bin \
    --set TRAME_TOOLCHAIN ${driverToolchain}/bin \
    --set TRAME_BACKENDS ${launches} \
    --set TRAME_DEBUG_DIR $out/libexec/debug
''
