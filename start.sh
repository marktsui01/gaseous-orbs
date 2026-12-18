#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")"

if [[ -n "${1:-}" ]]; then
  STARS_ADDR="0.0.0.0:${1}"
else
  STARS_ADDR="${STARS_ADDR:-0.0.0.0:8081}"
fi

export STARS_ADDR
export STARS_DB_PATH="${STARS_DB_PATH:-./stars.db}"
export STARS_WEB_DIR="${STARS_WEB_DIR:-./web}"

JOBS_ARGS=()
if [[ -z "${CARGO_BUILD_JOBS:-}" && -r /proc/meminfo ]] && awk '/^MemTotal:/ { exit !($2 < 5000000) }' /proc/meminfo; then
  JOBS_ARGS=(-j 2)
fi

echo "Starting Gaseous Orbs! on http://${STARS_ADDR} (DB: ${STARS_DB_PATH})"
exec cargo run "${JOBS_ARGS[@]}" --release --bin server
