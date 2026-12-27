# Gaseous Orbs! AI Arena — Public API Reference (v1)

> **Status:** Stage 1 and Stage 2 (M4/M5 WASM Bot-vs-Bot League) are live. Tags below indicate when endpoints and behaviors were introduced.
>
> **Companion docs for bot authors:**
> - **Turn protocol schema & order cheat sheet:** [bot_protocol_schema.md](bot_protocol_schema.md) · machine-readable [bot_protocol.schema.json](bot_protocol.schema.json) · verified examples ([request](examples/bot_turn_request.json), [response](examples/bot_turn_response.json)).
> - **Game rules, scoring, stock PRTs & `/api/catalog` sample:** [game_rules.md](game_rules.md).
> - Operator, internal worker, and security architecture docs live in [arena_internal.md](arena_internal.md).

| Tag | Meaning |
| :--- | :--- |
| *(no tag)* | Shipped in Stage 1 (`d41b5f7`). |
| **CHANGED (M4)** | Existing Stage 1 endpoint or object with an additive or behavioral update in Stage 2. |
| **NEW (M4)** | Added in Stage 2 Milestone 4 (WASM sandbox, worker, League 1v1). |
| **NEW (M5)** | Added in Stage 2 Milestone 5 (Fly worker deployment, upload UI). |

---

## Contents
1. [Overview & Quick Start](#1-overview--quick-start)
2. [Conventions & Limits](#2-conventions--limits)
3. [Bot Turn Protocol (Shared)](#3-bot-turn-protocol-shared)
4. [WASM Bot ABI (NEW M4)](#4-wasm-bot-abi-new-m4)
5. [Bots Endpoints](#5-bots-endpoints)
6. [Gauntlet Runs Endpoints](#6-gauntlet-runs-endpoints)
7. [Leaderboard, Series & Replays Endpoints](#7-leaderboard-series--replays-endpoints)
8. [League 1v1 Rules (NEW M4)](#8-league-1v1-rules-new-m4)
9. [Object Reference](#9-object-reference)
10. [Lifecycles](#10-lifecycles)
11. [Error Catalogue](#11-error-catalogue)

---

## 1. Overview & Quick Start

There are two ways to compete, and both speak the exact same JSON turn protocol (§3):

| Bot kind | Who runs your code | Divisions | How turns are driven |
| :--- | :--- | :--- | :--- |
| `remote_api` (Stage 1) | You (laptop, cloud server, LLM agent) | **Gauntlet** | Call `POST /runs/:id/step` per turn, or wrap any local stdio executable with `sim_cli arena-bridge`. |
| `wasm_v1` (**NEW M4**) | Our sandboxed worker after you upload a `wasm32-wasip1` `.wasm` module | **Gauntlet** (queued) & **League 1v1** | Worker invokes `_start` once per turn (§4). |
| `house_native` | Built-in `sim_ai` bots (Standard, Hard, Expert, 4 Cheeses) | Opponents & rating anchors | Native Rust. |

Two divisions:
- **Gauntlet:** Fixed mirrored series against house AI. Ranked by tier (`Bronze`, `Silver`, `Gold`, `Platinum`), then best series score, then margin.
- **League 1v1 (NEW M4):** Automated bot-vs-bot mirrored series among active `wasm_v1` bots and house anchors, ranked by Glicko-2 `rating_1v1`.

### Quick Start (5 steps)
1. **Get a player token** (same account used for human games — save it; lost tokens cannot be recovered):
   ```bash
   curl -X POST "$HOST/api/auth/register" \
     -H "Content-Type: application/json" \
     -d '{"username":"my_handle"}'
   # -> 201 { "user": { "id": 1, "username": "my_handle" }, "token": "stars_..." }
   ```
   Verify a token anytime with `GET /api/auth/me` using `Authorization: Bearer <token>`.
2. **Inspect starter bots, schemas & game data:**
   - Templates: [examples/arena_bots/python_starter/bot.py](../examples/arena_bots/python_starter/bot.py) and [examples/arena_bots/rust_starter/](../examples/arena_bots/rust_starter/).
   - Turn protocol schema & order cheat sheet: [bot_protocol_schema.md](bot_protocol_schema.md), machine-readable [bot_protocol.schema.json](bot_protocol.schema.json), and full examples ([bot_turn_request.json](examples/bot_turn_request.json), [bot_turn_response.json](examples/bot_turn_response.json)).
   - Game rules, turn pipeline, scoring formula, stock PRTs & `/api/catalog` sample: [game_rules.md](game_rules.md) (live tables at `GET /api/catalog`, public, no auth).
   - Canonical Rust schema for `PlayerView` and `EmpireOrders`: [crates/sim_core/src/state.rs](../crates/sim_core/src/state.rs).
3. **Test offline (Stage 1 stdio):**
   ```bash
   cargo run -p sim_cli -- arena-local \
     --cmd "python3 examples/arena_bots/python_starter/bot.py" \
     --prt joat --tier silver --pairs 1 --max-turns 40 --seed 42
   ```
4. **Run a Stage 1 Gauntlet via CLI bridge:**
   - Register a bot via `POST /api/arena/v1/bots` (or the **AI Arena → My Bots** UI) to get `<bot_id>`.
   - Run:
     ```bash
     cargo run -p sim_cli -- arena-bridge \
       --url "$HOST" --token "$STARS_TOKEN" --bot-id <bot_id> \
       --cmd "python3 examples/arena_bots/python_starter/bot.py" \
       [--tier silver] [--max-turns 500] [--pairs N]
     ```
   - Resume an interrupted series with `--series-id <id>` instead of `--bot-id <id>`.
5. **Upload a Stage 2 WASM bot (NEW M4):**
   - Test locally against the exact production sandbox with `arena_worker validate` / `arena_worker local` (§4.7), then upload via `POST /api/arena/v1/bots/wasm` (§5.3) or the Web UI.

---

## 2. Conventions & Limits

### 2.1 Base URLs & Authentication
- Public Arena base path: `/api/arena/v1` (all paths below are relative to this unless written in full).
- Endpoints marked **Bearer** require `Authorization: Bearer <token>`, where `<token>` is the full token returned by `/api/auth/register` (it already begins with `stars_` — do not prepend `stars_` a second time). Missing/invalid tokens return `401`.
- Optional auth on public endpoints (e.g. `GET /bots/:id`): if `Authorization` is absent, public fields only are returned; if present and invalid, returns `401`.

### 2.2 Requests, Responses & Errors
- JSON endpoints use `Content-Type: application/json`. WASM uploads use a raw binary body with `Content-Type: application/wasm`.
- Application errors return JSON:
  - Stage 1: `{ "error": "Human-readable message" }`
  - **CHANGED (M4):** Arena routes also include a stable machine-readable `"code"` string (§11), e.g. `{ "error": "You already have 2 active WASM lineages", "code": "WASM_BOT_LIMIT" }`.
- **Framework rejections:** Axum extractor errors (`400` malformed JSON, `413` body limit, `415` wrong `Content-Type`, `422` missing/wrong serde field types) may return plain text rather than JSON. Clients must not blindly JSON-parse non-2xx responses.

### 2.3 Limits

| Limit | Value | Applies to |
| :--- | :--- | :--- |
| Per-user token bucket | Burst `20`, refill `10/s` | `POST /bots`, `POST /bots/wasm`, `POST /bots/:id/versions`, `POST /bots/:id/retire`, `POST /runs`, `GET /runs/:id/turn`, `POST /runs/:id/step`, `POST /runs/:id/abandon` (`429 RATE_LIMITED`) |
| Step body | `4 MiB` | `POST /runs/:id/step` |
| WASM upload body (**NEW M4**) | `4 MiB` raw module | `POST /bots/wasm`, `POST /bots/:id/versions` (`413`) |
| WASM uploads per user (**NEW M4**) | `10` per rolling 24 h | `POST /bots/wasm`, `POST /bots/:id/versions` (`429 UPLOAD_LIMIT`) |
| `bot_state` | `<= 65,536` bytes (UTF-8) | Every turn response |
| Bot name | `2..=32` chars, single line | `POST /bots`, WASM uploads |
| Fleet / design names in orders | `<= 48` chars, single line | Orders (§3.3) |
| Remote bots per user | `20` (Stage 1: all rows; **CHANGED M4**: non-retired) | `POST /bots` (create) |
| WASM lineages per user (**NEW M4**) | `2` (`active` + `pending_validation` combined) | `POST /bots/wasm`, resurrecting non-active lineage |
| Active interactive runs per user | `1` | `POST /runs` (`remote_api`) |
| Worker Gauntlets per user (**NEW M4**) | `1` queued/running; `12` per rolling 24 h | `POST /runs` (`wasm_v1`) (`409` / `429 DAILY_GAUNTLET_LIMIT`) |
| Leaderboard rows | `200` | `GET /leaderboard` |

### 2.4 Identifiers, Years, Timestamps & Invariants
- All IDs are integers. Arena replay endpoints return a **negative virtual `game_id`** (`-(series_id * 100 + game_index + 1)`) so they never collide with normal human game IDs.
- Games start in year `2400` (`turn_index = year - 2400`). A game ends when one empire holds all owned planets, no planets are owned, one empire holds `>= 10x` the opponent's annual resources for `10` consecutive turns, or `year >= 2400 + max_turns` (higher score wins; tie = draw).
- Timestamps are SQLite UTC strings (`"YYYY-MM-DD HH:MM:SS"`, no `Z`).
- **Seed secrecy:** No galaxy seed (or anything derived from one) ever appears in any bot turn request or public API response. Spectator game states report `"seed": 0`.
- **Anti-lookahead:** Replay endpoints for a game return `403` until **both** games of its mirrored pair are `completed`. Abandoned, cancelled, or failed pairs stay locked forever.
- **Privacy:** `bot_state`, `.wasm` binaries, and `ValidationReport` are owner-only. Completed game summaries and replays are public.

---

## 3. Bot Turn Protocol (Shared)

Remote HTTP bots, local stdio bots (`sim_cli arena-local` / `arena-bridge`), and Stage 2 WASM bots all exchange the same JSON objects. For stdio and WASM bots, **every request and response must be a single compact JSON line terminated by `\n`** (multi-line pretty-printed JSON breaks `sim_cli`'s line reader).

> For complete field-by-field schemas of `PlayerView` and `EmpireOrders` (all `QueueItemKind`, `WaypointTask`, `CargoAction`, `FleetOp`, `ShipDesign`, and `BattlePlan` JSON shapes), see [bot_protocol_schema.md](bot_protocol_schema.md), [bot_protocol.schema.json](bot_protocol.schema.json), and the CI-verified examples [examples/bot_turn_request.json](examples/bot_turn_request.json) and [examples/bot_turn_response.json](examples/bot_turn_response.json).

### 3.1 `BotTurnRequest` (Server / Worker → Bot)
```json
{
  "protocol_version": 1,
  "match_id": "arn_42_3",
  "game_index": 3,
  "total_games": 10,
  "turn_index": 17,
  "year": 2417,
  "time_budget_ms": 200,
  "fuel_budget": 1000000000,
  "bot_state": "{\"plan\":\"expand\"}",
  "view": { "...": "PlayerView" }
}
```

| Field | Type | Notes |
| :--- | :--- | :--- |
| `protocol_version` | int | `1`. Additive optional fields do not bump this version. |
| `match_id` | string | `arn_<series_id>_<game_index>`, stable for the whole game. |
| `game_index`, `total_games` | int | 0-based game index and total games in the series. |
| `turn_index`, `year` | int | `turn_index = year - 2400`. |
| `time_budget_ms` | int | Advisory (`200`) for remote bots (not enforced by server). For WASM bots (**NEW M4**), equals `wall_ms_per_turn` (`3000`). |
| `fuel_budget` | int or absent | **NEW (M4), additive.** WASM bots only: per-turn deterministic fuel limit (`1000000000`). Absent for remote bots. |
| `bot_state` | string or null | Exact opaque string returned on your previous turn of this game, or `null` on turn 0 of every game (resets between games). |
| `view` | `PlayerView` | Fog-of-war-filtered view (`year`, `width`, `height`, `empire`, `teams`, `ally_stargates`, `owned_planets`, `planet_reports`, `owned_fleets`, `scanned_fleets`, `visible_minefields`, `visible_packets`, `visible_salvage`, `enable_wormholes`, `visible_wormholes`, `enable_mystery_trader`, `mystery_traders`, `recent_replays`, `turn_log`, `log_history`). Your empire ID is `view.empire.id`. |

### 3.2 `BotTurnResponse` (Bot → Server / Worker)
```json
{
  "orders": {
    "research_field": "Energy",
    "research_pct": 25,
    "planet_queues": {
      "7": [
        {
          "kind": "AutoFactory",
          "count": 50,
          "partial_paid": {
            "resources": 0,
            "minerals": { "ironium": 0, "boranium": 0, "germanium": 0 }
          }
        }
      ]
    },
    "fleet_waypoints": {
      "12": [
        { "x": 310.0, "y": 220.0, "planet_id": 31, "target_fleet_id": null, "warp": 6, "task": "Colonize" }
      ]
    },
    "fleet_battle_plans": {},
    "new_designs": [],
    "delete_designs": []
  },
  "bot_state": "{\"plan\":\"expand\",\"scouted\":[31]}"
}
```

**Order semantics & required fields:**
- **Replacement semantics:** Map keys in `planet_queues`, `fleet_waypoints`, `fleet_battle_plans`, `fleet_renames`, etc. are **stringified integer IDs** (e.g. `"7"`). Omitting a planet or fleet ID **preserves** its existing queue/waypoints; including an ID **replaces** that entity's queue/waypoints (passing `[]` clears it). Omitting `research_field` / `research_pct` preserves current settings.
- **Stage 1 required fields (`d41b5f7`):** `BotTurnResponse.orders` is required, the five collection fields of `EmpireOrders` (`planet_queues`, `fleet_waypoints`, `fleet_battle_plans`, `new_designs`, `delete_designs`) are required, `BuildQueueItem.partial_paid` is required (send zero cost; spoofed values are ignored by the engine), and `Waypoint.{x, y, warp, task}` are required.
- **CHANGED (M4):** `BuildQueueItem.partial_paid` and the 5 `EmpireOrders` collection fields gain `#[serde(default)]` in `sim_core`, so bots may omit empty collections and omit `partial_paid` on new build items.
- Omitting `bot_state` or setting it to `null` clears saved state for the next turn.

### 3.3 Order Validation
- Fleet renames, split fleet names, and new design names must be single-line and `<= 48` characters.
- Collection caps are enforced in both `arena_core::validate_orders_strings` and `sim_core`:
  - `planet_queues`: max `512` planets, max `64` items per planet.
  - `fleet_waypoints`: max `2048` fleets, max `64` waypoints per fleet.
  - `fleet_ops`: max `512` per turn.
  - `new_designs`: max `32` per turn; `delete_designs`: max `64` per turn.
  - `planet_routes` / `planet_packet_orders`: max `512` entries each.
  - `fleet_renames` / `fleet_battle_plans` / `fleet_repeat_orders`: max `2048` entries each.
  - `detonate_minefields`: max `256` entries.
  - On HTTP `/step`: returns `400 VALIDATION`.
  - On WASM (**CHANGED M4**): validated by the same shared helper in `arena_core` and recorded as an `InvalidOrders` fault (§4.5).
- Other invalid gameplay orders (unknown IDs, unaffordable builds, unreachable targets) are safely ignored during turn resolution and reported in the next turn's `turn_log`.

### 3.4 Faults & Forfeits
- **Remote bots:** Send `"fault": true` on `POST /runs/:id/step` when your local bot fails (crash, timeout, invalid JSON).
  - *Stage 1 (`d41b5f7`):* Server preserves your previous `bot_state` and increments fault counters, while still executing `req.orders` as sent (`arena-bridge` sends empty orders).
  - **CHANGED (M4):** Server ignores `req.orders` and `req.bot_state` whenever `fault: true`, always substituting empty orders and preserving previous `bot_state`.
- **WASM bots (NEW M4):** Worker detects faults automatically (§4.5), substitutes empty orders, and preserves previous `bot_state`.
- **5 consecutive faults** forfeit the current game (opponent wins). Any clean turn resets the consecutive fault counter to `0`.

---

## 4. WASM Bot ABI (NEW M4)

### 4.1 Module Requirements
- Target: `wasm32-wasip1` command module exporting `_start` (standard `fn main()` in Rust).
- Allowed imports: `wasi_snapshot_preview1` only. Any other import is rejected at validation with `UnsupportedImport`.
- Maximum size: `4 MiB` uncompressed; upload must begin with the 8-byte WASM magic + v1 header (`00 61 73 6D 01 00 00 00`).

### 4.2 Invocation Model
On **every turn**, the worker:
1. Instantiates a **fresh WASM instance** (zero state persists in linear memory across turns; all memory must go through `bot_state`).
2. Feeds one compact `BotTurnRequest` JSON line + `\n` on `stdin`, then EOF.
3. Calls `_start` until return or `proc_exit`.
4. Reads `stdout`, trims whitespace, and parses **one** `BotTurnResponse` JSON object (emit compact single-line JSON + `\n` so your binary also works with `sim_cli arena-bridge`).

| WASI Surface | Behavior |
| :--- | :--- |
| `argv` | `["bot"]` |
| Environment | Empty |
| Filesystem | None (no preopens; file syscalls return `EBADF` / `ENOTCAPABLE`) |
| Network | None |
| `stderr` | Discarded in production (never stored or shown, even to the owner). `arena_worker local` optionally prints `stderr` for local debugging. |
| Clocks & sleep | `clock_time_get` returns `0`; `clock_res_get` returns constant `1_000_000` ns; `poll_oneoff` clock waits return `ENOSYS` (no 0-fuel sleep). |
| `random_get` | Single `ChaCha8Rng` stream per turn seeded from `HMAC-SHA256(ARENA_HMAC_SECRET, match_id \|\| empire_id \|\| year)`. Advances across calls within a turn; zero link to `universe.seed`. Standard `rand` / `getrandom` work out of the box. |
| Exit / panic | Returning from `main` or `proc_exit(0)` succeeds. `proc_exit(n != 0)` → `ExitNonZero`. Rust `panic!` → `TrapWasmFault`. |

### 4.3 Per-Turn Resource Limits
Fuel and epoch deadlines are configured on the store **before** module instantiation (bounding any WASM `start` section as well as `_start`).

| Resource | Limit | On violation |
| :--- | :--- | :--- |
| Fuel (deterministic WASM instruction budget) | `1,000,000,000` | `TrapOutOfFuel` |
| Wall-clock failsafe (epoch interruption) | `3,000 ms` | `Timeout` |
| Linear memory (max 1 memory) | `32 MiB` | `TrapOutOfMemory` |
| WASM stack | `512 KiB` | `TrapStackOverflow` |
| Tables | `1` table, `10,000` elements | Rejected at validation |
| `stdout` | `512 KiB` | `StdoutTooLarge` |
| `bot_state` | `64 KiB` | `BotStateTooLarge` |
| Compiled `.cwasm` artifact (worker local) | `32 MiB` | `CompiledTooLarge` at validation |

### 4.4 Determinism & Enabled Features
- Enabled: WASM MVP + `bulk-memory`, `mutable-globals`, `sign-extension`, `nontrapping-fptoint`, `multi-value`, `reference-types`, `simd128`.
- Disabled: `threads`, `relaxed-simd`, `memory64`, component model.
- **NaN canonicalization is enabled.** WASM execution is bit-identical across `x86_64` (Fly) and `aarch64` (local dev) for identical inputs and `ARENA_HMAC_SECRET`, provided no turn hits the wall-clock `Timeout` failsafe. *(Because production uses a secret `ARENA_HMAC_SECRET`, local re-runs with a different secret get different `random_get` bytes.)*

### 4.5 Fault Codes (`BotFaultCode`)
| Code | Meaning |
| :--- | :--- |
| `TrapOutOfFuel` | Per-turn fuel exhausted |
| `Timeout` | Per-turn wall-clock failsafe hit |
| `TrapOutOfMemory` | `32 MiB` linear memory limit hit |
| `TrapStackOverflow` | `512 KiB` WASM stack exhausted |
| `TrapWasmFault` | Any other trap (Rust panic, `unreachable`, OOB, div-by-zero) |
| `ExitNonZero` | `proc_exit(n)` with `n != 0` |
| `StdoutTooLarge` | `stdout > 512 KiB` |
| `InvalidJson` | `stdout` is not a valid `BotTurnResponse` |
| `InvalidOrders` | Order strings fail §3.3 validation |
| `BotStateTooLarge` | `bot_state > 64 KiB` |
| `SelfReported` | Remote bot sent `"fault": true` on `/step` |

### 4.6 Building a Rust WASM Bot
```bash
rustup target add wasm32-wasip1
cargo build --release --target wasm32-wasip1
# Output: target/wasm32-wasip1/release/<name>.wasm
```
Recommended release profile to stay well under `4 MiB`: `opt-level = "s"`, `lto = true`, `strip = true`, `codegen-units = 1`. [examples/arena_bots/rust_starter/](../examples/arena_bots/rust_starter/) compiles unchanged.

### 4.7 Local Testing Before Upload
`crates/arena_worker` is in the workspace (excluded from `default-members`; build via `cargo build --release -p arena_worker`). Run it locally on **your own trusted modules only** (never run untrusted third-party `.wasm` binaries outside an isolated VM):
```bash
arena_worker validate ./bot.wasm --prt it
arena_worker local ./bot.wasm --prt it --tier silver --pairs 1 --max-turns 40
```

---

## 5. Bots Endpoints

### 5.1 `GET /bots` (Bearer) — **CHANGED (M4)**
Query: `include_retired=true|false` (default `false`, **NEW M4**).

Response `200`:
```json
{
  "bots": [ArenaBot],
  "recent_series": [ArenaSeries],
  "active_series_id": 42
}
```
- `recent_series` returns up to `20` most recent series (in **M4**, includes series where any of your bots played as Bot A **or** Bot B).
- `can_upload_version` is computed server-side across the full lineage (including `retired` versions hidden when `include_retired=false`).
- `active_series_id` is your in-progress **interactive** remote run, or `null`.
- Owner-only fields `wasm` and `validation` are populated on `wasm_v1` bots (**NEW M4**).

### 5.2 `POST /bots` (Bearer) — **CHANGED (M4)**
Create a `remote_api` bot, update a `remote_api` bot, or edit `name`/`category` of an active/pending `wasm_v1` bot.

Body:
```json
{ "bot_id": null, "name": "OrbitMind", "prt": "It", "category": "algorithmic" }
```
- Omit `bot_id` (or `null`) to **create** a `remote_api` bot → `201` (`current_tier: "silver"`, rating `1500 ± 350`).
- Provide `bot_id` to **update** → `200`:
  - `remote_api`: increments `version`. Changing `prt` while the bot has an `in_progress` series returns `409 PRT_LOCKED`.
  - `wasm_v1` (**CHANGED M4**): edits `name` and `category` in place without bumping `version`. `prt` is optional on update; passing a different `prt` returns `409 PRT_IMMUTABLE_FOR_WASM` (upload a new version instead). Editing a `rejected` or `retired` bot returns `409 BOT_NOT_EDITABLE`.
- Errors: `400 VALIDATION`, `400 BOT_LIMIT_REACHED`, `403 FORBIDDEN`, `404 NOT_FOUND`, `409`.

### 5.3 `POST /bots/wasm` (Bearer): Upload New WASM Bot (v1) — **NEW (M4)**
```bash
curl -X POST "$HOST/api/arena/v1/bots/wasm?name=OrbitMind&prt=It&category=algorithmic" \
  -H "Authorization: Bearer $STARS_TOKEN" \
  -H "Content-Type: application/wasm" \
  --data-binary @target/wasm32-wasip1/release/orbit_mind.wasm
```
- Query: `name` (required, 2–32 chars), `prt` (required, stock PRT), `category` (optional, default `algorithmic`).
- Optional header `Idempotency-Key` (max 64 chars) deduplicates accidental double-clicks within 10 minutes.
- Web VM enforces `Content-Type: application/wasm` (`415`), size (`<= 4 MiB` → `413`), 8-byte WASM magic (`400 NOT_WASM`), per-user upload cap (`10/24 h` → `429 UPLOAD_LIMIT`), global daily worker job budget (`429 DAILY_GAUNTLET_LIMIT`), global WASM storage cap (`128 MiB` → `507 STORAGE_LIMIT`), and the **2-lineage cap** (`COUNT(DISTINCT lineage_id)` across `status IN ('active', 'pending_validation')` → `409 WASM_BOT_LIMIT`).
- Stores Zstd-compressed `.wasm` + SHA-256, sets `lineage_id = id`, `version = 1`, `status = "pending_validation"`, enqueues a `validate_bot` job, and wakes the Fly worker.
- Response `202 Accepted`: `ArenaBot`. Poll `GET /bots` or `GET /bots/:id` every ~3–5 s until `status` becomes `active` or `rejected` (cold worker wake typically takes ~10–30 s).

> **Lineages & versions:** Each upload creates a new `arena_bots` row (`version = max_version_in_lineage + 1`, shared `lineage_id`, `parent_bot_id` pointing to the previous active/latest version) with a **fresh rating (`1500 ± 350`)**. The previous `active` version stays online until the new upload passes validation, then is atomically `retired` (and its queued unclaimed series are cancelled). A rejected upload never disrupts your active bot.

### 5.4 `POST /bots/:id/versions` (Bearer): Upload New Version in Lineage — **NEW (M4)**
- `:id` must be a `wasm_v1` bot you own that is either the lineage's current `active` version, or its latest version if the lineage has no `active` version (re-checking the 2-lineage cap if resurrecting a non-active lineage).
- Query: `prt` (optional; defaults to `:id`'s PRT). Body: raw `application/wasm` (`<= 4 MiB`). `name` and `category` are inherited.
- Rejects with `409 VALIDATION_IN_PROGRESS` if any version in `lineage_id` is already `pending_validation`.
- Response `202 Accepted`: new `ArenaBot` (`pending_validation`).
- Errors: `400 NOT_WASM` / `VALIDATION`, `403`, `404`, `409 VALIDATION_IN_PROGRESS` / `NOT_LATEST_VERSION` / `WASM_BOT_LIMIT`, `413`, `415`, `429 UPLOAD_LIMIT` / `DAILY_GAUNTLET_LIMIT`, `507 STORAGE_LIMIT`.

### 5.5 `POST /bots/:id/retire` (Bearer) — **NEW (M4)**
- `remote_api`: fails with `409 ACTIVE_SERIES` if an interactive run is `in_progress`; otherwise sets `status = "retired"`.
- `wasm_v1`:
  - `active` → becomes `retired`; its `queued` unclaimed series (and matching worker jobs) are `cancelled` with no rating effect; any `in_progress` series finishes normally and is scored. Stored `.wasm` blob is purged once no `in_progress` series reference it.
  - `pending_validation` → if validation job is still `pending`, cancels it and marks bot `retired` (purging `.wasm`); if already leased by the worker, sets `retired` so activation is skipped when validation finishes.
  - Already `retired` → idempotent `200`.
  - `rejected` → `409 BOT_ALREADY_REJECTED`.
- Response `200`: `ArenaBot`.

### 5.6 `GET /bots/:id` (Public, Optional Bearer) — **NEW (M4)**
Response `200`:
```json
{
  "bot": ArenaBot,
  "recent_series": [ArenaSeries],
  "lineage": [ { "id": 51, "version": 2, "status": "active", "prt": "It" }, { "id": 37, "version": 1, "status": "retired", "prt": "It" } ]
}
```
- `recent_series` (up to `20`) includes series where the bot played as Bot A **or** Bot B.
- Owner-only fields (`wasm`, `validation`) are included iff a valid Bearer token for the bot's owner is sent.

---

## 6. Gauntlet Runs Endpoints

### 6.1 Gauntlet Tiers & Scoring
| Tier | Pairs (Games) | Opponents (1 mirrored pair each) | Map |
| :--- | :---: | :--- | :--- |
| Bronze | 4 (8) | Standard: Joat, Wm, He, It | Small, 96 stars |
| Silver (start) | 5 (10) | Hard: Joat, Wm, He, It, Ar | Small, 96 stars |
| Gold | 6 (12) | Expert: Wm, Ar; Cheeses: FrigateRush (Wm), EcoTurtle (Ca), PacketSpam (Pp), MineWall (Sd) | Small, 96 stars |
| Platinum | 8 (16) | Expert: Joat, Wm, He, Ss (Small, 96); Ca, Pp, It, Ar (Medium, 160) | Mixed |

- **Mirrored pair:** Same hidden seed played twice, bot as Empire 1 then Empire 2.
- **Pair score:** `1.0` (2–0), `0.0` (0–2); on a 1–1 split, `0.75` / `0.25` if combined normalized margin `>= +0.25` / `<= -0.25`, else `0.50`. Draws count `0.5` per game.
  - *Stage 1 (`d41b5f7`):* Abandon-forfeited incomplete pairs never receive the `0.75` margin bonus.
  - **CHANGED (M4):** 5-fault forfeit games also set `forfeited = true` and suppress the `0.75` margin bonus.
- **Series score (`score_a`):** Average pair score (trailing incomplete single game counts with weight `0.5` in live partial results).
- **Normalized margin:** `(bot_score - opp_score) / (bot_score + opp_score + 1)`.
- **Ranked:** `pair_count == pairs(tier) && max_turns == 500 && tier == bot.current_tier`. Otherwise practice (no tier/rating/best-score change).
- **On ranked completion:** `score_a >= 0.65` promotes; `<= 0.30` demotes; Glicko-2 updates against each pair's anchor rating.

### 6.2 `POST /runs` (Bearer) — **CHANGED (M4)**
Body:
```json
{ "bot_id": 37, "tier": "silver", "max_turns": 500, "practice_pairs": null }
```
- `tier`: optional, defaults to bot's `current_tier` (`403` if above `current_tier`).
- `max_turns`: `10..=500` (default `500`).
- `practice_pairs`: optional `1..=pairs(tier)`. Setting `practice_pairs < pairs(tier)` makes the run practice.
- **CHANGED (M4):** Bot must have `status == "active"` (`403 BOT_NOT_ACTIVE` otherwise). Interactive remote runs and worker runs do **not** block each other; running calibration/league series do **not** block `POST /runs`.

**`remote_api` bot (interactive) → `201 Created`:**
```json
{ "series_id": 42, "bot_id": 37, "tier": "silver", "ranked": true, "game_index": 0, "total_games": 10, "max_turns": 500, "turn_request": BotTurnRequest }
```

**`wasm_v1` bot (queued worker Gauntlet, NEW M4) → `202 Accepted`:**
```json
{ "series_id": 43, "bot_id": 51, "tier": "silver", "ranked": true, "total_games": 10, "max_turns": 500, "status": "queued", "runner": "worker" }
```
Poll `GET /series/:id` for live per-game updates.

Errors: `400 VALIDATION`, `403 FORBIDDEN` / `BOT_NOT_ACTIVE`, `404 NOT_FOUND`, `409 ACTIVE_SERIES`, `429 RATE_LIMITED` / `DAILY_GAUNTLET_LIMIT`.

### 6.3 `GET /runs/:id/turn` (Bearer, Interactive Only)
Re-fetches the current `BotTurnRequest` for an `in_progress` interactive run (restoring from checkpoint transparently if evicted).

Response `200`:
```json
{ "status": "playing", "series_id": 42, "game_index": 3, "total_games": 10, "games_completed": 3, "turn_request": BotTurnRequest }
```
Errors: `403`, `404`, `409 SERIES_NOT_ACTIVE` (or worker run).

### 6.4 `POST /runs/:id/step` (Bearer, Interactive Only)
Body:
```json
{ "game_index": 3, "year": 2417, "orders": EmpireOrders, "bot_state": "...", "fault": false }
```
- `game_index` and `year` must match the server's current turn (`409 TURN_MISMATCH` otherwise; recover via `GET /runs/:id/turn`).
- Not idempotent: retrying an already-committed turn returns `409 TURN_MISMATCH`.

Response `200` (`StepRunResponse`): always includes `status`, `series_id`, `game_index`, `total_games`, `games_completed`, plus:
| `status` | Additional fields |
| :--- | :--- |
| `"playing"` | `turn_request` (`BotTurnRequest`) |
| `"next_game"` | `completed_game` (`GameResultSummary`), `series_summary` (`ArenaSeries`), `turn_request` (turn 0 of next game, `bot_state: null`) |
| `"completed"` | `completed_game`, `series_summary`, optional `promoted_to` / `demoted_to` |

### 6.5 `POST /runs/:id/abandon` (Bearer) — **CHANGED (M4)**
- **Interactive run:**
  - *Ranked:* unplayed games count as forfeit losses (no `0.75` margin bonus on half-pairs), Glicko-2 updates, tier can hold or **demote** (never promote or update `best_*`), `series_played += 1`. Incomplete pairs stay replay-locked forever.
  - *Practice:* marks `abandoned` with no tier/rating/stat change.
  - *Already finished:* Stage 1 returns idempotent `200` with the existing `ArenaSeries`. (**CHANGED M4:** remains idempotent `200` if already `abandoned`/`cancelled`; returns `409 SERIES_NOT_ACTIVE` if `completed`/`failed`.)
- **Worker run (NEW M4):**
  - Allowed **only** for user-initiated `gauntlet_*` runs while `status == "queued"` → marks series and worker job `cancelled` with no rating effect.
  - Any claimed (`in_progress`) worker run, or any `calibration` / `league_1v1` series (even while `queued`), returns `409 RUN_NOT_ABANDONABLE`.
- Response `200`: `ArenaSeries`.

---

## 7. Leaderboard, Series & Replays Endpoints

### 7.1 `GET /leaderboard` (Public) — **CHANGED (M4)**
| Query | Values |
| :--- | :--- |
| `division` | **NEW (M4):** `gauntlet` (default) or `league_1v1` |
| `tier` | `all`, `bronze`, `silver`, `gold`, `platinum` (gauntlet only) |
| `prt` | `all` or a stock PRT |
| `category` | `all`, `algorithmic`, `llm`, `hybrid` |
| `kind` | **NEW (M4):** `all`, `remote_api`, `wasm_v1`, `house_native` |

Response `200`:
```json
{
  "division": "gauntlet",
  "bots": [ArenaBot],
  "replay_storage_bytes": 77234
}
```
*(Note: `"division"` is **NEW M4**.)*
- **`gauntlet`:** Active `remote_api`, `wasm_v1`, and `house_native` bots, sorted by `tier` desc, user bots before house bots, `best_series_score` desc, `best_margin` desc, `rating_1v1` desc, `id` asc (max `200`).
- **`league_1v1` (NEW M4):** Active `wasm_v1` + all `house_native` bots, sorted by `rating_1v1` desc, `rd_1v1` asc, `id` asc (max `200`). Bots with `rd_1v1 >= 90` have `provisional: true`.

### 7.2 `GET /series/:id` (Public) — **CHANGED (M4)**
Response `200`: `{ "series": ArenaSeries, "games": [ArenaGame] }`.
- Live partial results appear after each completed game.
- **NEW (M4):** League series populate `series.opponent`, and each game populates `opp_fault_count`, `forfeited`, and `fault_events`.

### 7.3 Replay Endpoints (Public, Pair-Locked)
| Endpoint | Returns |
| :--- | :--- |
| `GET /series/:id/games/:gi?turn_id=<year>&pov=omniscient\|empire:<n>` | Spectator game state (`seed: 0`, negative `game_id`). Omitting `turn_id` returns the final turn. (`empire_id=<n>` and `pov=all` are also accepted.) |
| `GET /series/:id/games/:gi/history` | `{ game_id, current_turn_id, nodes: [TurnNodeMeta] }` (`node.id == year`). Returns `200` with `nodes: []` if chunks were pruned. |
| `GET /series/:id/games/:gi/history/:year/replays?pov=...` | `{ game_id, turn_id, year, replays: [BattleReplay] }` |
| `GET /series/:id/games/:gi/score-history` | Per-turn score curves for both empires (**preserved forever even after chunk pruning**). |

- `403 FORBIDDEN`: mirrored pair is not yet complete.
- `410 REPLAY_PRUNED`: turn chunks for this series were pruned (`score-history` still returns `200`). *(Stage 1 also returns `410` for out-of-range `turn_id`; **CHANGED M4** returns `404` when chunks exist but `turn_id` is out of range.)*
- `404 NOT_FOUND`: unknown series, game, or turn year.
- **League games (NEW M4):** Both empires are labelled with their snapshotted bot names and PRTs; `pov=empire:<n>` works for either bot.

---

## 8. League 1v1 Rules (NEW M4)

| Rule | Value |
| :--- | :--- |
| Pool | All `active` `wasm_v1` bots + all `7` `house_native` anchors. |
| Pinned anchors | Standard (Joat) `1200`, Hard (Joat) `1500`, Expert (Wm) `1800`, FrigateRush (Wm) & PacketSpam (Pp) `1650`, EcoTurtle (Ca) & MineWall (Sd) `1600` (all `RD = 30`, never updated). |
| Calibration | Queued **alone** when a WASM version becomes `active`: `1` series of **3 mirrored pairs (6 games)** vs `Standard (Joat)`, `Hard (Joat)`, `Expert (Wm)` on Small maps (`96` stars, `500` turns). Updates `rating_1v1` only (`opponent: null`; does not change Gauntlet tier or `best_series_score`). |
| League pairing | **2 mirrored pairs (4 games)**: Pair 0 on Small (`96` stars), Pair 1 on Medium (`160` stars), `500` turns. |
| Rating | Glicko-2 (`τ = 0.5`), 1 result per mirrored pair. Both bots update atomically at completion (anchors stay pinned). `rating_before` / `rating_after` are stamped at completion. `rating_1v1` is shared across ranked Gauntlets, Calibration, and League 1v1. |
| Provisional | `rd_1v1 >= 90` (`provisional: true`), prioritized by the scheduler. |
| Scheduling | Event-driven (no periodic cron in v1). When a calibration or league series completes, the scheduler queues up to **8 pairings per event** for active bots with `RD >= 90` and fewer than **5** automatic `league_1v1` series, selecting closest rating weighted by RD. **Per-bot caps:** at most `2` queued/in-progress league series concurrently (`0` while calibration is pending/running), at most **5** self-initiated placement `league_1v1` series total (so extreme-rating bots outside the anchor band stop instead of looping forever), and at most **1** automatic league series per static `house_native` anchor. Existing active bots that have reached their 5-series placement cap remain eligible as opponents when new `wasm_v1` bots join. Same-owner bots **may** be paired; a bot will not repeat the same `wasm_v1` opponent within its last `3` series. |
| Global queue cap | Max `32` pending worker series globally (excess pairings wait for the next completion event). |

**Canonical League Perspective Rules:**
- Every league `ArenaSeries` is stored from **Bot A's** (`series.bot_id`) perspective; `series.opponent` describes **Bot B**.
- `GET /bots`, `GET /bots/:id`, and `GET /leaderboard` include series where a bot played as **either** Bot A or Bot B (`bot_id = :id OR opponent_bot_id = :id`).
- When displaying a league series from Bot B's perspective (`series.bot_id != viewed_bot_id`):
  - Wins and losses swap (`bot_b_wins = bot_losses`, `bot_b_losses = bot_wins`).
  - `score_b = 1.0 - score_a`, `mean_margin_b = -mean_margin`.
  - In `ArenaGame`, `bot_empire_id` is Bot A's empire ID; Bot B's empire ID is `3 - bot_empire_id`.
- On league completion, `series_played` increments by `1` for **both** non-anchor bots.

---

## 9. Object Reference

### 9.1 `ArenaBot` — **CHANGED (M4)**
| Field | Type | Notes |
| :--- | :--- | :--- |
| `id` | int | |
| `user_id` | int | Deprecated in public responses (tracked for removal in backlog). |
| `owner_username` | string | `"Gaseous Orbs"` for house anchors. |
| `name` | string | |
| `version` | int | `remote_api`: bumped on edits. `wasm_v1`: 1-based version within lineage. |
| `lineage_id` | int or null | **NEW (M4):** immutable lineage identifier for `wasm_v1` (equals v1's `id`). `null` for non-WASM. |
| `parent_bot_id` | int or null | **NEW (M4):** version this upload succeeded. |
| `kind` | enum | `remote_api`, `wasm_v1` (**NEW**), `house_native` |
| `category` | enum | `algorithmic`, `llm`, `hybrid` |
| `prt` | string | Stock PRT code (`He`, `Ss`, `Wm`, `Ca`, `Is`, `Sd`, `Pp`, `It`, `Ar`, `Joat`). |
| `current_tier`, `best_tier` | enum | `bronze`, `silver`, `gold`, `platinum` |
| `status` | enum | `active`, `pending_validation` (**NEW**), `rejected` (**NEW**), `retired` (**NEW**) |
| `reject_code` | enum or null | §9.6 |
| `rating_1v1`, `rd_1v1` | float | Glicko-2 rating and deviation. |
| `provisional` | bool | **NEW (M4):** `rd_1v1 >= 90.0`. |
| `series_played` | int | Ranked series count. *(Stage 1 also counts completed practice runs; **CHANGED M4** counts ranked/calibration/league only.)* |
| `best_series_score`, `best_margin` | float | Ranked Gauntlet bests. |
| `created_at`, `updated_at` | timestamp | |
| `active_series`, `latest_series` | `ArenaSeries` or null | |
| `wasm` | object or absent | **NEW (M4), owner-only:** `{ sha256, size_bytes, uploaded_at }`. |
| `validation` | `ValidationReport` or absent | **NEW (M4), owner-only.** |

### 9.2 `ArenaSeries` — **CHANGED (M4)**
| Field | Type | Notes |
| :--- | :--- | :--- |
| `id`, `bot_id`, `user_id` | int | |
| `bot_name`, `bot_prt`, `bot_category` | string | Snapshotted at series creation. |
| `owner_username` | string | |
| `tier` | enum | Gauntlet tier (informational for calibration/league). |
| `mode` | string | `gauntlet_bronze`..`gauntlet_platinum`, `calibration` (**NEW**), `league_1v1` (**NEW**) |
| `runner` | enum | **NEW (M4):** `remote` or `worker` |
| `status` | enum | `in_progress`, `completed`, `abandoned`; **NEW (M4):** `queued`, `cancelled`, `failed` |
| `ranked` | bool | Always `true` for `calibration` and `league_1v1`. |
| `games_total`, `games_completed` | int | *(Note: `POST /runs` and `/step` use `total_games` for this count.)* |
| `bot_wins`, `bot_losses`, `draws` | int | From Bot A's perspective. |
| `score_a`, `mean_margin` | float | From Bot A's perspective. |
| `promoted_to`, `demoted_to` | enum or null | Gauntlet only. |
| `rating_before`, `rating_after` | float or null | **NEW (M4):** Bot A's rating before/after completion (stamped atomically at completion). |
| `opponent` | object or null | **NEW (M4), `league_1v1` only:** `{ bot_id, bot_name, owner_username, prt, kind, rating_before, rating_after }`. |
| `max_turns` | int | |
| `started_at`, `completed_at`, `updated_at` | timestamp | |

### 9.3 `ArenaGame` — **CHANGED (M4)**
`series_id`, `game_index`, `pair_index`, `bot_empire_id`, `opp_prt`, `opp_label`, `map_size`, `num_planets`, `opp_difficulty` (**CHANGED M4:** nullable — `null` when opponent is `wasm_v1`), `opp_cheese`, `status` (`pending`, `in_progress`, `completed`, `abandoned`; **NEW M4:** `cancelled`, `failed`), `winner_empire`, `bot_score`, `opp_score`, `final_year`, `bot_planets`, `opp_planets`, `fault_count`, `opp_fault_count` (**NEW M4**), `forfeited` (**NEW M4**, bool), `fault_events` (**NEW M4**, `[FaultEvent]`), `replay_unlocked`, `has_turn_chunks`, `has_score_curve`, `completed_at`. *(Seed is never serialized.)*

### 9.4 `GameResultSummary` (returned in `StepRunResponse.completed_game`)
`game_index`, `pair_index`, `bot_empire_id`, `opp_prt`, `opp_label`, `map_size`, `winner_empire`, `bot_score`, `opp_score`, `final_year`, `bot_planets`, `opp_planets`, `fault_count`, `forfeited` (**NEW M4**).

### 9.5 `ValidationReport` & `FaultEvent` (NEW M4)
`ValidationReport` (owner-only — numbers and enums only, zero bot text):
```json
{
  "status": "passed",
  "reject_code": null,
  "fault_code": null,
  "turns_run": 4,
  "max_fuel_used": 18234567, "fuel_limit": 1000000000,
  "peak_memory_bytes": 4194304, "memory_limit_bytes": 33554432,
  "max_stdout_bytes": 2048, "stdout_limit_bytes": 524288,
  "compiled_size_bytes": 2311040,
  "validated_at": "2026-12-26 10:04:11"
}
```
`FaultEvent`: `{ "empire_id": 2, "year": 2455, "code": BotFaultCode }`.

### 9.6 `RejectCode` (NEW M4)
| Code | Meaning |
| :--- | :--- |
| `WasmInvalid` | Fails WASM bytecode validation |
| `UnsupportedImport` | Imports anything outside `wasi_snapshot_preview1` |
| `UnsupportedFeature` | Uses disabled WASM features (`threads`, `memory64`, `relaxed-simd`, etc.) |
| `NoStartExport` | Missing `_start` export |
| `CompileTimeout` | Subprocess compilation exceeded `60 s` validation cap (`90 s` for already-validated series runs; worker env-overrideable) |
| `CompileOutOfMemory` | Subprocess compilation exceeded `256 MiB` |
| `CompiledTooLarge` | Compiled `.cwasm` exceeded `32 MiB` |
| `SmokeTestFault` | A turn of the 4-turn smoke test faulted (see `validation.fault_code`) |
| `WorkerError` | Validation infrastructure failed 3 attempts — re-upload |

---

## 10. Lifecycles

### 10.1 WASM Bot Version
```mermaid
stateDiagram-v2
  [*] --> pending_validation: upload
  pending_validation --> active: validation accepted (auto-retires prior active in lineage)
  pending_validation --> rejected: validation rejected or WorkerError
  pending_validation --> retired: owner retires
  active --> retired: newer version activated or owner retires
  rejected --> [*]
  retired --> [*]
```

### 10.2 Series
```mermaid
stateDiagram-v2
  [*] --> in_progress: interactive POST /runs
  [*] --> queued: worker run (gauntlet, calibration, league_1v1)
  queued --> in_progress: worker claims job
  queued --> cancelled: owner abandons queued gauntlet OR bot retired
  in_progress --> completed: last game finished
  in_progress --> abandoned: interactive abandon
  in_progress --> failed: worker job failed 3 attempts
  completed --> [*]
  abandoned --> [*]
  cancelled --> [*]
  failed --> [*]
```

---

## 11. Error Catalogue

Machine-readable `code` fields are returned on Arena application errors (**NEW M4**).

| HTTP | `code` | When |
| :---: | :--- | :--- |
| 400 | `VALIDATION` | Invalid name, PRT, category, tier, `max_turns`, `practice_pairs`, `bot_state > 64 KiB`, or order strings |
| 400 | `NOT_WASM` | Upload missing 8-byte WASM magic/version header |
| 400 | `BOT_LIMIT_REACHED` | 20 non-retired remote bots reached |
| 401 | `UNAUTHORIZED` | Missing or invalid Bearer token |
| 403 | `FORBIDDEN` | Not owner, tier above `current_tier`, or replay pair locked |
| 403 | `BOT_NOT_ACTIVE` | `POST /runs` on a `pending_validation`, `rejected`, or `retired` bot |
| 404 | `NOT_FOUND` | Unknown bot, series, game, or turn year |
| 409 | `ACTIVE_SERIES` | Active interactive run or queued/running worker Gauntlet already exists |
| 409 | `TURN_MISMATCH` | Step `(game_index, year)` does not match current turn |
| 409 | `SERIES_NOT_ACTIVE` | Step/turn on finished series, or abandon on `completed`/`failed` series |
| 409 | `PRT_LOCKED` | Remote bot PRT edit while series is `in_progress` |
| 409 | `PRT_IMMUTABLE_FOR_WASM` | PRT edit on a `wasm_v1` bot |
| 409 | `BOT_NOT_EDITABLE` | Metadata edit on a `rejected` or `retired` bot |
| 409 | `BOT_ALREADY_REJECTED` | Retiring an already-rejected bot |
| 409 | `WASM_BOT_LIMIT` | 2 WASM lineages (`active` + `pending_validation`) already in use |
| 409 | `VALIDATION_IN_PROGRESS` | Another version in this lineage is already `pending_validation` |
| 409 | `NOT_LATEST_VERSION` | `POST /bots/:id/versions` against neither the active nor latest version |
| 409 | `RUN_NOT_ABANDONABLE` | Abandoning a claimed worker run, or any `calibration`/`league_1v1` series |
| 410 | `REPLAY_PRUNED` | Turn chunks pruned (`score-history` still returns `200`) |
| 413 | `PAYLOAD_TOO_LARGE` | Upload (`> 4 MiB`) or step (`> 4 MiB`) body too large |
| 415 | `VALIDATION` | Missing or unsupported `Content-Type` header (`application/wasm` or `application/json`) |
| 429 | `RATE_LIMITED` | Per-user 10/s token bucket exhausted |
| 429 | `UPLOAD_LIMIT` | Per-user `10` WASM uploads / 24 h reached |
| 429 | `DAILY_GAUNTLET_LIMIT` | Per-user `12` worker Gauntlets / 24 h (or global daily worker budget) reached |
| 500 | `INTERNAL` | Unexpected server error |
| 507 | `STORAGE_LIMIT` | Global `128 MiB` stored WASM blob cap reached |
