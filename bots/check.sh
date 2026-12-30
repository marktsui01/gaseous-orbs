#!/usr/bin/env bash
# Builds one bot as WASM and runs it in the real arena sandbox: ./bots/check.sh magpie [pairs]
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"
bot="${1:?usage: check.sh <bot> [pairs]}"
pairs="${2:-8}"
case "$bot" in
  warcaster) prt=Wm ;; verdant) prt=Ca ;; magpie|wraith) prt=Ss ;;
  gatecrasher) prt=It ;; locust) prt=He ;; tripwire) prt=Sd ;;
  *) echo "unknown bot '$bot'" >&2; exit 1 ;;
esac
worker="${ARENA_WORKER:-}"
if [[ -z "$worker" ]]; then
  cargo build -q --release --manifest-path ../Cargo.toml -p arena_worker --bin arena_worker
  worker="$(cargo metadata --manifest-path ../Cargo.toml --no-deps --format-version 1 | sed 's/.*"target_directory":"\([^"]*\)".*/\1/')/release/arena_worker"
fi
cargo build -q --release --target wasm32-wasip1 -p "$bot"
target="$(cargo metadata --no-deps --format-version 1 | sed 's/.*"target_directory":"\([^"]*\)".*/\1/')"
wasm="$target/wasm32-wasip1/release/$bot.wasm"
ls -l "$wasm"
"$worker" validate "$wasm" --prt "$prt" | grep -E 'outcome|reject_code|fault_code'
"$worker" local "$wasm" --prt "$prt" --tier platinum --pairs "$pairs" --seed 4000000 | tee /tmp/"$bot"-check.log
awk -F'max_fuel=' '/max_fuel/ { if ($2+0 > m) m = $2+0 } END { printf "peak fuel: %.1f%% of the limit (keep under 50%%)\n", m / 1e7 }' /tmp/"$bot"-check.log
if grep -Eq 'faults=[1-9]' /tmp/"$bot"-check.log; then echo "FAULTS FOUND"; exit 1; fi
