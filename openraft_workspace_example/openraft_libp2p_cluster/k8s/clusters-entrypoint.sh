#!/usr/bin/env bash
set -euo pipefail
umask 077

DB_DIR="${DB_DIR:-/data/db}"
IDENTITY_DIR=/data/identity
mkdir -p "$DB_DIR"
if [[ ! -d "$IDENTITY_DIR" ]]; then
  temporary_identity="$(mktemp -d /data/identity.XXXXXX)"
  identity_args=(--out "$temporary_identity/bundle")
  if [[ "${DYNAMIC_IDENTITY:-false}" != true ]]; then
    identity_args+=(--key /bootstrap/node.key)
  fi
  olpc-tls-keygen "${identity_args[@]}" >/dev/null
  mv "$temporary_identity/bundle" "$IDENTITY_DIR"
  rmdir "$temporary_identity"
fi
if [[ "${DYNAMIC_IDENTITY:-false}" != true ]] && ! cmp -s /bootstrap/node.key "$IDENTITY_DIR/node.key"; then
  echo 'Identity Secret differs from the persisted identity; restore the original Secret.' >&2
  exit 1
fi

peer_id="$(olpc-peer-id --key "$IDENTITY_DIR/node.key")"
advertise="/dns4/${POD_NAME}.${HEADLESS_SERVICE}.${POD_NAMESPACE}.svc.cluster.local/tcp/4001/p2p/${peer_id}"
HTTP_SECURITY_DIR="$(mktemp -d /tmp/olpc-http-security.XXXXXX)"
for security_file in credentials.json tls.crt tls.key client.token ca.crt; do
  cp -L "/http-security/$security_file" "$HTTP_SECURITY_DIR/$security_file"
  chmod 600 "$HTTP_SECURITY_DIR/$security_file"
done
args=(
  --id "$peer_id" --key "$IDENTITY_DIR/node.key" --db "$DB_DIR"
  --listen /ip4/0.0.0.0/tcp/4001 --advertise "$advertise" --http 0.0.0.0:3000
  --http-auth-file "$HTTP_SECURITY_DIR/credentials.json"
  --http-tls-cert "$HTTP_SECURITY_DIR/tls.crt" --http-tls-key "$HTTP_SECURITY_DIR/tls.key"
  --tls-identity "$IDENTITY_DIR" --tls-require-post-quantum
  --disable-sqlite-cache --no-tokio-console --max-control-nodes 3
  --raft-keepalive-ms 1000 --raft-election-timeout-min-ms 3000
  --raft-election-timeout-max-ms 6000
)
case "$NODE_ROLE" in
  metadata)
    binary=olpc-meta
    args+=(--bootstrap-node "$META_BOOTSTRAP")
    read -r -a metadata_nodes <<<"$META_NODES"
    for node in "${metadata_nodes[@]}"; do
      args+=(--node "$node")
    done
    ;;
  data)
    binary=openraft_libp2p_cluster
    args+=(
      --metadata-cluster "$METADATA_CLUSTER"
      --shard-split-keys "$SHARD_SPLIT_KEYS"
      --shard-split-bytes "${SHARD_SPLIT_BYTES:-536870912}"
      --shard-max-groups-per-collection "$SHARD_MAX_GROUPS_PER_COLLECTION"
      --shard-migration-cooldown-ms "$SHARD_MIGRATION_COOLDOWN_MS"
      --shard-node-stability-ms "$SHARD_NODE_STABILITY_MS"
      --shard-failure-grace-ms "$SHARD_FAILURE_GRACE_MS"
    )
    if [[ "$SHARD_AUTO_BALANCE" == false ]]; then
      args+=(--disable-shard-auto-balance)
    fi
    for ordinal in 0 1 2; do
      args+=(--metadata-node "https://olpc-meta-${ordinal}.olpc-meta.${POD_NAMESPACE}.svc.cluster.local:3000")
    done
    if [[ ! -s "$DB_DIR/metadata-bootstrap.json" ]]; then
      args+=(--shard-layout /config/layout.json)
    fi
    ;;
  *)
    echo "Unknown NODE_ROLE: $NODE_ROLE" >&2
    exit 1
    ;;
esac

export WASM_MODULES_DIR=/data/wasm_modules
export OLPC_HTTP_TOKEN_FILE="$HTTP_SECURITY_DIR/client.token"
export OLPC_HTTP_CA_FILE="$HTTP_SECURITY_DIR/ca.crt"
export LIBP2P_SELF_NAME="$POD_NAME"
echo "role=$NODE_ROLE peer_id=$peer_id advertise=$advertise"
exec "$binary" "${args[@]}"
