#!/usr/bin/env bash

source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

ensure_client
cd "$PROJECT_ROOT"
exec "$SAIL_CLIENT_BIN" "$@"
