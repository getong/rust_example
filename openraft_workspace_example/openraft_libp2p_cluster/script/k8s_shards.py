#!/usr/bin/env python3
import argparse
import atexit
import functools
import json
import os
import pathlib
import re
import select
import subprocess
import time
import urllib.error
import urllib.request


COLLECTIONS = ("users", "orders", "products")
DEFAULT_BOUNDARIES = '{"users":["m"],"orders":["m"],"products":["m"]}'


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
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
    )
    atexit.register(stop_proxy, process)
    if not select.select([process.stdout], [], [], 10)[0]:
        raise subprocess.TimeoutExpired(process.args, 10)
    output = process.stdout.readline()
    address = re.search(r"127\.0\.0\.1:(\d+)", output)
    if address is None:
        raise subprocess.CalledProcessError(1, process.args, stderr=output)
    return f"http://127.0.0.1:{address.group(1)}"


def request(namespace, pod, path, body=None, timeout=15):
    endpoint = f"/api/v1/namespaces/{namespace}/pods/{pod}:3000/proxy{path}"
    query = urllib.request.Request(
        api_url() + endpoint,
        data=None if body is None else json.dumps(body).encode(),
        headers={"Content-Type": "application/json"},
    )
    try:
        with urllib.request.urlopen(query, timeout=timeout) as response:
            return json.load(response)
    except urllib.error.HTTPError as error:
        raise subprocess.CalledProcessError(
            error.code, [query.get_method(), endpoint], stderr=error.read().decode()
        ) from error


def metadata_request(namespace, cluster, body=None):
    last_error = None
    for ordinal in range(3):
        try:
            return request(namespace, f"olpc-meta-{ordinal}", f"/metadata/{cluster}", body)
        except subprocess.CalledProcessError as error:
            if error.returncode == 404 and body is None:
                try:
                    status = request(namespace, f"olpc-meta-{ordinal}", "/openraft/nodes?group_id=metadata")
                    if status["groups"] and status["groups"][0]["leader_id"]:
                        return None
                except (KeyError, OSError, subprocess.SubprocessError):
                    pass
            last_error = error
    raise last_error


def shard_settings():
    fields = {
        "split_keys": ("SHARD_SPLIT_KEYS", 0),
        "split_bytes": ("SHARD_SPLIT_BYTES", 536870912),
        "max_groups_per_collection": ("SHARD_MAX_GROUPS_PER_COLLECTION", 0),
        "migration_cooldown_ms": ("SHARD_MIGRATION_COOLDOWN_MS", 15000),
        "node_stability_ms": ("SHARD_NODE_STABILITY_MS", 5000),
        "failure_grace_ms": ("SHARD_FAILURE_GRACE_MS", 30000),
    }
    settings = {name: int(os.environ.get(variable, default)) for name, (variable, default) in fields.items()}
    if any(value < 0 for value in settings.values()):
        raise ValueError("shard settings must be nonnegative")
    auto_balance = os.environ.get("SHARD_AUTO_BALANCE", "false")
    if auto_balance not in ("true", "false"):
        raise ValueError("SHARD_AUTO_BALANCE must be true or false")
    settings["auto_balance"] = auto_balance == "true"
    return settings


def shard_boundaries():
    boundaries = json.loads(os.environ.get("SHARD_BOUNDARIES", DEFAULT_BOUNDARIES))
    if not isinstance(boundaries, dict) or set(boundaries) != set(COLLECTIONS):
        raise ValueError("SHARD_BOUNDARIES must configure users, orders and products")
    maximum = shard_settings()["max_groups_per_collection"]
    for collection, keys in boundaries.items():
        if not isinstance(keys, list) or any(not isinstance(key, str) or not key or '\0' in key for key in keys):
            raise ValueError(f"invalid boundaries for {collection}")
        if keys != sorted(set(keys)) or (maximum > 0 and len(keys) + 1 > maximum):
            raise ValueError(f"boundaries for {collection} must be sorted, unique and within the shard limit")
    return boundaries


def desired_layout(peers, namespace):
    pools = []
    for pool in range(3):
        replicas = {}
        for ordinal in range(pool * 3, pool * 3 + 3):
            name = f"olpc-data-{ordinal}"
            peer = peers[name]
            replicas[peer] = {"addr": f"/dns4/{name}.olpc-data.{namespace}.svc.cluster.local/tcp/4001/p2p/{peer}"}
        pools.append(replicas)
    return {"groups": {"tasks": pools[0], **dict(zip(COLLECTIONS, pools))}}


def prepare(options):
    directory = pathlib.Path(options.state_dir)
    peers = dict(line.split() for line in (directory / "peers.txt").read_text().splitlines())
    desired = desired_layout(peers, options.namespace)
    exists = subprocess.check_output([
        "kubectl", "-n", options.namespace, "get", "statefulset", "olpc-meta",
        "--ignore-not-found", "-o", "name",
    ], text=True).strip()
    record = metadata_request(options.namespace, options.cluster) if exists else None
    layout = desired if record is None else record["layout"]
    if layout["groups"]["tasks"] != desired["groups"]["tasks"]:
        raise ValueError("tasks identities/addresses differ; the control group cannot be moved")
    if set(layout["groups"]) != {"tasks", *COLLECTIONS}:
        raise ValueError("registered collections differ from the Kubernetes configuration")
    if record is not None:
        print("Preserving registered bootstrap layout; replica changes use /shards/move.")
    (directory / "layout.json").write_text(json.dumps(layout, indent=2))
    (directory / "desired-layout.json").write_text(json.dumps(desired, indent=2))


def configure(options):
    settings = shard_settings()
    deadline = time.monotonic() + options.timeout
    last_error = "waiting for the upgraded metadata leader"
    while time.monotonic() < deadline:
        try:
            record = metadata_request(options.namespace, options.cluster)
            if record is None:
                print("New cluster; data nodes will register the configured shard settings.")
                return
            if record["settings"] == settings:
                print("Metadata shard settings already match the deployment.")
                return
            update = {name: record[name] for name in ("layout", "topology", "config")}
            update.update(expected_version=record["version"], settings=settings)
            metadata_request(options.namespace, options.cluster, update)
            print("Updated metadata shard settings after the metadata rollout.")
            return
        except subprocess.CalledProcessError as error:
            if error.returncode not in (409, 429, 500, 502, 503, 504):
                raise
            last_error = error.stderr or str(error)
        except (OSError, TimeoutError, subprocess.TimeoutExpired) as error:
            last_error = str(error)
        time.sleep(2)
    raise SystemExit(f"Metadata settings update timed out: {last_error}")


def topology(namespace):
    response = request(namespace, "olpc-data-0", "/shards/topology")
    if not response.get("ok") or response.get("topology") is None:
        raise ValueError(f"topology is not ready: {response}")
    return response["topology"]


def next_operation(current, desired, boundaries, pin_replicas=True):
    if current["migrations"] or current["pending_cleanup"]:
        return None
    known = dict(current["placement_nodes"])
    if any(peer not in known for replicas in desired["groups"].values() for peer in replicas):
        return None
    for collection in COLLECTIONS:
        replicas = desired["groups"][collection]
        for group_id, group in current["groups"].items():
            configured = group_id == collection or group["start"] in boundaries[collection]
            if pin_replicas and configured and group["collection"] == collection and set(group["replicas"]) != set(replicas):
                return "/shards/move", {"group_id": group_id, "target_nodes": list(replicas)}
        for boundary in boundaries[collection]:
            parts = [(group_id, group) for group_id, group in current["groups"].items() if group["collection"] == collection]
            if any(group["start"] == boundary for _, group in parts):
                continue
            source = next(group_id for group_id, group in parts if
                          (group["start"] is None or group["start"] < boundary) and
                          (group["end"] is None or boundary < group["end"]))
            return "/shards/split", {"group_id": source, "key": boundary, "target_replicas": list(replicas)}
    return ()


def reconcile(options):
    desired = json.loads(pathlib.Path(options.state_dir, "desired-layout.json").read_text())
    boundaries = shard_boundaries()
    deadline = time.monotonic() + options.timeout
    last_error = "waiting for node discovery and committed topology"
    while time.monotonic() < deadline:
        try:
            current = topology(options.namespace)
            operation = next_operation(current, desired, boundaries, pin_replicas=not shard_settings()["auto_balance"])
            if operation == ():
                record = metadata_request(options.namespace, options.cluster)
                if record is None or record["topology"] != current:
                    time.sleep(2)
                    continue
                print(f"Configured 3 business collections on 3 replica pools; topology version={current['version']}.")
                return
            if operation:
                path, body = operation
                body.update(wait=True, wait_timeout_ms=45000)
                response = request(options.namespace, "olpc-data-0", path, body, timeout=55)
                if not response.get("ok"):
                    raise ValueError(str(response))
                print(f"{path}: group={body['group_id']}; completed={response.get('completed')}", flush=True)
        except (ValueError, OSError, subprocess.SubprocessError) as error:
            last_error = getattr(error, "stderr", None) or str(error)
        time.sleep(2)
    raise SystemExit(f"Shard reconciliation timed out: {last_error}")


def main():
    parser = argparse.ArgumentParser(description="Configure Kubernetes replica pools and range shards without replacing stored layouts")
    parser.add_argument("mode", choices=("validate", "prepare", "configure", "reconcile"))
    parser.add_argument("--namespace", default="olpc-clusters")
    parser.add_argument("--cluster", default="shop")
    parser.add_argument("--state-dir", default="/tmp/olpc-k8s-clusters/olpc-clusters")
    parser.add_argument("--timeout", type=int, default=600)
    options = parser.parse_args()
    if not re.fullmatch(r"[A-Za-z0-9_-]+", options.cluster):
        parser.error("invalid cluster id")
    shard_settings()
    shard_boundaries()
    if options.mode == "prepare":
        prepare(options)
    elif options.mode == "configure":
        configure(options)
    elif options.mode == "reconcile":
        reconcile(options)


if __name__ == "__main__":
    main()
