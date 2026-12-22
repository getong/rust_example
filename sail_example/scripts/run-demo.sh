#!/usr/bin/env bash

source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

ensure_client
output="${SAIL_OUTPUT:-$PROJECT_ROOT/data/output/run-$(date +%Y%m%d-%H%M%S)-$$}"
exec "$PROJECT_ROOT/scripts/run-client.sh" demo \
    --input "${SAIL_INPUT:-$PROJECT_ROOT/data/orders.csv}" --output "$output" "$@"
