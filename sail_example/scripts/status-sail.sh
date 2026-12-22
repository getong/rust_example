#!/usr/bin/env bash

source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

if server_pid="$(read_server_pid)" && is_our_server "$server_pid"; then
    echo "Sail 运行中：PID=${server_pid}，$SAIL_ENDPOINT"
    ps -p "$server_pid" -o pid=,ppid=,pgid=,tty=,etime=,args=
    echo "日志：$SAIL_LOG_FILE"
else
    echo "本项目没有正在运行的 Sail 进程"
    exit 1
fi
