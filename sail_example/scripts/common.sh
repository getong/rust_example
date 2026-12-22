#!/usr/bin/env bash

set -euo pipefail

PROJECT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SAIL_BIN="${SAIL_BIN:-/Users/gerald/test/rust/target/release/sail}"
SAIL_IP="${SAIL_IP:-127.0.0.1}"
SAIL_PORT="${SAIL_PORT:-50051}"
SAIL_STATE_DIR="${SAIL_STATE_DIR:-$PROJECT_ROOT/.sail}"
SAIL_PID_FILE="$SAIL_STATE_DIR/server.pid"
SAIL_LOG_FILE="$SAIL_STATE_DIR/server.log"
CLIENT_TARGET_DIR="${CARGO_TARGET_DIR:-$PROJECT_ROOT/target}"
if [[ "$CLIENT_TARGET_DIR" != /* ]]; then
    CLIENT_TARGET_DIR="$PROJECT_ROOT/$CLIENT_TARGET_DIR"
fi
SAIL_CLIENT_BIN="${SAIL_CLIENT_BIN:-$CLIENT_TARGET_DIR/debug/sail_example}"

if [[ "$SAIL_IP" == *:* ]]; then
    SAIL_ENDPOINT="${SAIL_ENDPOINT:-http://[$SAIL_IP]:$SAIL_PORT}"
else
    SAIL_ENDPOINT="${SAIL_ENDPOINT:-http://$SAIL_IP:$SAIL_PORT}"
fi
export SAIL_ENDPOINT

die() {
    echo "错误：$*" >&2
    exit 1
}

read_server_pid() {
    [[ -f "$SAIL_PID_FILE" ]] || return 1
    local server_pid
    server_pid="$(cat "$SAIL_PID_FILE")"
    [[ "$server_pid" =~ ^[0-9]+$ && "$server_pid" -gt 1 ]] || return 1
    printf '%s\n' "$server_pid"
}

is_our_server() {
    local server_pid="$1" command_line
    kill -0 "$server_pid" 2>/dev/null || return 1
    command_line="$(ps -p "$server_pid" -o args= 2>/dev/null)" || return 1
    [[ "$command_line" == "$SAIL_BIN spark server --ip $SAIL_IP --port $SAIL_PORT" ]]
}

ensure_client() {
    if [[ ! -x "$SAIL_CLIENT_BIN" ]]; then
        "$PROJECT_ROOT/build.sh"
    fi
    [[ -x "$SAIL_CLIENT_BIN" ]] || die "客户端不存在：$SAIL_CLIENT_BIN"
}

configure_python() {
    if [[ -n "${PYTHONHOME:-}" ]]; then
        return
    fi
    local python_bin="${SAIL_PYTHON_BIN:-}" linked_python="" python_version=""
    if [[ -z "$python_bin" ]] && command -v otool >/dev/null 2>&1; then
        linked_python="$(otool -L "$SAIL_BIN" | awk '/libpython[0-9].*dylib/ { print $1; exit }')"
        if [[ -n "$linked_python" ]]; then
            python_version="${linked_python##*/libpython}"
            python_version="${python_version%.dylib}"
            local linked_home
            linked_home="$(dirname "$(dirname "$linked_python")")"
            if [[ -d "$linked_home/lib/python$python_version/encodings" ]]; then
                export PYTHONHOME="$linked_home"
                return
            fi
            python_bin="$(command -v "python$python_version" || true)"
            [[ -n "$python_bin" ]] || die "Sail 链接 Python ${python_version}，请设置 SAIL_PYTHON_BIN 或 PYTHONHOME"
        fi
    fi
    if [[ -n "$python_bin" ]]; then
        PYTHONHOME="$("$python_bin" -c 'import sys; print(sys.base_prefix)')"
        export PYTHONHOME
        if [[ -n "$python_version" ]]; then
            local actual_version
            actual_version="$("$python_bin" -c 'import sys; print(f"{sys.version_info.major}.{sys.version_info.minor}")')"
            [[ "$actual_version" == "$python_version" ]] || die "需要 Python ${python_version}，实际为 $actual_version"
        fi
    fi
}
