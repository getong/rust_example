#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
BINARY_DIR="${BINARY_DIR:-$ROOT_DIR/../target/debug}"
SHARD_DB_ROOT="${SHARD_DB_ROOT:-/tmp/openraft-sharded-demo}"
P2P_BASE_PORT="${P2P_BASE_PORT:-4400}"
HTTP_BASE_PORT="${HTTP_BASE_PORT:-3400}"

for binary in openraft_libp2p_cluster olpc-peer-id; do
  if [[ ! -x "$BINARY_DIR/$binary" ]]; then
    echo "Missing $BINARY_DIR/$binary; run cargo build -p openraft_libp2p_cluster --bins" >&2
    exit 1
  fi
done

mkdir -p "$SHARD_DB_ROOT"
node_ids=()
for index in 1 2 3 4 5 6; do
  mkdir -p "$SHARD_DB_ROOT/node$index"
  node_ids+=("$("$BINARY_DIR/olpc-peer-id" --key "$SHARD_DB_ROOT/node$index/key" --create)")
done

layout="$SHARD_DB_ROOT/layout.json"
python3 - "$layout" "$P2P_BASE_PORT" "${node_ids[@]}" <<'PY'
import json
import sys

layout_path, port_base, *peers = sys.argv[1:]
replicas = [
    (peer, {"addr": f"/ip4/127.0.0.1/tcp/{int(port_base) + index}/p2p/{peer}"})
    for index, peer in enumerate(peers, 1)
]
with open(layout_path, "w") as output:
    json.dump({"groups": {
        "tasks": dict(replicas[:3]),
        "users": dict(replicas[:3]),
        "orders": dict(replicas[3:]),
        "products": dict(replicas[3:]),
    }}, output, indent=2)
PY

node_pids=()
cleanup() {
  for process_id in "${node_pids[@]}"; do
    kill "$process_id" 2>/dev/null || true
  done
  for process_id in "${node_pids[@]}"; do
    wait "$process_id" 2>/dev/null || true
  done
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

for index in 1 2 3 4 5 6; do
  "$BINARY_DIR/openraft_libp2p_cluster" \
    --id "${node_ids[$((index - 1))]}" \
    --key "$SHARD_DB_ROOT/node$index/key" \
    --db "$SHARD_DB_ROOT/node$index/db" \
    --listen "/ip4/127.0.0.1/tcp/$((P2P_BASE_PORT + index))" \
    --http "127.0.0.1:$((HTTP_BASE_PORT + index))" \
    --shard-layout "$layout" --disable-sqlite-cache --no-tokio-console \
    >"$SHARD_DB_ROOT/node$index/node.log" 2>&1 &
  node_pids+=("$!")
  echo "node$index: http://127.0.0.1:$((HTTP_BASE_PORT + index)) (log: $SHARD_DB_ROOT/node$index/node.log)"
done

echo "nodes 1-3 store users/tasks; nodes 4-6 store orders/products. Ctrl-C stops this demo."
wait "${node_pids[0]}"
