#!/usr/bin/env python3
"""Migrate legacy string-based turn_logs/log_history in SQLite universe_json blobs
to the structured TurnEvent schema and initialize retired_fleets/salvage fields.

Usage:
    python3 scripts/migrate_structured_turn_events.py [path/to/stars.db]
"""

import json
import os
import sqlite3
import sys


def migrate_universe_dict(u: dict) -> bool:
    changed = False

    turn_logs = u.get("turn_logs")
    if isinstance(turn_logs, dict):
        for eid, entries in list(turn_logs.items()):
            if isinstance(entries, list) and any(isinstance(x, str) for x in entries):
                u["turn_logs"] = {}
                changed = True
                break
    elif turn_logs is None:
        u["turn_logs"] = {}
        changed = True

    log_history = u.get("log_history")
    if isinstance(log_history, dict):
        for eid, entries in list(log_history.items()):
            if isinstance(entries, list) and any(
                isinstance(x, dict) and ("message" in x or "event" not in x)
                for x in entries
            ):
                u["log_history"] = {}
                changed = True
                break
    elif log_history is None:
        u["log_history"] = {}
        changed = True

    if "retired_fleets" not in u or not isinstance(u.get("retired_fleets"), dict):
        u["retired_fleets"] = {}
        changed = True

    if "salvage" not in u or not isinstance(u.get("salvage"), dict):
        u["salvage"] = {}
        changed = True

    if "next_salvage_id" not in u or not isinstance(u.get("next_salvage_id"), int) or u["next_salvage_id"] < 1:
        u["next_salvage_id"] = 1
        changed = True

    return changed


def migrate_table(conn: sqlite3.Connection, table: str) -> int:
    rows = conn.execute(f"SELECT id, universe_json FROM {table}").fetchall()
    updated = 0
    for row_id, raw in rows:
        if not raw or not raw.strip():
            continue
        data = json.loads(raw)
        if migrate_universe_dict(data):
            conn.execute(
                f"UPDATE {table} SET universe_json = ? WHERE id = ?",
                (json.dumps(data, separators=(",", ":")), row_id),
            )
            updated += 1
    return updated


def main() -> int:
    db_path = sys.argv[1] if len(sys.argv) > 1 else "stars.db"
    if not os.path.exists(db_path):
        print(f"Database not found: {db_path}")
        return 1

    conn = sqlite3.connect(db_path)
    try:
        conn.execute("BEGIN IMMEDIATE")
        games_updated = migrate_table(conn, "games")
        history_updated = migrate_table(conn, "turn_history")
        conn.commit()
    except Exception:
        conn.rollback()
        raise
    finally:
        conn.close()

    print(
        f"Migrated {db_path}: games updated={games_updated}, turn_history updated={history_updated}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
