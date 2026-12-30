#!/usr/bin/env python3
import argparse
import json
import subprocess
import time
import uuid

from k8s_shards import COLLECTIONS, desired_layout, metadata_request, request


def check(namespace, cluster, key, value, read_only=False):
    collections = {"tasks", "users", "orders", "products"}
    for ordinal in range(3):
        pod = f"olpc-meta-{ordinal}"
        groups = request(namespace, pod, "/openraft/nodes?group_id=metadata")["groups"]
        assert len(groups) == 1 and groups[0]["voters"] == 3 and groups[0]["leader_id"], groups
    metadata = metadata_request(namespace, cluster)
    assert metadata is not None and metadata["version"] > 0, "metadata record is not committed"
    assert set(metadata["layout"]["groups"]) == collections, metadata
    topology = metadata["topology"]
    assert not topology["migrations"] and not topology["pending_cleanup"], topology
    config = json.loads(subprocess.check_output([
        "kubectl", "-n", namespace, "get", "configmap", "olpc-clusters-config", "-o", "json",
    ], text=True))["data"]
    boundaries = json.loads(config["SHARD_BOUNDARIES"])
    assert metadata["settings"]["split_keys"] == int(config["SHARD_SPLIT_KEYS"]), metadata["settings"]
    assert metadata["settings"]["split_bytes"] == int(config["SHARD_SPLIT_BYTES"]), metadata["settings"]
    assert metadata["settings"]["max_groups_per_collection"] == int(config["SHARD_MAX_GROUPS_PER_COLLECTION"]), metadata["settings"]
    peers = {}
    for ordinal in range(9):
        pod = f"olpc-data-{ordinal}"
        local = request(namespace, pod, "/shards/topology")
        peers[pod] = local["node_id"]
        expected = {group_id for group_id, group in topology["groups"].items() if local["node_id"] in group["replicas"]}
        assert set(local["local_groups"]) == expected, (pod, local["local_groups"], expected)
        assert local["topology"] == topology, (pod, "topology has not converged")
        groups = request(namespace, pod, "/openraft/nodes")["groups"]
        assert {group["group_id"] for group in groups} == expected, (pod, groups, expected)
        assert all(group["voters"] == 3 and group["leader_id"] for group in groups), groups
    desired = desired_layout(peers, namespace)["groups"]
    for collection in COLLECTIONS:
        parts = [group for group in topology["groups"].values() if group["collection"] == collection]
        assert all(any(part["start"] == boundary for part in parts) for boundary in boundaries[collection]), (collection, parts)
        assert all(len(part["replicas"]) == 3 for part in parts), parts
        if config["SHARD_AUTO_BALANCE"] == "false":
            configured = [part for group_id, part in topology["groups"].items() if
                          part["collection"] == collection and
                          (group_id == collection or part["start"] in boundaries[collection])]
            assert all(set(part["replicas"]) == set(desired[collection]) for part in configured), (collection, configured)
    for group_id in sorted(collections):
        keys = [key] if read_only else [key, f"z:{key}"]
        for current_key in keys:
            if not read_only:
                written = request(namespace, "olpc-data-0", "/write", {
                    "group_id": group_id, "key": current_key, "value": value,
                })
                assert written.get("ok"), written
            for ordinal in range(9):
                response = request(namespace, f"olpc-data-{ordinal}", "/read", {
                    "group_id": group_id, "key": current_key,
                })
                assert response.get("ok") and response.get("found") and response.get("value") == value, response
    return metadata["version"], len(topology["groups"])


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
            version, physical_groups = check(options.namespace, options.cluster, key, value, options.read_only)
            operation = "read" if options.read_only else "write/read"
            print(f"PASS: metadata version={version}; 3 metadata voters; 3 business replica pools; {physical_groups} physical groups x 3 voters; 9-node {operation}")
            print(f"Persisted key: {key} = {value}")
            return
        except (AssertionError, KeyError, ValueError, OSError, subprocess.SubprocessError) as error:
            if time.monotonic() >= deadline:
                details = getattr(error, "stderr", None) or str(error)
                raise SystemExit(f"Cluster check failed: {details}") from error
            time.sleep(3)


if __name__ == "__main__":
    main()
