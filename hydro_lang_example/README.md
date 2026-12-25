# Hydro distributed data processing example

This example uses `hydro_lang = 0.17.0-alpha.7` to build a multi-node network
topology:

```text
ingress ──TCP──> worker-0 ──TCP──┐
        ──TCP──> worker-1 ──TCP──┼──> aggregator ──TCP──> sink
        ──TCP──> worker-2 ──TCP──┘
```

The ingress node sends three independent partitions to three worker nodes.
Each worker folds its local partition, sends a summary to the aggregator, and
the aggregator forwards the summaries to the sink node. Every network edge
uses `TCP.fail_stop().bincode()`.

Run it with:

```bash
cargo run
```

To start multiple local Hydro node processes in parallel, use:

```bash
./run-multi-nodes.sh --nodes 3
```

The script builds once, starts one process per node, prefixes each output with
`[hydro-node-N]`, and writes logs to `logs/hydro-nodes/`. Press `Ctrl-C` to stop
all child processes. Use `--release` for an optimized build or `--log-dir DIR`
to choose another log directory.

Expected output:

```text
[node=single] networked distributed summaries:
  worker=0 records=3 sum=19
  worker=1 records=3 sum=18
  worker=2 records=3 sum=17
```
