#!/usr/bin/env bash

source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

output="${SAIL_OUTPUT:-$PROJECT_ROOT/data/output/examples-$(date +%Y%m%d-%H%M%S)-$$}"
exec "$PROJECT_ROOT/scripts/run-client.sh" examples --output-dir "$output" "$@"
