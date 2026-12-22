#!/usr/bin/env bash

source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

if ! server_pid="$(read_server_pid)"; then
    echo "没有本项目管理的 Sail 进程"
    exit 0
fi
if ! is_our_server "$server_pid"; then
    if kill -0 "$server_pid" 2>/dev/null; then
        die "PID=$server_pid 的命令与配置不一致；请使用启动时的 SAIL_BIN、SAIL_IP、SAIL_PORT"
    fi
    rm -f "$SAIL_PID_FILE"
    echo "Sail 已停止，已清理过期 PID 文件"
    exit 0
fi
kill -TERM "$server_pid"
for ((attempt = 0; attempt < 50; attempt++)); do
    if ! is_our_server "$server_pid"; then
        rm -f "$SAIL_PID_FILE"
        echo "Sail 已停止：PID=$server_pid"
        exit 0
    fi
    sleep 0.2
done
die "Sail 仍在关闭，稍后重试；日志：$SAIL_LOG_FILE"
