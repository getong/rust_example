#!/usr/bin/env bash
set -euo pipefail
source "$(dirname -- "${BASH_SOURCE[0]}")/common.sh"

wait_for_value() {
  local key="$1" expected="$2" actual attempt
  for ((attempt = 1; attempt <= 60; attempt++)); do
    actual="$(compose exec -T redis redis-cli --raw GET "$key")"
    if [[ "$actual" == "$expected" ]]; then
      printf 'PASS %s => %s\n' "$key" "${actual:-(deleted)}"
      return 0
    fi
    sleep 1
  done
  printf 'FAIL %s: expected %s, got %s\n' "$key" "$expected" "$actual" >&2
  compose logs --tail 50 consumer >&2
  return 1
}

sql() {
  compose exec -T postgres psql -U postgres -d app -v ON_ERROR_STOP=1 -c "$1"
}

wait_for_value user:1 '{"id":1,"name":"Alice","email":"alice@example.com"}'

sql "INSERT INTO public.users (id, name, email) VALUES (900001, 'CDC Demo', 'cdc-demo@example.com') ON CONFLICT (id) DO UPDATE SET name = EXCLUDED.name, email = EXCLUDED.email;"
wait_for_value user:900001 '{"id":900001,"name":"CDC Demo","email":"cdc-demo@example.com"}'

sql "UPDATE public.users SET name = 'CDC Updated', email = 'cdc-updated@example.com' WHERE id = 900001;"
wait_for_value user:900001 '{"id":900001,"name":"CDC Updated","email":"cdc-updated@example.com"}'

sql 'DELETE FROM public.users WHERE id = 900001;'
wait_for_value user:900001 ''
printf '\nSnapshot + INSERT + UPDATE + DELETE CDC checks passed.\n'
