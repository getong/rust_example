#!/usr/bin/env python3
"""Run the GPUI shard viewer through a local Kubernetes API proxy."""
import argparse
from pathlib import Path
import subprocess

from k8s_shards import api_url


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--namespace", default="olpc-clusters")
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--prefix", default="")
    parser.add_argument("--binary", type=Path, help="Use an existing olpc-view executable")
    parser.add_argument("--metadata-only", action="store_true", help="Connect only to the three metadata nodes")
    options = parser.parse_args()
    proxy = api_url()
    if options.binary:
        command = [str(options.binary.resolve())]
    else:
        manifest = Path(__file__).resolve().parents[1] / "Cargo.toml"
        command = ["cargo", "run", "--manifest-path", str(manifest), "-p", "openraft_libp2p_cluster", "--features", "gui", "--bin", "olpc-view", "--"]
    if not options.metadata_only:
        for ordinal in range(9):
            command.extend(["--node", f"{proxy}/api/v1/namespaces/{options.namespace}/pods/olpc-data-{ordinal}:3000/proxy"])
    for ordinal in range(3):
        command.extend(["--metadata-node", f"{proxy}/api/v1/namespaces/{options.namespace}/pods/olpc-meta-{ordinal}:3000/proxy"])
    command.extend(["--prefix", options.prefix])
    if options.check:
        command.append("--check")
    raise SystemExit(subprocess.call(command))


if __name__ == "__main__":
    main()
