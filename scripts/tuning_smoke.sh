#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SIM_CLI="$REPO_ROOT/target/fast-bench/sim_cli"
DEFAULT_ANCHOR="$REPO_ROOT/anchors/ai_v6_0266506"
if [[ ! -x "$DEFAULT_ANCHOR" && -x "$REPO_ROOT/anchors/ai_v7_final" ]]; then
    DEFAULT_ANCHOR="$REPO_ROOT/anchors/ai_v7_final"
fi
ANCHOR_BIN="${ANCHOR_BIN:-${ANCHOR_V6:-$DEFAULT_ANCHOR}}"
ANCHOR_LABEL="$(basename "$ANCHOR_BIN")"
PRT_ARG=""

if [[ $# -ge 1 && -n "$1" ]]; then
    PRT_ARG="$1"
fi

if [[ ! -x "$ANCHOR_BIN" ]]; then
    echo "Anchor binary not found at $ANCHOR_BIN — run ./scripts/build_anchors.sh first (or set ANCHOR_BIN)." >&2
    exit 1
fi

echo "=== Building current HEAD fast-bench sim_cli ==="
cargo build -j 2 --manifest-path "$REPO_ROOT/Cargo.toml" --profile fast-bench -p sim_cli --bin sim_cli

if [[ -n "$PRT_ARG" ]]; then
    echo "=== [1/2] Small Mirror-Duels vs frozen $ANCHOR_LABEL (--prt $PRT_ARG, seeds=2) ==="
    "$SIM_CLI" matrix --mode mirror-duels --size small --prt "$PRT_ARG" --seeds 2 --turns 300 --workers 4 \
        --champ expert --champ-bin "$ANCHOR_BIN" --cand expert --json-summary
else
    echo "=== [1/2] Small Mirror-Duels vs frozen $ANCHOR_LABEL (ALL 10 PRTs, seeds=2) ==="
    "$SIM_CLI" matrix --mode mirror-duels --size small --seeds 2 --turns 300 --workers 4 \
        --champ expert --champ-bin "$ANCHOR_BIN" --cand expert --json-summary
fi

echo "=== [2/2] Medium Mirror-Duels vs frozen $ANCHOR_LABEL (ar,he,pp,sd,joat, seeds=1) ==="
"$SIM_CLI" matrix --mode mirror-duels --size medium --prt ar,he,pp,sd,joat --seeds 1 --turns 300 --workers 4 \
    --champ expert --champ-bin "$ANCHOR_BIN" --cand expert --json-summary
