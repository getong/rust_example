#!/usr/bin/env python3
import argparse
import atexit
import functools
import json
import re
import select
import subprocess
import time
import urllib.error
import urllib.request
import uuid


def stop_proxy(process):
    process.terminate()
    try:
        process.wait(timeout=5)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait()


@functools.cache
def api_url():
    process = subprocess.Popen(
        ["kubectl", "proxy", "--address=127.0.0.1", "--port=0"],
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    atexit.register(stop_proxy, process)
    if not select.select([process.stdout], [], [], 10)[0]:
        raise subprocess.TimeoutExpired(process.args, 10)
    output = process.stdout.readline()
    address = re.search(r"127\.0\.0\.1:(\d+)", output)
    if address is None:
        raise subprocess.CalledProcessError(1, process.args, stderr=output)
    return f"http://127.0.0.1:{address.group(1)}"


def request(namespace, pod, path, body=None):
    endpoint = f"/api/v1/namespaces/{namespace}/pods/{pod}:3000/proxy{path}"
    query = urllib.request.Request(
        api_url() + endpoint,
        data=None if body is None else json.dumps(body).encode(),
        headers={"Content-Type": "application/json"},
    )
    try:
        with urllib.request.urlopen(query, timeout=15) as response:
            return json.load(response)
    except urllib.error.HTTPError as error:
        raise subprocess.CalledProcessError(
            error.code, [query.get_method(), endpoint], stderr=error.read().decode()
        ) from error


def check(namespace, cluster, key, value, read_only=False):
    collections = {"tasks", "users", "orders", "products"}
    metadata = None
    for ordinal in range(3):
        pod = f"olpc-meta-{ordinal}"
        groups = request(namespace, pod, "/openraft/nodes?group_id=metadata")["groups"]
        assert len(groups) == 1 and groups[0]["voters"] == 3 and groups[0]["leader_id"], groups
        try:
            metadata = request(namespace, pod, f"/metadata/{cluster}")
        except subprocess.CalledProcessError:
            pass
    assert metadata is not None and metadata["version"] > 0, "metadata record is not committed"
    assert set(metadata["layout"]["groups"]) == collections, metadata
    for ordinal in range(3):
        pod = f"olpc-data-{ordinal}"
        groups = request(namespace, pod, "/openraft/nodes")["groups"]
        assert {group["group_id"] for group in groups} == collections, groups
        assert all(group["voters"] == 3 and group["leader_id"] for group in groups), groups
    for group_id in sorted(collections):
        if not read_only:
            written = request(namespace, "olpc-data-0", "/write", {
                "group_id": group_id, "key": key, "value": value,
            })
            assert written.get("ok"), written
        for ordinal in range(3):
            response = request(namespace, f"olpc-data-{ordinal}", "/read", {
                "group_id": group_id, "key": key,
            })
            assert response.get("ok") and response.get("found") and response.get("value") == value, response
    return metadata["version"]


def main():
    parser = argparse.ArgumentParser(description="Check metadata quorum, collection replicas and cross-node CRUD")
    parser.add_argument("--namespace", default="olpc-clusters")
    parser.add_argument("--cluster", default="shop")
    parser.add_argument("--timeout", type=int, default=180)
    parser.add_argument("--key")
    parser.add_argument("--value", default="metadata-business-ok")
    parser.add_argument("--read-only", action="store_true")
    options = parser.parse_args()
    if options.read_only and not options.key:
        parser.error("--read-only requires --key")
    key = options.key or f"k8s-smoke:{uuid.uuid4()}"
    value = options.value
    deadline = time.monotonic() + options.timeout
    while True:
        try:
            version = check(options.namespace, options.cluster, key, value, options.read_only)
            operation = "read" if options.read_only else "write/read"
            print(f"PASS: metadata version={version}; 3 metadata voters; 4 collections x 3 voters; cross-node {operation}")
            print(f"Persisted key: {key} = {value}")
            return
        except (AssertionError, KeyError, ValueError, OSError, subprocess.SubprocessError) as error:
            if time.monotonic() >= deadline:
                details = getattr(error, "stderr", None) or str(error)
                raise SystemExit(f"Cluster check failed: {details}") from error
            time.sleep(3)


if __name__ == "__main__":
    main()
