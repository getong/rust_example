#!/usr/bin/env bash
set -euo pipefail
source "$(dirname -- "${BASH_SOURCE[0]}")/common.sh"

command -v jq >/dev/null || { printf 'Please install jq.\n' >&2; exit 1; }
connect_request -X PUT \
  -H 'Content-Type: application/json' \
  --data-binary @- \
  http://localhost:8083/connectors/postgres-users/config \
  < "$PROJECT_ROOT/docker/connect/postgres.json" | jq .
wait_for_connector
