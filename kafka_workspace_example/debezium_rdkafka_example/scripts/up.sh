#!/usr/bin/env bash
set -Eeuo pipefail
source "$(dirname -- "${BASH_SOURCE[0]}")/common.sh"

if [[ $# -gt 1 || ($# -eq 1 && "$1" != "--infra-only") ]]; then
  printf 'Usage: %s [--infra-only]\n' "$0" >&2
  exit 1
fi
command -v jq >/dev/null || { printf 'Please install jq.\n' >&2; exit 1; }

report_failure() {
  local status="$1" line="$2"
  trap - ERR
  printf '\nStartup failed at line %s (exit %s). Container status and recent logs:\n' "$line" "$status" >&2
  compose ps --all >&2 || true
  compose logs --no-color --tail 30 >&2 || true
  exit "$status"
}
trap 'report_failure "$?" "$LINENO"' ERR

expected_services=(postgres redis kafka connect)
if [[ "${1:-}" != "--infra-only" ]]; then
  expected_services+=(consumer)
fi

printf 'Starting infrastructure: postgres, redis, kafka, connect (Debezium).\n'
compose up -d --wait --wait-timeout 300 postgres redis kafka connect
bash "$PROJECT_ROOT/scripts/register-connector.sh"
if [[ "${1:-}" != "--infra-only" ]]; then
  printf '\nBuilding the Rust consumer and starting all Compose services.\n'
  compose up -d --build --wait --wait-timeout 300
fi

status="$(compose ps --all --format json | jq -s 'flatten')"
for service in "${expected_services[@]}"; do
  if ! jq -e --arg service "$service" \
    'any(.[]; .Service == $service and .State == "running" and ((.Health // "") == "" or .Health == "healthy"))' \
    <<< "$status" >/dev/null; then
    printf 'Required service is missing, stopped or unhealthy: %s\n' "$service" >&2
    report_failure 1 "$LINENO"
  fi
done

compose ps --all
printf '\nAll %s required services are running: %s\n' "${#expected_services[@]}" "${expected_services[*]}"
if [[ "${1:-}" == "--infra-only" ]]; then
  printf 'Infrastructure mode: run cargo run -p debezium_rdkafka_example to start the consumer.\n'
else
  printf 'Run bash scripts/smoke-test.sh to verify snapshot, insert, update and delete.\n'
fi
