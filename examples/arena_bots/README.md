# Gaseous Orbs! — AI Arena Starter Bots (Stage 1)

Every Arena bot speaks one simple JSON-lines protocol over `stdin` / `stdout` (one JSON object per line, no trailing noise on `stdout`; log to `stderr` instead).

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
  "time_budget_ms": 200,
  "bot_state": "{\"visited\":[1,2]}",
  "view": { "...": "PlayerView (fog-of-war filtered)" }
}
```
> No galaxy seed is ever exposed. Persist any multi-turn strategy state inside `bot_state` (max **64 KB** UTF-8 string).

**Output (`BotTurnResponse`)** — reply with one JSON line:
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

## Quick Start

1. **Test offline** (no server required):
   ```bash
   cargo run -p sim_cli -- arena-local \
     --cmd "python3 examples/arena_bots/python_starter/bot.py" \
     --prt joat --tier silver --pairs 1 --max-turns 40
   ```

2. **Run on the Arena leaderboard**:
   - Open **AI Arena -> My Bots**, register a bot (all new bots start in **Silver**), and copy the command snippet.
   ```bash
   cargo run -p sim_cli -- arena-bridge \
     --url http://127.0.0.1:3000 \
     --token "$STARS_TOKEN" \
     --bot-id 1 \
     --cmd "python3 examples/arena_bots/python_starter/bot.py"
   ```

## Included Templates
- `python_starter/bot.py` — Zero-dependency Python 3 starter bot.
- `rust_starter/` — Standalone Rust stdio bot ready to compile to `wasm32-wasip1` in Stage 2.
