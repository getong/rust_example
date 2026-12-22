#!/usr/bin/env bash

source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

[[ -x "$SAIL_BIN" ]] || die "Sail 二进制不可执行：$SAIL_BIN"
[[ "$SAIL_BIN" == /* ]] || die "SAIL_BIN 必须是绝对路径"
[[ "$SAIL_PORT" =~ ^[0-9]+$ ]] || die "SAIL_PORT 必须是端口号"
(( SAIL_PORT >= 1 && SAIL_PORT <= 65535 )) || die "SAIL_PORT 必须在 1 到 65535 之间"
command -v nc >/dev/null 2>&1 || die "需要 nc 检查端口"
command -v python3 >/dev/null 2>&1 || die "需要 python3 运行后台进程启动器"
mkdir -p "$SAIL_STATE_DIR"
mkdir "$SAIL_STATE_DIR/start.lock" 2>/dev/null || die "另一个启动操作正在进行；异常退出后可移除 $SAIL_STATE_DIR/start.lock"
trap 'rmdir "$SAIL_STATE_DIR/start.lock"' EXIT

if server_pid="$(read_server_pid)" && is_our_server "$server_pid"; then
    echo "Sail 已运行：PID=${server_pid}，$SAIL_ENDPOINT"
    exit 0
fi
if nc -z -w 1 "$SAIL_IP" "$SAIL_PORT" 2>/dev/null; then
    die "端口 $SAIL_IP:$SAIL_PORT 已被占用；请修改 SAIL_PORT 或直接用 run-client.sh 连接现有服务"
fi

configure_python
cd "$PROJECT_ROOT"
SAIL_SERVER_PYTHONHOME="${PYTHONHOME:-}" SAIL_SERVER_PYTHONPATH="${PYTHONPATH:-}" \
    env -u PYTHONHOME -u PYTHONPATH \
    python3 "$PROJECT_ROOT/scripts/daemonize.py" \
    "$SAIL_PID_FILE" "$SAIL_LOG_FILE" "$PROJECT_ROOT" \
    "$SAIL_BIN" spark server --ip "$SAIL_IP" --port "$SAIL_PORT"
server_pid="$(read_server_pid)"
for ((attempt = 0; attempt < 100; attempt++)); do
    if ! kill -0 "$server_pid" 2>/dev/null; then
        rm -f "$SAIL_PID_FILE"
        tail -n 40 "$SAIL_LOG_FILE" >&2
        die "Sail 启动失败，日志：$SAIL_LOG_FILE"
    fi
    if nc -z -w 1 "$SAIL_IP" "$SAIL_PORT" 2>/dev/null; then
        echo "Sail 已独立后台运行：PID=${server_pid}，$SAIL_ENDPOINT"
        echo "日志：$SAIL_LOG_FILE"
        exit 0
    fi
    sleep 0.2
done
kill "$server_pid" 2>/dev/null || true
rm -f "$SAIL_PID_FILE"
tail -n 40 "$SAIL_LOG_FILE" >&2
die "等待 Sail 端口超时"
