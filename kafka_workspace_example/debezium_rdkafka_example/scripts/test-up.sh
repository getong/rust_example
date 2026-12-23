#!/usr/bin/env bash
set -euo pipefail
source "$(dirname -- "${BASH_SOURCE[0]}")/common.sh"

command -v jq >/dev/null || { printf 'Please install jq.\n' >&2; exit 1; }
test_dir="$(mktemp -d "${TMPDIR:-/tmp}/cdc-up-test.XXXXXX")"
trap 'rm -rf "$test_dir"' EXIT

cat > "$test_dir/docker" <<'MOCK'
#!/usr/bin/env bash
set -euo pipefail
shift
while [[ "${1:-}" == "--project-directory" || "${1:-}" == "-f" ]]; do
  shift 2
done
printf '%s\n' "$*" >> "$CDC_TEST_CALLS"
case "$1" in
  down)
    if [[ "$CDC_TEST_CASE" == reset-failed ]]; then
      exit 18
    fi
    ;;
  up)
    if [[ "$CDC_TEST_CASE" == build-failed && "$*" == *--build* ]]; then
      exit 17
    fi
    ;;
  exec)
    if [[ "$*" == *kafka-topics.sh* ]]; then
      if [[ "$*" == *--describe* ]]; then
        partitions=1
        if [[ "$CDC_TEST_CASE" == multiple-partitions ]]; then
          partitions=2
        fi
        printf 'Topic: cdc.public.users PartitionCount: %s ReplicationFactor: 1\n' "$partitions"
      fi
    elif [[ "$*" == *connectors/postgres-users/config* ]]; then
      printf '{}\n'
    elif [[ "$CDC_TEST_CASE" == connector-failed ]]; then
      printf '{"connector":{"state":"RUNNING"},"tasks":[{"state":"FAILED"}]}\n'
    else
      printf '{"connector":{"state":"RUNNING"},"tasks":[{"state":"RUNNING"}]}\n'
    fi
    ;;
  ps)
    if [[ "$*" != *--format* ]]; then
      printf 'Mock container status\n'
      exit 0
    fi
    jq -nc --arg scenario "$CDC_TEST_CASE" '
      ["postgres", "redis", "kafka", "connect", "consumer"]
      | map({Service: ., State: "running", Health: (if . == "consumer" then "" else "healthy" end)})
      | if $scenario == "infra-only" or $scenario == "missing-consumer" or ($scenario | startswith("reset-infra")) then map(select(.Service != "consumer"))
        elif $scenario == "missing-connect" then map(select(.Service != "connect"))
        elif $scenario == "exited" then map(if .Service == "consumer" then .State = "exited" else . end)
        elif $scenario == "unhealthy" then map(if .Service == "connect" then .Health = "unhealthy" else . end)
        else . end
      | if $scenario == "array-format" then . else .[] end'
    ;;
  logs)
    printf 'Mock diagnostic logs\n'
    ;;
  *) exit 2 ;;
esac
MOCK
chmod +x "$test_dir/docker"

run_case() {
  local scenario="$1" expected_exit="$2" actual_exit=0
  shift 2
  local output="$test_dir/$scenario.log" calls="$test_dir/$scenario.calls"
  PATH="$test_dir:$PATH" CDC_TEST_CASE="$scenario" CDC_TEST_CALLS="$calls" \
    bash "$PROJECT_ROOT/scripts/up.sh" "$@" > "$output" 2>&1 || actual_exit="$?"
  if [[ "$actual_exit" != "$expected_exit" ]]; then
    cat "$output" >&2
    printf 'FAIL %s: expected exit %s, got %s\n' "$scenario" "$expected_exit" "$actual_exit" >&2
    exit 1
  fi
  if [[ "$scenario" == invalid-* ]]; then
    grep -q 'Usage:' "$output"
    [[ ! -s "$calls" ]]
    printf 'PASS %s\n' "$scenario"
    return
  fi
  if [[ "$scenario" == reset* ]]; then
    [[ "$(head -n 1 "$calls")" == 'down --volumes' ]]
  elif grep -q '^down ' "$calls"; then
    printf 'FAIL %s: deleted volumes without --reset\n' "$scenario" >&2
    exit 1
  fi
  if [[ "$expected_exit" != 0 ]]; then
    grep -q 'Startup failed' "$output"
    grep -q 'Mock diagnostic logs' "$output"
    if grep -q 'All .* required services are running' "$output"; then
      printf 'FAIL %s: falsely reported successful startup\n' "$scenario" >&2
      exit 1
    fi
    if [[ "$scenario" == reset-failed ]]; then
      if grep -q '^up ' "$calls"; then
        printf 'FAIL reset-failed: started services after reset failed\n' >&2
        exit 1
      fi
    fi
    if [[ "$scenario" == multiple-partitions ]]; then
      grep -q 'exactly one partition' "$output"
      if grep -q -- --build "$calls" || grep -q 'connectors/postgres-users/config' "$calls"; then
        printf 'FAIL multiple-partitions: registered the connector or built the consumer\n' >&2
        exit 1
      fi
    fi
  elif [[ "$scenario" == infra-only || "$scenario" == reset-infra* ]]; then
    grep -q 'All 4 required services are running' "$output"
    if grep -q -- --build "$calls"; then
      printf 'FAIL %s: attempted to build the consumer\n' "$scenario" >&2
      exit 1
    fi
  else
    grep -Fxq 'up -d --build --wait --wait-timeout 300' "$calls"
    grep -q 'All 5 required services are running' "$output"
  fi
  printf 'PASS %s\n' "$scenario"
}

run_case default 0
run_case array-format 0
run_case infra-only 0 --infra-only
run_case missing-consumer 1
run_case missing-connect 1
run_case exited 1
run_case unhealthy 1
run_case build-failed 17
run_case connector-failed 1
run_case reset 0 --reset
run_case reset-infra 0 --reset --infra-only
run_case reset-infra-reversed 0 --infra-only --reset
run_case reset-failed 18 --reset
run_case invalid-option 1 --unknown
run_case invalid-after-reset 1 --reset --unknown
run_case multiple-partitions 1
