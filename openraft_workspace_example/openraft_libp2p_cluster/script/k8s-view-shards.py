#!/usr/bin/env python3
"""Run the GPUI shard viewer through authenticated local Kubernetes port forwards."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile

from k8s_http import forwarded_port, secret_data


def viewer_environment(namespace, directory):
    environment = os.environ.copy()
    if environment.get("OLPC_HTTP_TOKEN_FILE") and environment.get("OLPC_HTTP_CA_FILE"):
        return "https", environment
    data = secret_data(namespace)
    if data is None:
        environment.pop("OLPC_HTTP_TOKEN_FILE", None)
        environment.pop("OLPC_HTTP_CA_FILE", None)
        return "http", environment
    for name, variable in (("client.token", "OLPC_HTTP_TOKEN_FILE"), ("ca.crt", "OLPC_HTTP_CA_FILE")):
        target = Path(directory) / name
        target.write_bytes(data[name])
        target.chmod(0o600)
        environment[variable] = str(target)
    return "https", environment


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--namespace", default="olpc-clusters")
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--prefix", default="")
    parser.add_argument("--binary", type=Path, help="Use an existing olpc-view executable")
    parser.add_argument("--metadata-only", action="store_true", help="Connect only to the three metadata nodes")
    options = parser.parse_args()
    if options.binary:
        command = [str(options.binary.resolve())]
    else:
        manifest = Path(__file__).resolve().parents[1] / "Cargo.toml"
        command = ["cargo", "run", "--manifest-path", str(manifest), "-p", "openraft_libp2p_cluster", "--features", "gui", "--bin", "olpc-view", "--"]
    with tempfile.TemporaryDirectory(prefix="olpc-view-") as directory:
        scheme, environment = viewer_environment(options.namespace, directory)
        if not options.metadata_only:
            for ordinal in range(9):
                port = forwarded_port(options.namespace, f"olpc-data-{ordinal}")
                command.extend(["--node", f"{scheme}://127.0.0.1:{port}"])
        for ordinal in range(3):
            port = forwarded_port(options.namespace, f"olpc-meta-{ordinal}")
            command.extend(["--metadata-node", f"{scheme}://127.0.0.1:{port}"])
        command.extend(["--prefix", options.prefix])
        if options.check:
            command.append("--check")
        raise SystemExit(subprocess.call(command, env=environment))


if __name__ == "__main__":
    main()
