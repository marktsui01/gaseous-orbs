# Database Schema & Migration Runbook (`stars.db` & Fly.io)

This document defines how persisted SQLite state (`stars.db` locally and `/data/stars.db` on Fly.io) is versioned and migrated.

---

## 1. Core Policy: Strict `SCHEMA_VERSION`, No Legacy Shims

1. **No backwards-compatibility shims in core Rust code:** `crates/sim_core` and `crates/server` always reflect the current schema and data structures directly — never embed legacy table fallbacks, dual-read shims, or startup `ALTER TABLE` chains inside `Db::open`.
2. **Fail-fast `PRAGMA user_version` gate:** [`crates/server/src/db.rs`](./crates/server/src/db.rs) defines `pub const SCHEMA_VERSION: i32`.
   - Brand-new empty databases initialize the current `CREATE TABLE` DDL and stamp `PRAGMA user_version = SCHEMA_VERSION`.
   - Existing databases **must** have `PRAGMA user_version == SCHEMA_VERSION`; otherwise `Db::open` aborts immediately before executing any DDL so an unmigrated (or newer) database is never partially mutated or corrupted.

---

## 2. When Do You Need a Migration?

| Change Type | Bump `SCHEMA_VERSION`? | Action Required |
| --- | --- | --- |
| **Purely additive Rust struct field** with `#[serde(default)]` (existing JSON snapshots deserialize cleanly with the default; no SQL column changes) | **No** | Normal `git push && fly deploy --ha=false` |
| **SQLite table / column / index constraint change** in `crates/server/src/db.rs` | **Yes (`N -> N + 1`)** | Update `CREATE TABLE` in `Db::open` for fresh installs, bump `SCHEMA_VERSION`, and run an external SQL/Python migration setting `PRAGMA user_version = N + 1` |
| **Breaking persisted JSON change** (renaming/removing enum variants or reshaping structs stored in `games.universe_zst`, `turn_history.universe_zst`, `turn_history.replays_zst` (zstd-compressed JSON), `game_players.race_json`, or `empire_staged_orders.orders_json`) | **Yes (`N -> N + 1`)** | Bump `SCHEMA_VERSION` and run an external Python script that rewrites the JSON columns transactionally and sets `PRAGMA user_version = N + 1` |

*(If a cached derived table such as `turn_battle_summaries` or `turn_score_cache` changes format, your migration script can either transform its rows or `DELETE FROM` the cache table if the server recomputes entries on demand — check `db.rs` readers first.)*

---

## 3. Writing & Testing a Migration Locally

### 3.1 Minimal Transactional Python Migration Template
Create a one-off script (e.g. `scripts/migrate_v2.py`) while developing the change:

```python
#!/usr/bin/env python3
"""Migrate stars.db from SCHEMA_VERSION 1 to 2."""

import json
import sqlite3
import sys

FROM_VERSION = 1
TO_VERSION = 2


def migrate(db_path: str) -> None:
    conn = sqlite3.connect(db_path)
    conn.execute("PRAGMA foreign_keys = ON")
    cur_ver = conn.execute("PRAGMA user_version").fetchone()[0]
    if cur_ver == TO_VERSION:
        print(f"{db_path}: already at user_version {TO_VERSION} (no-op)")
        return
    if cur_ver != FROM_VERSION:
        raise RuntimeError(
            f"{db_path}: expected PRAGMA user_version = {FROM_VERSION}, found {cur_ver}"
        )

    conn.execute("BEGIN IMMEDIATE")
    try:
        # 1. SQL DDL changes (example):
        # conn.execute("ALTER TABLE games ADD COLUMN example_col INTEGER NOT NULL DEFAULT 0")

        # 2. Persisted JSON transforms (example):
        # (*_zst columns hold zstd-compressed JSON; see scripts/migrate_v3_compress.py)
        # for row_id, packed in conn.execute("SELECT id, universe_zst FROM games").fetchall():
        #     u = json.loads(decompress(packed)) if packed else None
        #     ...
        #     conn.execute("UPDATE games SET universe_zst = ? WHERE id = ?", (compress(json.dumps(u).encode()), row_id))

        fk_errors = conn.execute("PRAGMA foreign_key_check").fetchall()
        if fk_errors:
            raise RuntimeError(f"Foreign key check failed: {fk_errors}")

        conn.execute(f"PRAGMA user_version = {TO_VERSION}")
        conn.commit()
        print(f"{db_path}: migrated user_version {FROM_VERSION} -> {TO_VERSION}")
    except Exception:
        conn.rollback()
        raise
    finally:
        conn.close()


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit(f"Usage: {sys.argv[0]} <path-to-stars.db>")
    migrate(sys.argv[1])
```

### 3.2 Local Verification Checklist (Never Test Directly on Live `stars.db`)
1. Snapshot your local database read-only into `/tmp`:
   ```bash
   sqlite3 -readonly ./stars.db ".backup /tmp/stars_test_v2.db"
   ```
2. Run the migration and verify integrity + version:
   ```bash
   python3 scripts/migrate_v2.py /tmp/stars_test_v2.db
   sqlite3 /tmp/stars_test_v2.db "PRAGMA integrity_check; PRAGMA user_version;"
   ```
3. Boot the updated `server` binary against `/tmp/stars_test_v2.db` and load an existing game + Turn-DAG history:
   ```bash
   STARS_DB_PATH=/tmp/stars_test_v2.db cargo run --bin server
   ```
4. Migrate your real local `./stars.db` (keeping a `.bak` copy until verified) and remove or archive the one-off migration script once both local and Fly databases are updated.

---

## 4. Fly.io Production Migration Runbook

**Upgrading v2 to v3:** run `scripts/deploy_v3.sh` instead of the steps below. It rehearses on a copy, builds the image, freezes the server, backs up, migrates, swaps, deploys both apps and verifies. `--check` only rehearses, and `--rollback <backup dir>` undoes it. The steps below remain the reference for other migrations.

The Fly deployment runs a **single Machine** with a persistent volume mounted at `/data` (`/data/stars.db`). Notice `Dockerfile` includes `sqlite3` (for online `.backup` snapshots and pure-SQL migrations) and passes `CMD` through `ENTRYPOINT` so the Machine can optionally enter a quiet maintenance sleep while keeping SSH/SFTP online.

### Step 1: Take an Online Backup on the Fly Volume & Download It
```bash
# Find the single Machine ID (e.g. 148eddeef00d89)
fly status

# Create a consistent online SQLite backup on /data and pull a local copy
fly ssh console -C "sqlite3 /data/stars.db '.backup /data/stars.pre-v2.db'"
fly sftp get /data/stars.pre-v2.db ./stars-fly-pre-v2.db
```

### Step 2: Optional Strict Write-Freeze (If Players Might Submit Turns Mid-Migration)
If active multiplayer games are underway and you want to prevent any writes between backup and swap while keeping SSH/SFTP open:
```bash
# --autostop=false: Fly would otherwise suspend the idle machine and cut off SSH.
# --skip-health-checks: nothing answers on the port while the server is stopped.
fly machine update <MACHINE_ID> --command "sleep 3600" --autostop=false --skip-health-checks -y
# Re-take the final snapshot now that /app/server is stopped:
fly ssh console -C "sqlite3 /data/stars.db '.backup /data/stars.pre-v2.db'"
fly sftp get /data/stars.pre-v2.db ./stars-fly-pre-v2.db
```
*(For quiet/solo-traffic windows where `fly logs` shows no activity, you can skip this freeze step.)*

### Step 3A: Pure SQL Migration (Fast Path Directly on Fly)
If the migration is pure SQL (no Python JSON rewriting needed):
```bash
fly ssh console -C "sqlite3 /data/stars.db 'BEGIN IMMEDIATE; ALTER TABLE ...; PRAGMA user_version = 2; COMMIT;'"
```

### Step 3B: Python / JSON Migration (Local Transform + Atomic Upload Swap)
Because the slim runtime image intentionally omits Python, run Python JSON migrations locally against the downloaded backup and upload the verified result:
```bash
cp ./stars-fly-pre-v2.db ./stars-fly-v2.db
python3 scripts/migrate_v2.py ./stars-fly-v2.db
sqlite3 ./stars-fly-v2.db "PRAGMA integrity_check; PRAGMA user_version;"

# Upload to a staging path on /data, then atomically replace stars.db (clearing any old WAL/SHM files)
fly sftp put ./stars-fly-v2.db /data/stars.v2.db
fly ssh console -C "sh -c 'chown app:app /data/stars.v2.db && mv /data/stars.v2.db /data/stars.db && rm -f /data/stars.db-wal /data/stars.db-shm'"
```

### Step 4: Deploy the New `SCHEMA_VERSION` Server & Verify
```bash
git push
fly deploy --ha=false   # restores normal CMD ["/app/server"] and boots the new binary
fly status
curl -s https://gaseous-orbs.fly.dev/api/health
```

### Step 5: Clean Up Volume Backup Space (Once Verified)
The Fly volume defaults to `1 GB`, so remove the on-volume `.pre-v2.db` copy once you have `./stars-fly-pre-v2.db` saved locally and confirmed the live app works:
```bash
fly ssh console -C "rm -f /data/stars.pre-v2.db"
```

### Emergency Rollback
If a deployment fails verification, restore the pre-migration snapshot and redeploy the previous commit:
```bash
fly ssh console -C "sh -c 'cp /data/stars.pre-v2.db /data/stars.db && chown app:app /data/stars.db && rm -f /data/stars.db-wal /data/stars.db-shm'"
git checkout <PREVIOUS_COMMIT>
fly deploy --ha=false
```

---

## 5. Schema Version Ledger

| `SCHEMA_VERSION` | Date | Summary |
| --- | --- | --- |
| **`1`** | `2026-12-18` | Initial public baseline: `users`, `games`, `game_players`, `turn_history`, `empire_staged_orders`, `turn_battle_summaries`, `turn_score_cache`. |
| **`2`** | `2026-12-20` | Adds `games.public_spectate` and its index; existing games migrate as private (`scripts/migrate_v2_spectate.py`). |
| **`3`** | `2026-12-27` | Stores universe and replay snapshots as zstd blobs (`universe_zst`, `replays_zst`) instead of JSON text (`scripts/migrate_v3_compress.py`, run on Fly by `scripts/deploy_v3.sh`). |
