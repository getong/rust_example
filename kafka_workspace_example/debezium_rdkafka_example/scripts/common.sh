#!/usr/bin/env bash
set -euo pipefail

PROJECT_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"

compose() {
  docker compose --project-directory "$PROJECT_ROOT" -f "$PROJECT_ROOT/compose.yaml" "$@"
}

connect_request() {
  compose exec -T connect curl --connect-timeout 5 --max-time 15 --fail-with-body --silent --show-error "$@"
}

wait_for_connector() {
  local status attempt
  for ((attempt = 1; attempt <= 60; attempt++)); do
    status="$(connect_request http://localhost:8083/connectors/postgres-users/status)"
    if jq -e '.connector.state == "FAILED" or any(.tasks[]; .state == "FAILED")' <<< "$status" >/dev/null; then
      printf '%s\n' "$status" >&2
      return 1
    fi
    if jq -e '.connector.state == "RUNNING" and (.tasks | length > 0) and all(.tasks[]; .state == "RUNNING")' <<< "$status" >/dev/null; then
      printf 'Debezium connector and task are RUNNING.\n'
      return 0
    fi
    sleep 2
  done
  printf 'Timed out waiting for connector: %s\n' "$status" >&2
  return 1
}
