#!/usr/bin/env bash
set -euo pipefail

project_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$project_dir"

usage() {
    echo "Usage: $0 {up|down|logs|status|validate|test}"
}

action="${1:-up}"
case "$action" in
    up|down|logs|status|validate|test) ;;
    -h|--help) usage; exit 0 ;;
    *) usage >&2; exit 2 ;;
esac

if ! command -v docker >/dev/null 2>&1; then
    echo "Docker with Compose is required." >&2
    exit 1
fi
docker compose version >/dev/null
if ! docker info >/dev/null 2>&1; then
    echo "Docker is not running. Start Docker Desktop or the Docker daemon first." >&2
    exit 1
fi

case "$action" in
    up|validate|test)
        if [[ ! -d ../vector_tracing/output ]]; then
            echo "Missing ../vector_tracing/output. Run ../vector_tracing/run.sh first." >&2
            exit 1
        fi
        mkdir -p output
        ;;
esac

case "$action" in
    up)
        docker compose run --rm --no-deps vector validate --skip-healthchecks /etc/vector/vector.yaml
        docker compose run --rm --no-deps vector test /etc/vector/vector.yaml
        docker compose up --detach --force-recreate --wait --wait-timeout 60
        echo "Vector is reading ../vector_tracing/output/events-*.json. Results: output/normalized-*.json"
        ;;
    down) docker compose down ;;
    logs) docker compose logs --follow --tail=100 vector ;;
    status) docker compose ps ;;
    validate) docker compose run --rm --no-deps vector validate --skip-healthchecks /etc/vector/vector.yaml ;;
    test) docker compose run --rm --no-deps vector test /etc/vector/vector.yaml ;;
esac
