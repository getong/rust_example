#!/usr/bin/env bash
set -euo pipefail
source "$(dirname -- "${BASH_SOURCE[0]}")/common.sh"

if [[ $# -gt 1 || ($# -eq 1 && "$1" != "--volumes") ]]; then
  printf 'Usage: %s [--volumes]\n' "$0" >&2
  exit 1
fi
compose down "$@"
