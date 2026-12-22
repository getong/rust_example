#!/usr/bin/env bash

set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"
command -v protoc >/dev/null 2>&1 || {
    echo "需要 protoc；macOS 可运行 brew install protobuf" >&2
    exit 1
}
exec cargo build --locked "$@"
