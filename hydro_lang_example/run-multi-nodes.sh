#!/usr/bin/env bash

set -Eeuo pipefail

readonly SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
readonly DEFAULT_NODE_COUNT=3
readonly DEFAULT_LOG_DIR="$SCRIPT_DIR/logs/hydro-nodes"

node_count="${HYDRO_NODE_COUNT:-$DEFAULT_NODE_COUNT}"
log_dir="${HYDRO_LOG_DIR:-$DEFAULT_LOG_DIR}"
release_build=0
pids=()

usage() {
  cat <<'USAGE'
Usage: ./run-multi-nodes.sh [options]

Start multiple local Hydro node processes in parallel.

Options:
  -n, --nodes COUNT   Number of node processes (default: 3)
  -l, --log-dir DIR  Directory for per-node logs
      --release       Build and run the release binary
  -h, --help          Show this help

Environment:
  HYDRO_NODE_COUNT   Default node count when --nodes is omitted
  HYDRO_LOG_DIR      Default log directory when --log-dir is omitted
USAGE
}

die() {
  echo "run-multi-nodes.sh: $*" >&2
  exit 2
}

while (($# > 0)); do
  case "$1" in
    -n|--nodes)
      (($# >= 2)) || die "$1 requires a value"
      node_count="$2"
      shift 2
      ;;
    -l|--log-dir)
      (($# >= 2)) || die "$1 requires a value"
      log_dir="$2"
      shift 2
      ;;
    --release)
      release_build=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      die "unknown option: $1"
      ;;
  esac
done

[[ "$node_count" =~ ^[1-9][0-9]*$ ]] || die "node count must be a positive integer"
command -v cargo >/dev/null 2>&1 || die "cargo was not found in PATH"

if ((release_build)); then
  binary="$SCRIPT_DIR/target/release/hydro_lang_example"
else
  binary="$SCRIPT_DIR/target/debug/hydro_lang_example"
fi

mkdir -p "$log_dir"

echo "building Hydro node binary"
if ((release_build)); then
  (cd "$SCRIPT_DIR" && env -u RUSTC_WRAPPER CARGO_TARGET_DIR=target cargo build --release)
else
  (cd "$SCRIPT_DIR" && env -u RUSTC_WRAPPER CARGO_TARGET_DIR=target cargo build)
fi

cleanup() {
  local pid
  for pid in "${pids[@]}"; do
    kill "$pid" 2>/dev/null || true
  done
}

trap cleanup INT TERM
trap cleanup EXIT

echo "starting $node_count Hydro nodes"
for ((node_id = 0; node_id < node_count; node_id++)); do
  node_name="hydro-node-$node_id"
  node_log="$log_dir/$node_name.log"

  (
    cd "$SCRIPT_DIR"
    export CARGO_MANIFEST_DIR="$SCRIPT_DIR"
    export CARGO_TARGET_DIR="$SCRIPT_DIR/target/nodes/$node_id"
    unset RUSTC_WRAPPER
    export HYDRO_NODE_ID="$node_id"
    export HYDRO_NODE_COUNT="$node_count"
    exec "$binary"
  ) > >(sed -u "s/^/[$node_name] /" | tee "$node_log") 2>&1 &
  pids+=("$!")
done

exit_code=0
for pid in "${pids[@]}"; do
  if ! wait "$pid"; then
    exit_code=1
  fi
done

trap - INT TERM EXIT
echo "all Hydro nodes exited with status $exit_code"
exit "$exit_code"
