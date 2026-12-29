#!/usr/bin/env bash
set -euo pipefail
umask 077

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
NS="${NS:-olpc-clusters}"
IMAGE="${IMAGE:-openraft-libp2p-cluster}"
TAG="${TAG:-0.1}"
LOAD_MODE="${LOAD_MODE:-auto}"
STATE_DIR="${STATE_DIR:-/tmp/olpc-k8s-clusters/$NS}"
TIMEOUT="${TIMEOUT:-600s}"
METADATA_CLUSTER="${METADATA_CLUSTER:-shop}"

for dependency in docker kubectl python3; do
  command -v "$dependency" >/dev/null
done
kubectl cluster-info >/dev/null
if [[ "${SKIP_BUILD:-0}" != 1 ]]; then
  IMAGE="$IMAGE" TAG="$TAG" "$SCRIPT_DIR/build-docker.sh"
fi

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
kubectl create namespace "$NS" --dry-run=client -o yaml | kubectl apply -f -
for role in meta data; do
  kubectl -n "$NS" get secret "olpc-${role}-keys" --ignore-not-found -o json >"$STATE_DIR/${role}-secret.json"
  if [[ -s "$STATE_DIR/${role}-secret.json" ]]; then
    python3 - "$STATE_DIR/${role}-secret.json" "$STATE_DIR/keys" "$role" <<'PY'
import base64
import json
import pathlib
import sys

secret_file, key_directory, role = sys.argv[1:]
secret = json.loads(pathlib.Path(secret_file).read_text())["data"]
for ordinal in range(3):
    name = f"olpc-{role}-{ordinal}.key"
    pathlib.Path(key_directory, name).write_bytes(base64.b64decode(secret[name]))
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
    for ordinal in 0 1 2; do
      name="olpc-${role}-${ordinal}"
      peer_id="$(olpc-peer-id --key "/keys/${name}.key" --create)"
      printf "%s %s\n" "$name" "$peer_id"
    done
  done
' >"$STATE_DIR/peers.txt"

for role in meta data; do
  secret_args=()
  for ordinal in 0 1 2; do
    name="olpc-${role}-${ordinal}.key"
    secret_args+=(--from-file="$name=$STATE_DIR/keys/$name")
  done
  kubectl -n "$NS" create secret generic "olpc-${role}-keys" "${secret_args[@]}" \
    --dry-run=client -o yaml | kubectl apply -f -
done

python3 - "$STATE_DIR" "$NS" <<'PY'
import json
import pathlib
import sys

directory = pathlib.Path(sys.argv[1])
namespace = sys.argv[2]
peers = dict(line.split() for line in (directory / "peers.txt").read_text().splitlines())
replicas = {
    peers[name]: {"addr": f"/dns4/{name}.olpc-data.{namespace}.svc.cluster.local/tcp/4001/p2p/{peers[name]}"}
    for name in (f"olpc-data-{ordinal}" for ordinal in range(3))
}
(directory / "layout.json").write_text(json.dumps({
    "groups": {group: replicas for group in ("tasks", "users", "orders", "products")}
}, indent=2))
peer = peers["olpc-meta-0"]
(directory / "bootstrap.txt").write_text(
    f"{peer}=/dns4/olpc-meta-0.olpc-meta.{namespace}.svc.cluster.local/tcp/4001/p2p/{peer}"
)
(directory / "metadata-nodes.txt").write_text(" ".join(
    f"{peers[name]}=/dns4/{name}.olpc-meta.{namespace}.svc.cluster.local/tcp/4001/p2p/{peers[name]}"
    for name in (f"olpc-meta-{ordinal}" for ordinal in range(3))
))
PY
kubectl -n "$NS" create configmap olpc-clusters-config \
  --from-file=entrypoint.sh="$ROOT_DIR/k8s/clusters-entrypoint.sh" \
  --from-file=layout.json="$STATE_DIR/layout.json" \
  --from-literal=META_BOOTSTRAP="$(cat "$STATE_DIR/bootstrap.txt")" \
  --from-literal=META_NODES="$(cat "$STATE_DIR/metadata-nodes.txt")" \
  --from-literal=METADATA_CLUSTER="$METADATA_CLUSTER" \
  --from-literal=RUST_LOG="${RUST_LOG:-warn,openraft_libp2p_cluster::metadata=info}" \
  --from-literal=TOKIO_WORKER_THREADS=2 --from-literal=RAYON_NUM_THREADS=2 \
  --dry-run=client -o yaml | kubectl apply -f -

kubectl -n "$NS" create --dry-run=client -f "$ROOT_DIR/k8s/metadata-business.yaml" \
  -o yaml | sed "s|image: openraft-libp2p-cluster:0.1|image: ${IMAGE}:${TAG}|g" | kubectl -n "$NS" apply -f -
kubectl -n "$NS" rollout status statefulset/olpc-meta --timeout="$TIMEOUT"
kubectl -n "$NS" rollout status statefulset/olpc-data --timeout="$TIMEOUT"
echo "Deployed 3 metadata nodes and 3 data nodes in $NS."
echo "Inspect: kubectl -n $NS get pods,pvc,pdb"
echo "API: kubectl -n $NS port-forward svc/olpc-api 3000:3000"
