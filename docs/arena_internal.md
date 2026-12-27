# Gaseous Orbs! AI Arena — Internal Worker API, Security & Operations (v1)

> **Status:** Live specification for **Stage 2 (M4 / M5)**. Zero secrets live in this file; it documents the internal worker protocol, schema invariants, threat model, and Fly.io operations so the security boundary is transparent and auditable.
>
> Public bot-author API documentation lives in [arena_api.md](arena_api.md).

---

## 1. Architecture & Crate Boundary

```mermaid
flowchart LR
  Author["Bot author"]
  subgraph Web["Fly Web VM (256 MB, shared-cpu-1x): System of Record"]
    API["/api/arena/v1 (public)"]
    IAPI["/api/arena/internal/v1 (worker only)"]
    DB[("arena.db (WAL)")]
    API --> DB
    IAPI --> DB
  end
  subgraph Worker["Ephemeral Fly Worker VM (512 MB–1 GB Firecracker): Untrusted Execution"]
    W["arena_worker + wasmtime"]
  end
  Author -->|"remote_api / .wasm upload"| API
  API -.->|"Fly Machines wake (debounced 30s)"| W
  W -->|"Fly .internal / HTTPS"| IAPI
```

- **`crates/arena_worker`** lives in the root Cargo workspace but is **excluded from `default-members`**. `crates/server` never depends on `crates/arena_worker` or `wasmtime`, keeping the `256 MB` web image small and free of JIT/WASM dependencies.
- **System of record:** Because Fly volumes are single-attach, `/data` (`stars.db` + `arena.db`) stays mounted exclusively on the web VM. The worker has no volume and never opens SQLite; it talks strictly to `/api/arena/internal/v1/*`.
- **Shared match engine:** Move the core turn/house-AI/chunking loop into `crates/arena_core` in M4 so `server`, `sim_cli`, and `arena_worker` share one implementation (including `validate_orders_strings`).

---

## 2. Internal Worker API (`/api/arena/internal/v1`)

### 2.1 Authentication & Fencing Headers
- `Authorization: Bearer <ARENA_WORKER_SECRET>` (constant-time compare; secret must be `>= 256` bits of entropy). If `ARENA_WORKER_SECRET` is unset, **every `/api/arena/internal/v1/*` route returns `404`**.
- `X-Arena-Worker-Id: <machine_id>` (for logs and diagnostics).
- `X-Arena-Lease-Token: <opaque_128bit_hex>` — returned by `POST /jobs/claim` and **required** on every job-scoped call (`heartbeat`, `GET /bots/:id/wasm`, `validation`, `chunks`, `result`, `complete`, `fail`). Any mismatch returns `409 LEASE_LOST`. This prevents a restarted or paused worker reusing the same Fly machine ID from corrupting a newer lease.

### 2.2 Worker Execution Loop
```mermaid
sequenceDiagram
  participant W as arena_worker
  participant HB as Background Heartbeat Task (30s)
  participant S as Server (internal API)
  loop until 204 or batch cap
    W->>S: POST /jobs/claim
    S-->>W: 200 Job (lease_token, lease_secs=120) or 204 empty
    W->>HB: start heartbeat(job_id, lease_token)
    Note over HB,S: Every 30s throughout compile + all games; 409 LEASE_LOST cancels job via epoch/flag
    W->>S: GET /bots/:bot_id/wasm?job_id=…
    S-->>W: raw .wasm (X-Wasm-Sha256)
    alt validate_bot
      W->>W: compile in subprocess (256 MiB / 60s) + 4-turn smoke test (caches .cwasm on accept)
      W->>S: POST /jobs/:id/validation
    else run_series
      loop each game not in completed_game_indices
        W->>S: PUT /jobs/:id/games/:gi/chunks/:ci (every 10 turns)
        W->>S: POST /jobs/:id/games/:gi/result
      end
      W->>S: POST /jobs/:id/complete
    end
    W->>HB: stop heartbeat
  end
  W->>W: exit 0 (ephemeral Fly machine stops)
```

### 2.3 `POST /jobs/claim`
Atomically:
1. Sweeps expired `leased` jobs (`lease_expires_at < now`):
   - If `attempt >= 3`, transitions job to `failed` (and series to `failed` with no rating effect, or bot to `rejected` with `reject_code: "WorkerError"`). This prevents OOM/crash poison-pill infinite loops.
   - Otherwise resets job to `pending`.
2. Claims the highest-priority `pending` job:
   - Priority order: **`validate_bot` > `calibration` > `gauntlet_*` > `league_1v1`**, oldest first within each tier.
3. Increments `attempt = attempt + 1`, generates a fresh 128-bit `lease_token`, sets `lease_expires_at = now + 120s`, and transitions `arena_series.status` from `queued` to `in_progress` (if `run_series`).
4. Returns `204 No Content` if no claimable job exists (worker exits `0`).

Response `200` (`run_series`):
```json
{
  "job_id": 91,
  "kind": "run_series",
  "attempt": 1,
  "lease_token": "8e3a91c4f0...",
  "lease_secs": 120,
  "limits": {
    "fuel_per_turn": 1000000000,
    "wall_ms_per_turn": 3000,
    "memory_bytes": 33554432,
    "stack_bytes": 524288,
    "stdout_bytes": 524288,
    "bot_state_bytes": 65536,
    "cwasm_max_bytes": 33554432,
    "compile_timeout_secs": 90,
    "compile_memory_bytes": 268435456,
    "max_consecutive_faults": 5
  },
  "validate_bot": null,
  "run_series": {
    "series_id": 77,
    "mode": "gauntlet_silver",
    "max_turns": 500,
    "seat_a": { "kind": "wasm_v1", "bot_id": 51, "name": "OrbitMind", "prt": "It", "wasm_sha256": "9f…" },
    "games": [
      {
        "game_index": 0,
        "pair_index": 0,
        "seed": 1234567,
        "map_size": "small",
        "num_planets": 96,
        "empire_of": { "A": 1, "B": 2 },
        "seat_b": { "kind": "house_native", "bot_id": 2, "name": "Hard (Joat)", "prt": "Joat", "difficulty": "Hard", "cheese": null }
      }
    ],
    "completed_game_indices": []
  }
}
```
- Per-game `seat_b` uniformly supports `gauntlet_*`, `calibration` (different house AI per pair), and `league_1v1` (same `wasm_v1` or `house_native` opponent across all 4 games).
- `completed_game_indices` lets a retried attempt skip already-completed games; half-finished games replay from turn 0.
- For `kind: "validate_bot"`, `run_series` is `null` and `validate_bot` is:
  ```json
  { "bot_id": 51, "prt": "It", "wasm_sha256": "9f…", "wasm_size_bytes": 812345, "smoke_turns": 4, "smoke_seed": 998877 }
  ```

### 2.4 `POST /jobs/:job_id/heartbeat`
- Requires `X-Arena-Lease-Token`.
- Extends `lease_expires_at = now + 120s` and returns `200 { "lease_secs": 120 }`.
- Returns `409 LEASE_LOST` if the lease was superseded or the job is no longer `leased`; worker immediately aborts the active execution via epoch interruption / cancellation flag.

### 2.5 `GET /bots/:bot_id/wasm?job_id=<id>`
- Requires `X-Arena-Lease-Token` matching an active lease on `job_id`.
- Allowed **only** if `bot_id` is the validation target or a seat in `job_id`; otherwise `403`.
- Streams raw `application/wasm` bytes (decompressed on `spawn_blocking` with a `4 MiB` hard cap) with header `X-Wasm-Sha256`. Worker verifies the SHA-256 before compiling.

### 2.6 `POST /jobs/:job_id/validation`
Body: `{ "outcome": "accepted" | "rejected", "reject_code": RejectCode | null, "report": ValidationReport }`.
- **Idempotent** if retried with the same `lease_token` that completed this job (`200`).
- During `validate_bot`, deterministic compilation defects (`CompileTimeout`, `CompileOutOfMemory`, `CompiledTooLarge`) are reported here with `outcome: "rejected"` (no retries).
- On `accepted`:
  - If the bot was retired by its owner while validation was running, stores the report and leaves status `retired` (purging `wasm_blob_zst`).
  - Otherwise atomically sets `status = 'active'`, retires any prior `active` bot in the same `lineage_id` (cancelling its `queued` unclaimed series & jobs), and enqueues **only** a `calibration` series (3 mirrored pairs vs Standard/Hard/Expert).
- On `rejected`: sets `status = 'rejected'`, stores `reject_code` + `report`, and **NULLs out `wasm_blob_zst`** immediately to reclaim `/data` disk space.

### 2.7 `PUT /jobs/:job_id/games/:gi/chunks/:ci?start_year=2400&end_year=2409&battle_years=2403,2407`
- Body: `application/zstd` turn chunk (`<= 8 MiB`), written without decompressing on the web VM.
- Server validates:
  - Active `X-Arena-Lease-Token`.
  - 4-byte Zstd frame magic (`28 B5 2F FD`) before storing; spectator/summary decompression enforces `window_log_max = 22` (`4 MiB` window) and `16 MiB` output cap.
  - `gi` belongs to the series and game `gi` is **not** already `completed` (`409` if already completed).
  - Strict chunk alignment: `start_year == 2400 + ci * 10` and `start_year <= end_year <= min(start_year + 9, 2400 + max_turns)`.
  - `battle_years` (optional comma-separated list): `<= 10` unique integers, each inside `[start_year, end_year]`.
- Idempotent (`INSERT OR REPLACE`) while game `gi` is incomplete.

### 2.8 `POST /jobs/:job_id/games/:gi/result`
Body:
```json
{
  "winner_empire": 1,
  "final_year": 2620,
  "forfeited": false,
  "scores": { "1": 5120, "2": 3310 },
  "planets": { "1": 31, "2": 12 },
  "fault_counts": { "1": 0, "2": 2 },
  "fault_events": [ { "empire_id": 2, "year": 2455, "code": "TrapOutOfFuel" } ],
  "score_curve": [ArenaScorePoint],
  "battle_summaries": [ArenaTurnBattleSummary]
}
```
- Server validates:
  - Active `X-Arena-Lease-Token`.
  - `winner_empire` is `null`, `1`, or `2`; `2400 <= final_year <= 2400 + max_turns`.
  - `scores`, `planets`, `fault_counts` contain keys `"1"` and `"2"` only.
  - `fault_events.len() <= 2 * max_turns`, each with `empire_id in {1, 2}`, `year in 2400..=final_year`, valid `BotFaultCode`.
  - `score_curve.len() <= max_turns + 1` with strictly increasing years in `2400..=final_year`.
  - `battle_summaries.len() <= max_turns + 1` with strictly increasing years in `2400..=final_year`, `<= 64` battles per turn, single-line `location_label` (`<= 96` chars), and `winner_empire in {null, 1, 2}`. Stored in `arena_game_battle_summaries` (and computed on demand from chunks if absent for older games).
- **Orphaned chunk cleanup:** Atomically deletes any chunks for `(series_id, gi)` with `end_year > final_year` (protects against an earlier crashed attempt leaving future chunks).
- Marks game `gi` `completed` and updates partial series scores + pair replay unlocks.
- **Idempotency:** If game `gi` is already `completed`, compares `(winner_empire, final_year, forfeited, scores, planets, fault_counts)`; matching repeat returns `200`, mismatch returns `409`.

### 2.9 `POST /jobs/:job_id/complete`
- Requires all games in the series to be `completed` (`409` otherwise).
- **Idempotent** if retried with the same `lease_token` that completed this job (`200` with saved `ArenaSeries`).

### 2.10 Human-vs-WASM Interactive Turns (`kind = "human_turn"`)
- **Priority:** `PRIORITY_HUMAN_TURN = 500` (preempts `validate_bot = 400`, `calibration = 300`, `gauntlet = 200`, `league_1v1 = 100`).
- **Claim long-polling:** `POST /jobs/claim` accepts optional `?kind=human_turn` and `?wait_secs=0..25`. The server wakes waiting claims via `tokio::sync::Notify` when jobs are enqueued.
- **Stay-warm & preemption:** `arena_worker run` keeps a shared `WorkerRuntime` (reusable Wasmtime `Engine` + bounded 16-entry in-memory `Module` LRU cache over `/tmp/arena_cwasm_cache`) alive for `ARENA_WORKER_IDLE_SECS` (default `300s`). Between Arena games inside `execute_series_job`, the worker drains up to `8` pending `human_turn` jobs via `?kind=human_turn&wait_secs=0` while keeping the series heartbeat alive.
- **Submit:** `POST /jobs/:job_id/human-turn` accepts `{ "results": [HumanTurnSeatResult] }`. Server validates orders, designs, and `bot_state`, persists `wasm_bot_states` inside `UniverseState` (automatic timeline rewind/forking; stripped on export/import), emits `TurnEvent::WasmBotNotice` on bot faults/upgrades/fallbacks, resolves the turn if `current_turn_id` still matches, and marks the job `done`.
- **Mid-game fallback:** If a bot version is retired/purged, the server prefers the latest active `wasm_v1` version in the same lineage with matching stock PRT; otherwise it permanently downgrades that seat to House Hard AI with a turn-log notice.
- **Public discovery:** `GET /api/arena/v1/playable-bots` returns `{ worker_enabled, bots }` listing active `wasm_v1` bots with stored binaries.
- Atomically inside SQLite:
  - Updates Glicko-2 ratings for Bot A (and Bot B if `league_1v1` and non-anchor), stamping `rating_before` and `rating_after`.
  - Applies Gauntlet tier promotion/demotion if `mode LIKE 'gauntlet_%'` and `ranked`.
  - Increments `series_played` for non-anchor seats.
  - Runs the event-driven league scheduler on `calibration` and `league_1v1` completions only (not `gauntlet_*`): up to `8` new pairings for `RD >= 90` bots, respecting the `5`-series automatic placement cap per bot (`MAX_AUTO_LEAGUE_SERIES_PER_BOT`), at most `1` automatic series per static `house_native` anchor, bidirectional `NO_REPEAT_WINDOW = 3` against `wasm_v1` opponents, per-bot cap of `2` pending league series (`0` during calibration), and global queue cap of `32`.
  - Purges `wasm_blob_zst` for any `retired` participant that now has zero `in_progress` series left.
  - Prunes `arena_turn_chunks` to `STARS_ARENA_REPLAY_BUDGET_MB`.
- Response `200`: `ArenaSeries`.

### 2.10 `POST /jobs/:job_id/fail`
Body: `{ "code": WorkerFailCode, "retryable": true|false }`.
- `WorkerFailCode`: `WasmFetchFailed`, `WasmHashMismatch`, `CompileTimeout` (during `run_series` only), `CompileOutOfMemory` (during `run_series` only), `WorkerInternalError`.
- If `retryable && attempt < 3`, returns job to `pending`; otherwise marks job `failed` (series → `failed` with no rating/tier effect; `validate_bot` → bot `rejected` with `reject_code: "WorkerError"` and `wasm_blob_zst` purged).

---

## 3. Worker Job Lifecycle & Schema Notes

```mermaid
stateDiagram-v2
  [*] --> pending
  pending --> leased: claim (attempt += 1, new lease_token)
  pending --> cancelled: queued gauntlet abandoned OR bot retired
  leased --> leased: heartbeat
  leased --> pending: lease expired OR retryable fail (attempt < 3)
  leased --> done: validation OR complete
  leased --> failed: non-retryable fail OR lease expired at attempt == 3
  cancelled --> [*]
  done --> [*]
  failed --> [*]
```

Key M4 `arena.db` changes (clean forward schema, no legacy shims):
- Replace `idx_arena_series_one_active_per_user` with two scoped indexes:
  - `ON arena_series(user_id) WHERE runner = 'remote' AND status = 'in_progress'`
  - `ON arena_series(user_id) WHERE runner = 'worker' AND mode LIKE 'gauntlet_%' AND status IN ('queued', 'in_progress')`
- Add `lineage_id`, `parent_bot_id`, `validation_json` on `arena_bots`, and sibling table `arena_bot_artifacts (bot_id PRIMARY KEY, wasm_sha256, raw_size_bytes, wasm_blob_zst, uploaded_at)` so bot listings never touch multi-MB blobs.
- Add `arena_jobs (id, kind, priority, status, series_id, bot_id, payload_json, attempt, lease_token, claimed_by, lease_expires_at, fail_code, created_at, updated_at)`.
- Add `arena_game_battle_summaries (series_id, game_index, battles_json)` as a derived cache of lossless 1v1 battle site/loss summaries powering replay timelines and turning-point highlights even after turn chunks are pruned.
- Add `runner`, `opp_bot_id`, `opp_bot_name`, `opp_bot_owner_username`, `opp_bot_prt`, `opp_bot_kind`, `rating_before`, `rating_after`, `opp_rating_before`, `opp_rating_after` on `arena_series` (plus index on `opp_bot_id` so Bot B queries are fast).
- Add `forfeited`, `opp_fault_count`, `fault_events_json` on `arena_series_games`, and make `opp_difficulty` nullable for `wasm_v1` opponents.
- Expired worker leases are swept (and pending jobs re-wake the Fly worker) at server startup, on a 60 s background timer while awake, and opportunistically (throttled to 30 s) on `GET /api/arena/v1/bots` and `GET /api/arena/v1/series/:id`, in addition to `POST /jobs/claim`.

---

## 4. Security & Threat Model

| Boundary | Threat | Mitigation |
| :--- | :--- | :--- |
| **Web VM ← Upload** | Malformed WASM / parser bug / RAM OOM on 256 MB VM | Web VM never parses or runs WASM (`wasmparser` intentionally excluded). Checks only `<= 4 MiB` size + 8-byte magic, runs Zstd compression on `spawn_blocking` behind a **2-permit upload semaphore**. |
| **1 GB `/data` volume ← Upload flood** | Filling `/data` shared with live `stars.db` | Per-user cap (`10` uploads / 24 h), global WASM blob cap (`128 MiB` → `507`), `2`-lineage cap counting `active + pending_validation`, immediate purge of `wasm_blob_zst` on `rejected` and on `retired` with no active series. |
| **`.wasm` vs `.cwasm`** | Precompiled native code injection (`Module::deserialize` is `unsafe`) | Only `.wasm` is ever accepted or stored on the server. `.cwasm` is compiled on the worker for its own CPU arch in a private temp dir (`<= 32 MiB`) and cached locally inside a `0o700`, owner-checked LRU dir (default `128 MiB`, keyed by `(wasm_sha256, engine_fingerprint)`). |
| **Bot → Worker host** | JIT bug / sandbox escape / DoS / 0-fuel sleep | Current `wasmtime` with timely security updates; fuel (`1B`) + epoch (`3000 ms`) set **before** `linker.instantiate()`; `32 MiB` memory (`max_wasm_memories(1)`), `512 KiB` stack, `1` table / `10k` elems, `512 KiB` stdout; null stderr; zero FS/net/env; `clock_res_get` stubbed and `poll_oneoff` disabled (`ENOSYS`); subprocess compile (`256 MiB` / `60 s` validation, `90 s` series). Worker is a **separate ephemeral Firecracker microVM** with no volume, no public ports, and no user data. |
| **Compromised worker → Web VM** | Forged results, decompression bomb on spectator replay, DB/account access | `ARENA_WORKER_SECRET` (`>= 256` bits, constant-time compare) is scoped solely to `/api/arena/internal/v1/*` (zero access to `stars.db` or user accounts); WASM download gated to currently leased `job_id`; strict range checks on chunks/results; **bounded Zstd chunk decoder (`16 MiB` uncompressed cap, NEW M4)** behind the 2-permit decode semaphore; shared order string validation + UI HTML escaping. |
| **Sybil accounts → Fly billing DoS** | Unauthenticated `/api/auth/register` spamming worker wakes/jobs | Per-user caps (`12` worker Gauntlets/24 h, `10` uploads/24 h) **plus a global daily worker job cap** (configurable `ARENA_MAX_DAILY_WORKER_JOBS`, default e.g. `200`), global `32`-job queue cap, and debounced Fly wake (at most 1 wake / 30 s). |
| **Internal transport** | Token/seed sniffing in transit | Use HTTPS (`https://<web-app>.fly.dev`) over the Fly proxy with TLS (`.internal` DNS vanishes when the web machine suspends and is IPv6-only while `Dockerfile` binds `0.0.0.0:8080`; see §5). |
| **Operator / Raspberry Pi host** | Running untrusted user `.wasm` on developer hardware | **Hard operational rule:** Never download, unpack, compile, or execute public/user-uploaded `.wasm` (including artifacts from production `arena.db` backups) on the Raspberry Pi or developer workstations. Local `arena_worker` is strictly for trusted first-party code and synthetic `.wat` tests. |
| **Fly API token** | Broad org privileges on web VM | Scoped deploy token restricted strictly to the worker app (`ARENA_FLY_WORKER_APP`). |

---

## 5. Deployment & Configuration (NEW M5)

| Env Var | Where | Purpose |
| :--- | :--- | :--- |
| `STARS_ARENA_DB_PATH` | Web | `arena.db` path (default: sibling of `STARS_DB_PATH`). *(Existing)* |
| `STARS_ARENA_REPLAY_BUDGET_MB` | Web | Replay chunk pruning budget (default `250`). *(Existing)* |
| `ARENA_WORKER_SECRET` | Web + Worker | Internal API bearer secret (`>= 32` random bytes). Unset disables Stage 2 routes (`404`). |
| `ARENA_HMAC_SECRET` | Worker | *(Optional)* Secret seeding per-turn WASI `random_get`. When omitted during `arena_worker run`, a fresh random 32-byte key is generated per boot via `OsRng`. |
| `ARENA_SERVER_URL` | Worker | Web server base URL (`https://gaseous-orbs.fly.dev` on Fly so HTTPS wakes suspended web machines and works with IPv4 `0.0.0.0:8080`). |
| `ARENA_FLY_WORKER_APP`, `ARENA_FLY_WORKER_MACHINE_ID`, `ARENA_FLY_API_TOKEN` | Web | Best-effort Fly Machines wake (`POST /v1/apps/<app>/machines/<id>/start`, debounced 30 s). Unset = no-op for local dev. |
| `ARENA_MAX_DAILY_WORKER_JOBS` | Web | Global rolling 24 h cap on queued worker jobs (default `200`). |
| `ARENA_MAX_WASM_STORAGE_MB` | Web | Global cap on stored `wasm_blob_zst` bytes (default `128`). |
| `ARENA_MAX_DAILY_HUMAN_TURNS` | Web | Global rolling 24 h cap on `human_turn` jobs for interactive games vs WASM bots (default `2000`). |
| `ARENA_WORKER_IDLE_SECS` | Worker | *(Optional)* Stay-warm idle window after the last job before exiting cleanly (default `300`; `0` or `--once` exits immediately). |
| `ARENA_COMPILE_TIMEOUT_SECS` | Worker | *(Optional)* Override subprocess compile timeout (`1..=600` s); defaults to server-provided limit (`60 s` validation, `90 s` series). |
| `ARENA_CWASM_CACHE_DIR`, `ARENA_CWASM_CACHE_MAX_BYTES` | Worker | *(Optional)* Local `0o700` LRU cache dir for compiled `.cwasm` artifacts (default `<tmp>/arena_cwasm_cache`, `128 MiB`; `0` disables). |

Worker Fly machine (`fly.worker.toml` + `Dockerfile.worker`): `shared-cpu-1x`, `1 GiB` RAM, no HTTP services or public ports, no mounted volume, `[[restart]] policy = "never"` (exits cleanly once `POST /jobs/claim` returns `204` or after max batch size of 50 jobs).

### 5.1 First-Time Provisioning (`gaseous-orbs-worker`)

The web server (`gaseous-orbs`, `fly.toml`) automatically opens `/data/arena.db` next to `STARS_DB_PATH=/data/stars.db` on the existing `orbs_data` volume. Internal worker routes stay disabled (`404`) until `ARENA_WORKER_SECRET` is set. Run **Part A** and **Part B** in the same terminal session so `$ARENA_WORKER_SECRET` stays set in your shell until `unset`.

**Part A — Deploy web app, create worker app, and get worker Machine ID + deploy token:**
```bash
# 1. Optional safety snapshot + deploy updated web server
fly volumes list -a gaseous-orbs
fly volumes snapshots create -a gaseous-orbs <YOUR_VOLUME_ID>
fly deploy --ha=false

# 2. Generate high-entropy bearer secret in your local shell (persisted in Fly secrets; no need to save locally)
export ARENA_WORKER_SECRET="$(openssl rand -hex 32)"

# 3. Create the worker app (use `fly apps create`, not `fly launch`, to keep fly.worker.toml)
fly apps create gaseous-orbs-worker

# Stage secrets before the first deploy so the initial boot can read them
# (ARENA_HMAC_SECRET is optional on Fly: arena_worker generates a fresh OsRng key per boot)
fly secrets set --stage -a gaseous-orbs-worker \
  ARENA_WORKER_SECRET="$ARENA_WORKER_SECRET" \
  ARENA_SERVER_URL="https://gaseous-orbs.fly.dev"

# 4. Deploy a single ephemeral worker machine
fly deploy -c fly.worker.toml --ha=false

# Grab the newly created worker Machine ID and a worker-app-scoped Fly deploy token
fly machines list -a gaseous-orbs-worker
fly tokens create deploy -a gaseous-orbs-worker
```

**Part B — Wire the worker Machine ID and scoped token into `gaseous-orbs`:**
```bash
# 5. Replace <WORKER_MACHINE_ID> and <SCOPED_DEPLOY_TOKEN> with the outputs from Part A
fly secrets set -a gaseous-orbs \
  ARENA_WORKER_SECRET="$ARENA_WORKER_SECRET" \
  ARENA_FLY_WORKER_APP="gaseous-orbs-worker" \
  ARENA_FLY_WORKER_MACHINE_ID="<WORKER_MACHINE_ID>" \
  ARENA_FLY_API_TOKEN="<SCOPED_DEPLOY_TOKEN>"

# Clean up local shell variable
unset ARENA_WORKER_SECRET
```

**Why `https://gaseous-orbs.fly.dev` instead of `http://gaseous-orbs.internal:8080`?**
- `fly.toml` uses `auto_stop_machines = "suspend"` with `min_machines_running = 0`, and Fly removes suspended machines from `.internal` DNS (`No address associated with hostname`).
- Fly's `.internal` 6PN network is IPv6-only (`fdaa:...`), while `Dockerfile` binds `STARS_ADDR=0.0.0.0:8080` (IPv4-only). Using `https://gaseous-orbs.fly.dev` encrypts traffic with TLS over the Fly proxy and automatically wakes `gaseous-orbs` whenever suspended.

**Smoke tests after provisioning:**
```bash
# Should return 401 Unauthorized (not 404)
curl -i -X POST https://gaseous-orbs.fly.dev/api/arena/internal/v1/jobs/claim

# Start the worker once and confirm it connects and exits cleanly on an empty queue
fly machine start <WORKER_MACHINE_ID> -a gaseous-orbs-worker
fly logs -a gaseous-orbs-worker --no-tail
# Expected: "Queue empty after 0 job(s); exiting cleanly."
```

### 5.2 Routine Redeploys (Web vs. Worker)

`gaseous-orbs` (`fly.toml` + `Dockerfile`) and `gaseous-orbs-worker` (`fly.worker.toml` + `Dockerfile.worker`) are **two separate Fly apps** so untrusted WASM never runs on the web VM. Running `fly deploy --ha=false` alone only updates the web server.

| What Changed | Command(s) to Run |
| :--- | :--- |
| Web UI / HTTP API / auth / DB only (`web/`, `crates/server/`) | `fly deploy --ha=false` |
| Worker / WASM sandbox only (`crates/arena_worker/`, `Dockerfile.worker`, `fly.worker.toml`) | `fly deploy -c fly.worker.toml --ha=false` |
| Shared engine, AI, or Arena protocol (`crates/sim_core/`, `crates/sim_ai/`, `crates/arena_core/`) | **Both:** `fly deploy --ha=false && fly deploy -c fly.worker.toml --ha=false` |

Normal redeploys reuse the existing worker Machine ID, so you only need to update `ARENA_FLY_WORKER_MACHINE_ID` on `gaseous-orbs` if you destroy and recreate the worker machine.
