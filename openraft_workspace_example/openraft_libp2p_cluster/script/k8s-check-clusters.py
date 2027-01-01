#!/usr/bin/env python3
import argparse
import json
import subprocess
import time

from k8s_shards import COLLECTIONS, desired_layout, metadata_request, request


def sample_rows(topology, key, value, rows_per_shard):
    rows = []
    for group_id, group in sorted(topology["groups"].items()):
        collection = group["collection"]
        if collection not in COLLECTIONS:
            continue
        for ordinal in range(1, rows_per_shard + 1):
            current_key = f"{group['start'] or ''}{key}:{collection}:{ordinal:03d}"
            if group["end"] is not None and current_key >= group["end"]:
                raise ValueError(f"sample key {current_key!r} exceeds shard {group_id}; choose a smaller --key")
            record = {"collection": collection, "key": current_key, "sample": ordinal, "message": value}
            if collection == "users":
                record.update(name=f"User {ordinal:03d}", email=f"user{ordinal:03d}@example.com")
            elif collection == "orders":
                record.update(status="pending", quantity=ordinal, total_cents=ordinal * 1999)
            else:
                record.update(name=f"Product {ordinal:03d}", price_cents=1999, stock=100 + ordinal)
            rows.append((collection, group_id, current_key, json.dumps(record, ensure_ascii=False, separators=(",", ":"))))
    return rows


def reset_data(namespace):
    for collection in COLLECTIONS:
        deleted = 0
        cursor = None
        while True:
            page = request(namespace, "olpc-data-0", "/scan", {
                "collection": collection, "limit": 100, "cursor": cursor,
            })
            for entry in page["entries"]:
                body = {"group_id": collection, "key": entry["key"]}
                response = request(namespace, "olpc-data-0", "/delete", body)
                if not response.get("ok"):
                    absent = request(namespace, "olpc-data-0", "/read", body)
                    assert absent.get("ok") and not absent.get("found"), (body, response, absent)
                deleted += 1
            cursor = page["cursor"]
            if cursor is None:
                break
        print(f"Cleared {collection}: {deleted} rows", flush=True)


def check(namespace, cluster, key, value, read_only=False, rows_per_shard=3):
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
    rows = sample_rows(topology, key, value, rows_per_shard)
    for collection, group_id, current_key, current_value in rows:
        body = {"group_id": collection, "key": current_key}
        if not read_only:
            written = request(namespace, "olpc-data-0", "/write", {**body, "value": current_value})
            assert written.get("ok"), (body, written)
        for ordinal in range(9):
            response = request(namespace, f"olpc-data-{ordinal}", "/read", body)
            assert response.get("ok") and response.get("found") and response.get("value") == current_value, (body, response)
    return metadata["version"], len(topology["groups"]), rows


def main():
    parser = argparse.ArgumentParser(description="Check metadata quorum, collection replicas and cross-node CRUD")
    parser.add_argument("--namespace", default="olpc-clusters")
    parser.add_argument("--cluster", default="shop")
    parser.add_argument("--timeout", type=int, default=180)
    parser.add_argument("--key", default="demo", help="Stable sample key prefix (default: demo)")
    parser.add_argument("--value", default="metadata-business-ok")
    parser.add_argument("--read-only", action="store_true")
    parser.add_argument("--rows-per-shard", type=int, default=3)
    parser.add_argument("--reset-data", action="store_true", help="Delete ALL users/orders/products rows before inserting samples")
    options = parser.parse_args()
    if options.rows_per_shard < 1 or options.rows_per_shard > 100 or options.timeout <= 0 or not options.key:
        parser.error("require a nonempty --key, positive --timeout and 1..100 --rows-per-shard")
    if options.read_only and options.reset_data:
        parser.error("--read-only cannot be combined with --reset-data")
    key = options.key
    value = options.value
    deadline = time.monotonic() + options.timeout
    reset_pending = options.reset_data
    next_report = time.monotonic() + 15
    while True:
        try:
            if reset_pending:
                reset_data(options.namespace)
                reset_pending = False
            version, physical_groups, rows = check(options.namespace, options.cluster, key, value, options.read_only, options.rows_per_shard)
            operation = "read" if options.read_only else "write/read"
            print(f"PASS: metadata version={version}; 3 metadata voters; 3 business replica pools; {physical_groups} physical groups x 3 voters; 9-node {operation}")
            print(f"Verified {len(rows)} sample rows across all business shards; repeated runs reuse the same keys.")
            print(f"{'COLLECTION':<12} {'PHYSICAL SHARD':<28} KEY")
            for collection, group_id, current_key, _ in rows:
                print(f"{collection:<12} {group_id:<28} {current_key}")
            return
        except (AssertionError, KeyError, ValueError, OSError, subprocess.SubprocessError) as error:
            details = getattr(error, "stderr", None) or str(error)
            if time.monotonic() >= deadline:
                raise SystemExit(f"Cluster check failed: {details}") from error
            if time.monotonic() >= next_report:
                print(f"Waiting for cluster check: {details}", flush=True)
                next_report = time.monotonic() + 15
            time.sleep(3)


if __name__ == "__main__":
    main()
