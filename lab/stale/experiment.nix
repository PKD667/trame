# Slow-unit and staleness scaling experiment (lab/stale/README.md): sweeps slow factor k over 1, 2,
# and 4 hosts for bench_slow_pipe and bench_slow_iter. Not in the default suite (`suite = false`).
{ lib, labLib, system, closure, backends, machines, data, ... }:
let
  one = n: b: s:
    let name = "stale-${n}-s${toString s}"; in {
      kind = "stale";
      span = s;
      suite = false;
      backend = n;
      inherit name;
      exp = labLib.experiment {
        inherit name;
        replicates = 5;
        closures.${system} = closure { inherit name; script = ./run.py; inherit b; };
        params = { backend = n; timeout = 120; pipe_n = 6000; pipe_work = 2000; iter_work = 8000; iter_iters = 32; };
        sweep = { k = [ 1 4 16 ]; };
        span = s;
        resources = { provider = "cluster"; hosts = s; walltime = 1800; opts.stage = "fanout"; };
        data = {
          slow_pipe = { columns = data.columns.common // data.columns.slow_pipe; };
          slow_iter = { columns = data.columns.common // data.columns.slow_iter; };
          cpu = { columns = data.columns.common // data.columns.cpu; };
        };
      };
    };
  spansOf = b: lib.filter (s: s <= machines && s <= b.d.maxMachines) [ 1 2 4 ];
in
{
  name = "stale";
  figures = [ "stale-pipe" "stale-iter" ];
  runs = lib.concatLists (lib.mapAttrsToList (n: b: map (one n b) (spansOf b)) backends);
  analysis = ./analysis.py;
}
