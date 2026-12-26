# Gaseous Orbs! — AI Arena Starter Bots

Every Arena bot speaks one JSON-lines protocol over `stdin` / `stdout` (one compact JSON object per line, no trailing noise on `stdout`; log to `stderr` instead). The exact same bot source code compiles to a native stdio binary for Stage 1 (`sim_cli arena-bridge`) and a `wasm32-wasip1` module for Stage 2 uploads.

## Protocol v1

**Input (`BotTurnRequest`)** — sent once per turn:
```json
{
  "protocol_version": 1,
  "match_id": "arn_1_0",
  "game_index": 0,
  "total_games": 10,
  "turn_index": 0,
  "year": 2400,
  "time_budget_ms": 3000,
  "fuel_budget": 1000000000,
  "bot_state": "{\"visited\":[1,2]}",
  "view": { "...": "PlayerView (fog-of-war filtered)" }
}
```
> No galaxy seed is ever exposed. Persist multi-turn strategy state inside `bot_state` (max **64 KiB** / 65,536 UTF-8 bytes). `fuel_budget` is present only for Stage 2 WASM bots (`time_budget_ms` is `3000` for WASM, `200` for Stage 1 remote bots).

**Output (`BotTurnResponse`)** — reply with one compact JSON line:
```json
{
  "orders": {
    "research_field": "Energy",
    "research_pct": 25,
    "planet_queues": {},
    "fleet_waypoints": {},
    "fleet_battle_plans": {},
    "new_designs": [],
    "delete_designs": []
  },
  "bot_state": "{\"visited\":[1,2]}"
}
```
> Empty order collections and `BuildQueueItem.partial_paid` default automatically when omitted.

---

## Stage 1 — Local & Remote Bridge (`remote_api`)

1. **Test offline** (no server required):
   ```bash
   cargo run -p sim_cli -- arena-local \
     --cmd "python3 examples/arena_bots/python_starter/bot.py" \
     --prt joat --tier silver --pairs 1 --max-turns 40
   ```

2. **Run on the Gauntlet leaderboard**:
   - Open **AI Arena -> My Bots**, register a bot (all new bots start in **Silver**), and copy the command snippet.
   ```bash
   cargo run -p sim_cli -- arena-bridge \
     --url http://127.0.0.1:3000 \
     --token "$STARS_TOKEN" \
     --bot-id 1 \
     --cmd "python3 examples/arena_bots/python_starter/bot.py"
   ```

---

## Stage 2 — Sandboxed WASM Bot (`wasm_v1`, Gauntlet + 1v1 League)

1. **Compile to `wasm32-wasip1`** (limit: `<= 4 MiB`, `wasi_snapshot_preview1` imports only, exports `_start`):
   ```bash
   rustup target add wasm32-wasip1
   cd examples/arena_bots/rust_starter
   cargo build --release --target wasm32-wasip1
   # Output: target/wasm32-wasip1/release/rust_starter_bot.wasm
   ```
   Recommended release profile to stay compact: `opt-level = "s"`, `lto = true`, `strip = true`, `codegen-units = 1`.

2. **Validate and test locally with `arena_worker`** (excluded from default workspace members; requires Rust `>= 1.98`):
   > **Security warning:** Only run `arena_worker` locally on your own trusted `.wasm` modules. Never download, compile, or execute untrusted third-party `.wasm` binaries on developer hardware or a Raspberry Pi — untrusted execution belongs strictly inside the isolated ephemeral Fly worker VM.
   ```bash
   cd ../../..   # return to repository root
   cargo build --release -p arena_worker --bin arena_worker
   ./target/release/arena_worker validate \
     examples/arena_bots/rust_starter/target/wasm32-wasip1/release/rust_starter_bot.wasm \
     --prt Joat
   ./target/release/arena_worker local \
     examples/arena_bots/rust_starter/target/wasm32-wasip1/release/rust_starter_bot.wasm \
     --prt Joat --tier silver --pairs 1 --max-turns 40
   ```

3. **Upload via Web UI or curl**:
   - Open **AI Arena -> My Bots -> Upload WASM Bot** (supports `.wasm` upload, new versions per lineage, headroom metrics, retire, and queued worker Gauntlet runs).
   - Or via API:
     ```bash
     curl -X POST "$HOST/api/arena/v1/bots/wasm?name=OrbitMind&prt=Joat&category=algorithmic" \
       -H "Authorization: Bearer $STARS_TOKEN" \
       -H "Content-Type: application/wasm" \
       --data-binary @examples/arena_bots/rust_starter/target/wasm32-wasip1/release/rust_starter_bot.wasm
     ```
   - See [docs/arena_api.md](../../docs/arena_api.md) for the complete public API reference, [docs/bot_protocol_schema.md](../../docs/bot_protocol_schema.md) (and [docs/bot_protocol.schema.json](../../docs/bot_protocol.schema.json)) for the full `PlayerView` / `EmpireOrders` schema and example payloads, and [docs/game_rules.md](../../docs/game_rules.md) for the turn pipeline, scoring formula, stock PRTs, and `/api/catalog` shape.

## Included Templates
- `python_starter/bot.py` — Zero-dependency Python 3 starter bot (Stage 1 stdio/bridge).
- `rust_starter/` — Standalone Rust bot compiling cleanly for both Stage 1 stdio and Stage 2 `wasm32-wasip1`.
