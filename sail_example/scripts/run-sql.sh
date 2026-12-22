#!/usr/bin/env bash

source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

exec "$PROJECT_ROOT/scripts/run-client.sh" sql "$@"
