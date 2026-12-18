#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SCRATCH="${ANCHOR_SCRATCH:-/tmp/ar_anchor_build}"
ANCHORS_DIR="$REPO_ROOT/anchors"
WT="$SCRATCH/anchor_worktree"
TDIR="$SCRATCH/anchor_target"
SIM_CLI="$REPO_ROOT/target/fast-bench/sim_cli"
BASE_REF="${ANCHOR_BASE_REF:-HEAD}"
MAIN_SHA="$(git -C "$REPO_ROOT" rev-parse --short "$BASE_REF")"

mkdir -p "$ANCHORS_DIR" "$SCRATCH"

cleanup() {
    git -C "$REPO_ROOT" worktree remove --force "$WT" >/dev/null 2>&1 || rm -rf "$WT"
    rm -rf "$TDIR"
}
trap cleanup EXIT

echo "=== Building current HEAD fast-bench sim_cli ==="
cargo build -j 2 --manifest-path "$REPO_ROOT/Cargo.toml" --profile fast-bench -p sim_cli --bin sim_cli

rm -rf "$WT"
git -C "$REPO_ROOT" worktree add --detach "$WT" "$BASE_REF" >/dev/null

echo "=== Building ai_v7_final & ai_v0_legacy natively from $BASE_REF ($MAIN_SHA) ==="
CARGO_TARGET_DIR="$TDIR" cargo build -j 2 --manifest-path "$WT/Cargo.toml" --profile fast-bench -p sim_cli --bin ai_worker
cp "$TDIR/fast-bench/ai_worker" "$ANCHORS_DIR/ai_v7_final"
cp "$TDIR/fast-bench/ai_worker" "$ANCHORS_DIR/ai_v0_legacy"
chmod +x "$ANCHORS_DIR/ai_v7_final" "$ANCHORS_DIR/ai_v0_legacy"
echo "Archived ai_v7_final ($MAIN_SHA, archetype=expert) and ai_v0_legacy ($MAIN_SHA, archetype=legacy)"

# Format: name|commit|archetype
ANCHOR_SPECS=(
    "ai_v0_classic_68205ed|68205ed|expert"
    "ai_v0_t300_7b48c8f|7b48c8f|expert"
    "ai_v1_f5b27a9|f5b27a9|expert"
    "ai_v2_72d8676|72d8676|expert"
    "ai_v3_f552215|f552215|expert"
    "ai_v4_8626b09|8626b09|expert"
    "ai_v6_0266506|0266506|expert"
)

write_worker_shim() {
    local wt_dir="$1"
    local ai_crate="$2"
    mkdir -p "$wt_dir/crates/sim_cli/src/bin"
    cat > "$wt_dir/crates/sim_cli/src/bin/ai_worker.rs" <<EOF
use rand_chacha::rand_core::SeedableRng;
use rand_chacha::ChaCha8Rng;
use serde::Deserialize;
use ${ai_crate}::ai::{plan_turn_with_profile, profile_for, AiArchetype};
use sim_core::state::{EmpireId, PlayerView};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, BufWriter, Write};

#[derive(Deserialize)]
struct WorkerRequest {
    init_seed: Option<u64>,
    view: PlayerView,
}

fn parse_str_flag<'a>(args: &'a [String], key: &str) -> Option<&'a str> {
    args.windows(2).find(|w| w[0] == key).map(|w| w[1].as_str())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let arch = AiArchetype::parse(parse_str_flag(&args, "--archetype").unwrap_or("expert"))
        .unwrap_or_else(|e| panic!("{}", e));

    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = BufWriter::new(stdout.lock());
    let mut rngs: BTreeMap<EmpireId, ChaCha8Rng> = BTreeMap::new();
    let mut line = String::new();

    loop {
        line.clear();
        let bytes = reader.read_line(&mut line).expect("read worker stdin");
        if bytes == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let sanitized = trimmed
            .replace("\"hull\":\"Miner\"", "\"hull\":\"MiniMiner\"")
            .replace("\"hull\": \"Miner\"", "\"hull\": \"MiniMiner\"")
            .replace("\"component\":\"RoboSuperMiner\"", "\"component\":\"RoboMaxiMiner\"")
            .replace("\"component\": \"RoboSuperMiner\"", "\"component\": \"RoboMaxiMiner\"");
        let req: WorkerRequest =
            serde_json::from_str(&sanitized).expect("deserialize WorkerRequest JSON");
        if let Some(seed) = req.init_seed {
            rngs.insert(req.view.empire.id, ChaCha8Rng::seed_from_u64(seed));
        }
        let rng = rngs
            .entry(req.view.empire.id)
            .or_insert_with(|| ChaCha8Rng::seed_from_u64(0));
        let prof = profile_for(arch, req.view.empire.race.prt);
        let orders = plan_turn_with_profile(&req.view, &prof, rng);
        serde_json::to_writer(&mut writer, &orders).expect("serialize EmpireOrders JSON");
        writer.write_all(b"\n").expect("write newline");
        writer.flush().expect("flush worker stdout");
    }
}
EOF
}

BUILT_V0_V6_ENTRIES=(
    "  {\"name\": \"v0_legacy\", \"commit\": \"legacy\", \"bin\": \"$ANCHORS_DIR/ai_v0_legacy\", \"archetype\": \"legacy\"}"
)
BUILT_V0_V7_ENTRIES=(
    "  {\"name\": \"v0_legacy\", \"commit\": \"$MAIN_SHA\", \"bin\": \"$ANCHORS_DIR/ai_v0_legacy\", \"archetype\": \"legacy\"}"
)
SMOKE_SPECS=(
    "v0_legacy|ai_v0_legacy|legacy"
)

for spec in "${ANCHOR_SPECS[@]}"; do
    IFS='|' read -r name sha arch <<< "$spec"
    label="${name#ai_}"
    if ! git -C "$REPO_ROOT" cat-file -e "${sha}^{commit}" 2>/dev/null; then
        echo "=== Skipping $name ($sha not present in shallow/squashed git history) ==="
        continue
    fi
    echo "=== Building $name ($sha, arch=$arch) ==="
    git -C "$WT" checkout --force --detach "$sha" >/dev/null 2>&1
    git -C "$WT" clean -fd >/dev/null 2>&1

    if [[ -d "$WT/crates/sim_ai" ]]; then
        write_worker_shim "$WT" "sim_ai"
    else
        write_worker_shim "$WT" "sim_core"
    fi

    if grep -q '\[profile\.fast-bench\]' "$WT/Cargo.toml"; then
        CARGO_TARGET_DIR="$TDIR" cargo build -j 2 --manifest-path "$WT/Cargo.toml" --profile fast-bench -p sim_cli --bin ai_worker
        cp "$TDIR/fast-bench/ai_worker" "$ANCHORS_DIR/$name"
    else
        CARGO_TARGET_DIR="$TDIR" cargo build -j 2 --manifest-path "$WT/Cargo.toml" --release -p sim_cli --bin ai_worker
        cp "$TDIR/release/ai_worker" "$ANCHORS_DIR/$name"
    fi
    chmod +x "$ANCHORS_DIR/$name"
    echo "Built $ANCHORS_DIR/$name"

    entry="  {\"name\": \"$label\", \"commit\": \"$sha\", \"bin\": \"$ANCHORS_DIR/$name\", \"archetype\": \"$arch\"}"
    BUILT_V0_V6_ENTRIES+=("$entry")
    BUILT_V0_V7_ENTRIES+=("$entry")
    SMOKE_SPECS+=("$label|$name|$arch")
done

BUILT_V0_V7_ENTRIES+=(
    "  {\"name\": \"v7_final\", \"commit\": \"$MAIN_SHA\", \"bin\": \"$ANCHORS_DIR/ai_v7_final\", \"archetype\": \"expert\"}"
)
SMOKE_SPECS+=("v7_final|ai_v7_final|expert")

write_json_array() {
    local out_path="$1"
    shift
    local items=("$@")
    {
        echo "["
        local last_idx=$(( ${#items[@]} - 1 ))
        for i in "${!items[@]}"; do
            if [[ "$i" -lt "$last_idx" ]]; then
                echo "${items[$i]},"
            else
                echo "${items[$i]}"
            fi
        done
        echo "]"
    } > "$out_path"
}

write_json_array "$ANCHORS_DIR/manifest_v0_v6.json" "${BUILT_V0_V6_ENTRIES[@]}"
write_json_array "$ANCHORS_DIR/manifest_v0_v7.json" "${BUILT_V0_V7_ENTRIES[@]}"

echo "=== Smoke-verifying ${#SMOKE_SPECS[@]} anchor binaries vs v7_final (20 turns, joat+ar) ==="
for spec in "${SMOKE_SPECS[@]}"; do
    IFS='|' read -r label bin arch <<< "$spec"
    echo "--- Smoke: $label ---"
    "$SIM_CLI" matrix --mode mirror-duels --size small --prt joat,ar --seeds 1 --turns 20 --workers 2 \
        --champ "$arch" --champ-bin "$ANCHORS_DIR/$bin" \
        --cand expert --cand-bin "$ANCHORS_DIR/ai_v7_final"
done

echo "All ${#SMOKE_SPECS[@]} anchor binaries built and smoke-verified cleanly!"
