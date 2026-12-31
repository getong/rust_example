#!/usr/bin/env bash
set -Eeuo pipefail
umask 077

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
NS="${NS:-olpc-clusters}"
IMAGE="${IMAGE:-openraft-libp2p-cluster}"
TAG="${TAG:-0.1}"
LOAD_MODE="${LOAD_MODE:-auto}"
STATE_DIR="${STATE_DIR:-/tmp/olpc-k8s-clusters/$NS}"
TIMEOUT="${TIMEOUT:-600s}"
META_TIMEOUT="${META_TIMEOUT:-$TIMEOUT}"
DATA_TIMEOUT="${DATA_TIMEOUT:-$TIMEOUT}"
CONTROL_TIMEOUT="${CONTROL_TIMEOUT:-600}"
REQUEST_TIMEOUT="${REQUEST_TIMEOUT:-30s}"
DIAGNOSTIC_REQUEST_TIMEOUT="${DIAGNOSTIC_REQUEST_TIMEOUT:-5s}"
METADATA_CLUSTER="${METADATA_CLUSTER:-shop}"
stage=preflight
diagnostic_selector='app in (olpc-meta,olpc-data)'
namespace_ready=0

kubectl() {
  command kubectl --request-timeout="$REQUEST_TIMEOUT" "$@"
}

diagnostic_command() {
  local output="$1"
  shift
  if ! command kubectl --request-timeout="$DIAGNOSTIC_REQUEST_TIMEOUT" -n "$NS" "$@" >"$output" 2>&1; then
    echo "Diagnostic command failed; continuing: kubectl $*" >&2
  fi
  tail -n 80 "$output" >&2
}

collect_diagnostics() {
  local directory pod_names pod
  directory="$STATE_DIR/diagnostics/$(date -u +%Y%m%dT%H%M%SZ)-$$"
  if ! mkdir -p "$directory"; then
    echo "Cannot create diagnostic directory: $directory" >&2
    return 0
  fi
  echo "Collecting diagnostics in $directory (each Kubernetes request: $DIAGNOSTIC_REQUEST_TIMEOUT)." >&2
  diagnostic_command "$directory/statefulsets.txt" get statefulsets -o wide
  diagnostic_command "$directory/pods.txt" get pods -l "$diagnostic_selector" -o wide
  diagnostic_command "$directory/pvc.txt" get pvc
  diagnostic_command "$directory/events.txt" get events --sort-by=.metadata.creationTimestamp
  if command kubectl --request-timeout="$DIAGNOSTIC_REQUEST_TIMEOUT" -n "$NS" \
    get pods -l "$diagnostic_selector" -o json >"$directory/pods.json" 2>"$directory/pods-error.txt"; then
    pod_names="$(python3 - "$directory/pods.json" <<'PY'
import json
import pathlib
import sys

pods = json.loads(pathlib.Path(sys.argv[1]).read_text())["items"]
def ready(pod):
    return any(condition.get("type") == "Ready" and condition.get("status") == "True"
               for condition in pod.get("status", {}).get("conditions", []))
for pod in sorted(pods, key=lambda pod: (ready(pod), pod["metadata"]["name"]))[:3]:
    print(pod["metadata"]["name"])
PY
    )" || pod_names=""
    for pod in $pod_names; do
      diagnostic_command "$directory/$pod.describe.txt" describe pod "$pod"
      diagnostic_command "$directory/$pod.log" logs "$pod" -c node \
        --tail=100 --limit-bytes=16384 --timestamps --pod-running-timeout=5s
      diagnostic_command "$directory/$pod.previous.log" logs "$pod" -c node --previous \
        --tail=100 --limit-bytes=16384 --timestamps --pod-running-timeout=5s
    done
  else
    cat "$directory/pods-error.txt" >&2
  fi
  echo "Diagnostics saved: $directory" >&2
}

handle_error() {
  local status="$1" line="$2"
  trap - ERR EXIT
  if (( BASH_SUBSHELL > 0 )); then
    exit "$status"
  fi
  set +e
  echo "Deployment failed: stage=$stage namespace=$NS line=$line exit=$status" >&2
  if [[ "$namespace_ready" == 1 ]]; then
    collect_diagnostics
  fi
  echo "Deployment stopped; existing resources, identity Secrets and PVCs are preserved." >&2
  exit "$status"
}

handle_exit() {
  if (( $1 != 0 )); then
    handle_error "$1" "$2"
  fi
}

trap 'handle_error "$?" "$LINENO"' ERR
trap 'handle_exit "$?" "$LINENO"' EXIT

for setting in TIMEOUT META_TIMEOUT DATA_TIMEOUT REQUEST_TIMEOUT DIAGNOSTIC_REQUEST_TIMEOUT; do
  value="${!setting}"
  if [[ ! "$value" =~ ^([0-9]+([.][0-9]+)?(h|m|s))+$ || ! "$value" =~ [1-9] ]]; then
    echo "$setting must be a positive duration, for example 600s, 20m or 1h30m (got: $value)." >&2
    exit 2
  fi
done
if [[ ! "$CONTROL_TIMEOUT" =~ ^[1-9][0-9]*$ ]]; then
  echo "CONTROL_TIMEOUT must be a positive number of seconds (got: $CONTROL_TIMEOUT)." >&2
  exit 2
fi
export SHARD_SPLIT_KEYS="${SHARD_SPLIT_KEYS:-0}"
export SHARD_SPLIT_BYTES="${SHARD_SPLIT_BYTES:-536870912}"
export SHARD_MAX_GROUPS_PER_COLLECTION="${SHARD_MAX_GROUPS_PER_COLLECTION:-0}"
export SHARD_MIGRATION_COOLDOWN_MS="${SHARD_MIGRATION_COOLDOWN_MS:-15000}"
export SHARD_NODE_STABILITY_MS="${SHARD_NODE_STABILITY_MS:-5000}"
export SHARD_FAILURE_GRACE_MS="${SHARD_FAILURE_GRACE_MS:-30000}"
export SHARD_AUTO_BALANCE="${SHARD_AUTO_BALANCE:-false}"
if [[ -z "${SHARD_BOUNDARIES:-}" ]]; then
  SHARD_BOUNDARIES='{"users":["m"],"orders":["m"],"products":["m"]}'
fi
export SHARD_BOUNDARIES
for dependency in docker kubectl python3 openssl; do
  if ! type -P "$dependency" >/dev/null; then
    echo "Missing required command: $dependency" >&2
    exit 127
  fi
done
python3 "$SCRIPT_DIR/k8s_shards.py" validate --cluster "$METADATA_CLUSTER"
kubectl cluster-info >/dev/null
if [[ "${SKIP_BUILD:-0}" != 1 ]]; then
  stage=build-image
  IMAGE="$IMAGE" TAG="$TAG" "$SCRIPT_DIR/build-docker.sh"
fi

stage=load-image
if [[ "$LOAD_MODE" == auto ]]; then
  case "$(kubectl config current-context)" in
    docker-desktop) LOAD_MODE=docker-desktop ;;
    kind-*) LOAD_MODE=kind ;;
    minikube) LOAD_MODE=minikube ;;
    *) LOAD_MODE=none ;;
  esac
fi
case "$LOAD_MODE" in
  docker-desktop)
    for node in $(kubectl get nodes -o jsonpath='{.items[*].metadata.name}'); do
      if docker inspect "$node" >/dev/null 2>&1; then
        docker image save "${IMAGE}:${TAG}" | docker exec -i "$node" ctr -n k8s.io images import - >/dev/null
      elif [[ "$node" != docker-desktop ]]; then
        echo "Cannot import image into $node; set LOAD_MODE=none with a registry image." >&2
        exit 1
      fi
    done
    ;;
  kind) kind load docker-image "${IMAGE}:${TAG}" --name "${KIND_CLUSTER:-$(kubectl config current-context | sed 's/^kind-//')}" ;;
  minikube) minikube image load "${IMAGE}:${TAG}" ;;
  none) ;;
  *) echo "Unknown LOAD_MODE: $LOAD_MODE" >&2; exit 1 ;;
esac

mkdir -p "$STATE_DIR/keys"
stage=prepare-identities
kubectl create namespace "$NS" --dry-run=client -o yaml | kubectl apply -f -
namespace_ready=1
for role in meta data; do
  kubectl -n "$NS" get secret "olpc-${role}-keys" --ignore-not-found -o json >"$STATE_DIR/${role}-secret.json"
  if [[ -s "$STATE_DIR/${role}-secret.json" ]]; then
    python3 - "$STATE_DIR/${role}-secret.json" "$STATE_DIR/keys" "$role" "$NS" <<'PY'
import base64
import json
import pathlib
import subprocess
import sys

secret_file, key_directory, role, namespace = sys.argv[1:]
secret = json.loads(pathlib.Path(secret_file).read_text())["data"]
for ordinal in range(3 if role == "meta" else 9):
    name = f"olpc-{role}-{ordinal}.key"
    if name in secret:
        pathlib.Path(key_directory, name).write_bytes(base64.b64decode(secret[name]))
    else:
        volume = f"data-olpc-{role}-{ordinal}"
        existing = subprocess.check_output([
            "kubectl", "-n", namespace, "get", "pvc", volume, "--ignore-not-found", "-o", "name"
        ], text=True).strip()
        if existing:
            raise SystemExit(f"Missing identity {name} for existing PVC {volume}; restore the original Secret.")
PY
  else
    if [[ -n "$(kubectl -n "$NS" get pvc -o name)" ]]; then
      echo "Missing olpc-${role}-keys while PVCs exist; restore the original identity Secret." >&2
      exit 1
    fi
  fi
done

docker run --rm -v "$STATE_DIR/keys:/keys" --entrypoint /bin/bash "${IMAGE}:${TAG}" -ceu '
  umask 077
  for role in meta data; do
    count=3
    if [[ "$role" == data ]]; then count=9; fi
    for ((ordinal=0; ordinal<count; ordinal++)); do
      name="olpc-${role}-${ordinal}"
      peer_id="$(olpc-peer-id --key "/keys/${name}.key" --create)"
      printf "%s %s\n" "$name" "$peer_id"
    done
  done
' >"$STATE_DIR/peers.txt"

for role in meta data; do
  secret_args=()
  count=3
  if [[ "$role" == data ]]; then count=9; fi
  for ((ordinal=0; ordinal<count; ordinal++)); do
    name="olpc-${role}-${ordinal}.key"
    secret_args+=(--from-file="$name=$STATE_DIR/keys/$name")
  done
  kubectl -n "$NS" create secret generic "olpc-${role}-keys" "${secret_args[@]}" \
    --dry-run=client -o yaml | kubectl apply -f -
done

python3 - "$STATE_DIR" "$NS" <<'PY'
import pathlib
import sys

directory = pathlib.Path(sys.argv[1])
namespace = sys.argv[2]
peers = dict(line.split() for line in (directory / "peers.txt").read_text().splitlines())
peer = peers["olpc-meta-0"]
(directory / "bootstrap.txt").write_text(
    f"{peer}=/dns4/olpc-meta-0.olpc-meta.{namespace}.svc.cluster.local/tcp/4001/p2p/{peer}"
)
(directory / "metadata-nodes.txt").write_text(" ".join(
    f"{peers[name]}=/dns4/{name}.olpc-meta.{namespace}.svc.cluster.local/tcp/4001/p2p/{peers[name]}"
    for name in (f"olpc-meta-{ordinal}" for ordinal in range(3))
))
PY
stage=prepare-http-security
python3 "$SCRIPT_DIR/k8s_http.py" --namespace "$NS" --directory "$STATE_DIR/http-security"
export OLPC_HTTP_TOKEN_FILE="$STATE_DIR/http-security/client.token"
export OLPC_HTTP_CA_FILE="$STATE_DIR/http-security/ca.crt"
stage=prepare-bootstrap-layout
OLPC_K8S_ALLOW_LEGACY_HTTP=1 python3 "$SCRIPT_DIR/k8s_shards.py" prepare --namespace "$NS" --cluster "$METADATA_CLUSTER" --state-dir "$STATE_DIR"
stage=apply-config
kubectl -n "$NS" create configmap olpc-clusters-config \
  --from-file=entrypoint.sh="$ROOT_DIR/k8s/clusters-entrypoint.sh" \
  --from-file=layout.json="$STATE_DIR/layout.json" \
  --from-literal=META_BOOTSTRAP="$(cat "$STATE_DIR/bootstrap.txt")" \
  --from-literal=META_NODES="$(cat "$STATE_DIR/metadata-nodes.txt")" \
  --from-literal=METADATA_CLUSTER="$METADATA_CLUSTER" \
  --from-literal=SHARD_SPLIT_KEYS="$SHARD_SPLIT_KEYS" \
  --from-literal=SHARD_SPLIT_BYTES="$SHARD_SPLIT_BYTES" \
  --from-literal=SHARD_MAX_GROUPS_PER_COLLECTION="$SHARD_MAX_GROUPS_PER_COLLECTION" \
  --from-literal=SHARD_MIGRATION_COOLDOWN_MS="$SHARD_MIGRATION_COOLDOWN_MS" \
  --from-literal=SHARD_NODE_STABILITY_MS="$SHARD_NODE_STABILITY_MS" \
  --from-literal=SHARD_FAILURE_GRACE_MS="$SHARD_FAILURE_GRACE_MS" \
  --from-literal=SHARD_AUTO_BALANCE="$SHARD_AUTO_BALANCE" \
  --from-literal=SHARD_BOUNDARIES="$SHARD_BOUNDARIES" \
  --from-literal=RUST_LOG="${RUST_LOG:-warn,openraft_libp2p_cluster::metadata=info}" \
  --from-literal=TOKIO_WORKER_THREADS=2 --from-literal=RAYON_NUM_THREADS=2 \
  --dry-run=client -o yaml | kubectl apply -f -

config_checksum="$(kubectl -n "$NS" get configmap olpc-clusters-config -o json | python3 -c 'import hashlib,json,sys; print(hashlib.sha256(json.dumps(json.load(sys.stdin)["data"], sort_keys=True).encode()).hexdigest())')"
image_checksum="$(docker image inspect "${IMAGE}:${TAG}" --format '{{json .Config}} {{json .RootFS.Layers}} {{.Os}} {{.Architecture}}' | python3 -c 'import hashlib,sys; print(hashlib.sha256(sys.stdin.buffer.read()).hexdigest())')"
http_checksum="$(python3 - "$STATE_DIR/http-security" <<'PY'
import hashlib
import pathlib
import sys
directory = pathlib.Path(sys.argv[1])
print(hashlib.sha256(b"".join((directory / name).read_bytes() for name in ("credentials.json", "ca.crt", "tls.crt", "tls.key"))).hexdigest())
PY
)"
kubectl -n "$NS" create --dry-run=client -f "$ROOT_DIR/k8s/metadata-business.yaml" \
  -o yaml | sed -e "s|image: openraft-libp2p-cluster:0.1|image: ${IMAGE}:${TAG}|g" \
    -e "s|managed-by-k8s-run-clusters|${config_checksum}|g" \
    -e "s|managed-by-k8s-http|${http_checksum}|g" \
    -e "s|managed-by-k8s-image|${image_checksum}|g" >"$STATE_DIR/metadata-business.yaml"
kubectl -n "$NS" apply -f "$STATE_DIR/metadata-business.yaml" -l 'app!=olpc-data'
stage=rollout-metadata
diagnostic_selector=app=olpc-meta
echo "Waiting for metadata rollout (timeout: $META_TIMEOUT)."
kubectl -n "$NS" rollout status statefulset/olpc-meta --timeout="$META_TIMEOUT" --request-timeout="$META_TIMEOUT"
stage=configure-metadata
python3 "$SCRIPT_DIR/k8s_shards.py" configure --namespace "$NS" --cluster "$METADATA_CLUSTER" --state-dir "$STATE_DIR" --timeout "$CONTROL_TIMEOUT"
stage=apply-data
diagnostic_selector=app=olpc-data
kubectl -n "$NS" apply -f "$STATE_DIR/metadata-business.yaml" -l app=olpc-data
stage=rollout-data
echo "Waiting for data rollout (timeout: $DATA_TIMEOUT)."
kubectl -n "$NS" rollout status statefulset/olpc-data --timeout="$DATA_TIMEOUT" --request-timeout="$DATA_TIMEOUT"
stage=reconcile-shards
python3 "$SCRIPT_DIR/k8s_shards.py" reconcile --namespace "$NS" --cluster "$METADATA_CLUSTER" --state-dir "$STATE_DIR" --timeout "$CONTROL_TIMEOUT"
echo "Deployed 3 metadata nodes and 9 data nodes (3 business replica pools) in $NS."
echo "Inspect: kubectl -n $NS get pods,pvc,pdb"
echo "API (HTTPS): kubectl -n $NS port-forward svc/olpc-api 3000:3000"
echo "Client files: OLPC_HTTP_TOKEN_FILE=$OLPC_HTTP_TOKEN_FILE OLPC_HTTP_CA_FILE=$OLPC_HTTP_CA_FILE"
