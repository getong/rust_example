#!/usr/bin/env python3
"""Concurrent, range-aware CRUD workload which leaves most generated rows stored."""
import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor, as_completed
import json
from pathlib import Path
import threading
import time
import urllib.error
import urllib.request
import uuid


class Client:
    def __init__(self, nodes, timeout=20, retries=5):
        self.nodes = nodes
        self.timeout = timeout
        self.retries = retries
        self.counts = Counter()
        self.lock = threading.Lock()

    def request(self, path, body=None, offset=0):
        last_error = None
        for attempt in range(self.retries + 1):
            node = self.nodes[(offset + attempt) % len(self.nodes)]
            query = urllib.request.Request(
                node.rstrip("/") + path,
                data=None if body is None else json.dumps(body).encode(),
                headers={"Content-Type": "application/json"},
            )
            try:
                with urllib.request.urlopen(query, timeout=self.timeout) as response:
                    result = json.load(response)
                if result.get("ok") is False:
                    if path != "/delete" or result.get("error"):
                        raise ValueError(f"{path}: {result}")
                    absent = self.request("/read", body, offset + 1)
                    if absent.get("found"):
                        raise ValueError(f"delete did not remove {body['key']!r}")
                with self.lock:
                    self.counts[path] += 1
                return result
            except (OSError, ValueError) as error:
                if isinstance(error, urllib.error.HTTPError) and 400 <= error.code < 500:
                    raise RuntimeError(f"{path} rejected: HTTP {error.code}") from error
                last_error = error
                if attempt < self.retries:
                    with self.lock:
                        self.counts["retries"] += 1
                    time.sleep(min(0.1 * 2 ** attempt, 2))
        raise RuntimeError(f"{path} failed after retries: {last_error}") from last_error


def key_prefix(start, end, run_id):
    base = start or ""
    for padding in range(len(end or "") + 2):
        prefix = base + "\0" * padding + f"bulk:{run_id}:"
        if end is None or prefix + "9999999999" < end:
            return prefix
    raise ValueError(f"range [{start!r}, {end!r}) cannot hold the generated keys")


def plan(topology, collections, rows, run_id):
    shards = []
    for group_id, group in sorted(topology["groups"].items()):
        if group["collection"] in collections:
            shards.append({
                "group_id": group_id, "collection": group["collection"],
                "prefix": key_prefix(group["start"], group["end"], run_id),
                "start": group["start"], "end": group["end"],
                "created": rows,
            })
    missing = set(collections) - {shard["collection"] for shard in shards}
    if missing:
        raise ValueError(f"collections absent from topology: {sorted(missing)}")
    return shards


def value_for(shard, ordinal, revision, payload_bytes):
    return json.dumps({
        "collection": shard["collection"], "initial_shard": shard["group_id"],
        "ordinal": ordinal, "revision": revision, "payload": "x" * payload_bytes,
    }, separators=(",", ":"))


def check_read(client, body, expected, offset):
    response = client.request("/read", body, offset)
    if response.get("found") != (expected is not None) or response.get("value") != expected:
        raise ValueError(f"read mismatch for {body['group_id']}/{body['key']!r}: {response}")


def run_workload(client, shards, rows, concurrency, delete_every, payload_bytes):
    stopped = threading.Event()
    total = len(shards) * rows
    progress_lock = threading.Lock()
    completed = [0]

    def progress(verify):
        with progress_lock:
            completed[0] += 1
            if completed[0] % 1000 == 0:
                print(f"{'verify' if verify else 'CRUD'}: {completed[0]}/{total}", flush=True)

    def worker(worker_id, verify):
        for index in range(worker_id, total, concurrency):
            if stopped.is_set():
                return
            shard = shards[index // rows]
            ordinal = index % rows
            deleted = (ordinal + 1) % delete_every == 0
            body = {"group_id": shard["collection"], "key": f"{shard['prefix']}{ordinal:010d}"}
            updated = value_for(shard, ordinal, 2, payload_bytes)
            if verify:
                check_read(client, body, None if deleted else updated, index + 5)
                progress(verify)
                continue
            initial = value_for(shard, ordinal, 1, payload_bytes)
            client.request("/write", {**body, "value": initial}, index)
            check_read(client, body, initial, index + 1)
            client.request("/update", {**body, "value": updated}, index + 2)
            check_read(client, body, updated, index + 3)
            if deleted:
                client.request("/delete", body, index + 4)
                check_read(client, body, None, index + 5)
            progress(verify)

    with ThreadPoolExecutor(max_workers=concurrency) as pool:
        for verify in (False, True):
            started = time.monotonic()
            completed[0] = 0
            futures = [pool.submit(worker, worker_id, verify) for worker_id in range(concurrency)]
            try:
                for future in as_completed(futures):
                    future.result()
            except BaseException:
                stopped.set()
                raise
            print(f"{'verify' if verify else 'CRUD'}: {total} rows in {time.monotonic() - started:.1f}s", flush=True)
    return total - len(shards) * (rows // delete_every)


def parse_args(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    target = parser.add_mutually_exclusive_group(required=True)
    target.add_argument("--node", action="append", help="HTTP base URL; repeat to spread requests across nodes")
    target.add_argument("--namespace", help="Kubernetes namespace; use the existing kubectl context")
    parser.add_argument("--collections", nargs="+", default=["users", "orders", "products"])
    parser.add_argument("--rows-per-shard", type=int, default=5000)
    parser.add_argument("--concurrency", type=int, default=24)
    parser.add_argument("--delete-every", type=int, default=10)
    parser.add_argument("--payload-bytes", type=int, default=128)
    parser.add_argument("--timeout", type=float, default=20)
    parser.add_argument("--retries", type=int, default=5)
    parser.add_argument("--report", type=Path)
    parser.add_argument("--dry-run", action="store_true")
    options = parser.parse_args(argv)
    if not 1 <= options.rows_per_shard <= 1_000_000_000:
        parser.error("--rows-per-shard must be between 1 and 1000000000")
    if not 1 <= options.concurrency <= 256:
        parser.error("--concurrency must be between 1 and 256")
    if options.delete_every < 3 or options.rows_per_shard < options.delete_every:
        parser.error("require 3 <= --delete-every <= --rows-per-shard to exercise deletion and retain a majority")
    if not 0 <= options.payload_bytes <= 65536 or options.timeout <= 0 or options.retries < 0:
        parser.error("invalid payload size, timeout or retries")
    return options


def main():
    options = parse_args()
    if options.namespace:
        from k8s_shards import api_url
        proxy = api_url()
        nodes = [f"{proxy}/api/v1/namespaces/{options.namespace}/pods/olpc-data-{ordinal}:3000/proxy" for ordinal in range(9)]
    else:
        nodes = options.node
    client = Client(nodes, options.timeout, options.retries)
    topology = client.request("/shards/topology")["topology"]
    if not topology:
        raise ValueError("committed shard topology is unavailable")
    run_id = uuid.uuid4().hex
    shards = plan(topology, options.collections, options.rows_per_shard, run_id)
    summary = {
        "run_id": run_id, "topology_version": topology["version"],
        "rows_per_shard": options.rows_per_shard, "concurrency": options.concurrency,
        "delete_every": options.delete_every, "shards": shards,
        "created": len(shards) * options.rows_per_shard,
        "deleted": len(shards) * (options.rows_per_shard // options.delete_every),
        "status": "planned",
    }
    summary["retained"] = summary["created"] - summary["deleted"]
    print(json.dumps(summary, ensure_ascii=True, indent=2), flush=True)
    started = time.monotonic()
    try:
        if not options.dry_run:
            run_workload(client, shards, options.rows_per_shard, options.concurrency, options.delete_every, options.payload_bytes)
            summary["status"] = "verified"
    except BaseException as error:
        summary["status"] = "failed"
        summary["error"] = str(error)
        raise
    finally:
        summary["elapsed_seconds"] = round(time.monotonic() - started, 3)
        summary["requests"] = dict(client.counts)
        if options.report:
            options.report.write_text(json.dumps(summary, ensure_ascii=True, indent=2) + "\n")
    print(f"{summary['status']}: created={summary['created']}, deleted={summary['deleted']}, retained={summary['retained']}")


if __name__ == "__main__":
    main()
