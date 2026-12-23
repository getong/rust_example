#!/usr/bin/env bash
set -Eeuo pipefail
source "$(dirname -- "${BASH_SOURCE[0]}")/common.sh"

infra_only=false
reset_data=false
for argument in "$@"; do
  case "$argument" in
    --infra-only) infra_only=true ;;
    --reset) reset_data=true ;;
    *)
      printf 'Usage: %s [--infra-only] [--reset]\n' "$0" >&2
      exit 1
      ;;
  esac
done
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
if [[ "$infra_only" == false ]]; then
  expected_services+=(consumer)
fi

if [[ "$reset_data" == true ]]; then
  printf 'Resetting this Compose project: deleting PostgreSQL, Kafka and Redis data volumes.\n'
  compose down --volumes
fi

printf 'Starting infrastructure: postgres, redis, kafka, connect (Debezium).\n'
compose up -d --wait --wait-timeout 300 postgres redis kafka connect
bash "$PROJECT_ROOT/scripts/register-connector.sh"
if [[ "$infra_only" == false ]]; then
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
if [[ "$infra_only" == true ]]; then
  printf 'Infrastructure mode: run cargo run -p debezium_rdkafka_example to start the consumer.\n'
else
  printf 'Run bash scripts/smoke-test.sh to verify snapshot, insert, update and delete.\n'
fi
