#!/usr/bin/env bash
set -euo pipefail
source "$(dirname -- "${BASH_SOURCE[0]}")/common.sh"

command -v jq >/dev/null || { printf 'Please install jq.\n' >&2; exit 1; }
compose exec -T kafka /opt/kafka/bin/kafka-topics.sh \
  --bootstrap-server kafka:9092 --create --if-not-exists \
  --topic cdc.public.users --partitions 1 --replication-factor 1
partitions="$(compose exec -T kafka /opt/kafka/bin/kafka-topics.sh \
  --bootstrap-server kafka:9092 --describe --topic cdc.public.users | \
  awk '$1 == "Topic:" && $2 == "cdc.public.users" {
    for (field_index = 1; field_index < NF; field_index++) {
      if ($field_index == "PartitionCount:") print $(field_index + 1)
    }
  }')"
if [[ "$partitions" != 1 ]]; then
  printf 'Ordered CDC requires cdc.public.users to have exactly one partition; found: %s\n' "$partitions" >&2
  exit 1
fi
connect_request -X PUT \
  -H 'Content-Type: application/json' \
  --data-binary @- \
  http://localhost:8083/connectors/postgres-users/config \
  < "$PROJECT_ROOT/docker/connect/postgres.json" | jq .
wait_for_connector
