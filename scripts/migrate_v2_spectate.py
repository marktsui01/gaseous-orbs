#!/usr/bin/env python3
"""Migrate stars.db to SCHEMA_VERSION 2 (adds games.public_spectate).

Existing games are migrated as Private (public_spectate = 0) so existing
players' games are never published retroactively without their opt-in.
Accepts PRAGMA user_version in (0, 1) (after confirming v1 schema columns exist)
and is idempotent when user_version is already 2.
"""

import json
import sqlite3
import sys

TO_VERSION = 2


def has_column(conn: sqlite3.Connection, table: str, column: str) -> bool:
    cols = [row[1] for row in conn.execute(f"PRAGMA table_info({table})").fetchall()]
    return column in cols


def migrate(db_path: str) -> None:
    conn = sqlite3.connect(db_path)
    conn.execute("PRAGMA foreign_keys = ON")
    try:
        cur_ver = conn.execute("PRAGMA user_version").fetchone()[0]
        if cur_ver == TO_VERSION:
            if not has_column(conn, "games", "public_spectate"):
                raise RuntimeError(
                    f"{db_path}: user_version is {TO_VERSION} but games.public_spectate is missing"
                )
            print(f"{db_path}: already at user_version {TO_VERSION} (no-op)")
            return
        if cur_ver not in (0, 1):
            raise RuntimeError(
                f"{db_path}: expected PRAGMA user_version in (0, 1), found {cur_ver}"
            )
        if not has_column(conn, "games", "owner_user_id") or not has_column(
            conn, "games", "mode"
        ):
            raise RuntimeError(
                f"{db_path}: database is missing v1 columns (games.owner_user_id / games.mode)"
            )
        if has_column(conn, "games", "public_spectate"):
            raise RuntimeError(
                f"{db_path}: games.public_spectate already exists while user_version = {cur_ver}"
            )

        conn.execute("BEGIN IMMEDIATE")
        try:
            conn.execute(
                "ALTER TABLE games ADD COLUMN public_spectate INTEGER NOT NULL DEFAULT 0"
            )
            conn.execute(
                "CREATE INDEX IF NOT EXISTS idx_games_public_spectate "
                "ON games(public_spectate, status, updated_at DESC)"
            )

            lobby_rows = conn.execute(
                "SELECT id, lobby_config_json FROM games WHERE lobby_config_json IS NOT NULL"
            ).fetchall()
            updated_lobbies = 0
            for game_id, raw_cfg in lobby_rows:
                if not raw_cfg or not raw_cfg.strip():
                    continue
                cfg = json.loads(raw_cfg)
                if not isinstance(cfg, dict):
                    raise RuntimeError(
                        f"games.id={game_id}: expected JSON object in lobby_config_json"
                    )
                if "public_spectate" not in cfg:
                    cfg["public_spectate"] = False
                    conn.execute(
                        "UPDATE games SET lobby_config_json = ? WHERE id = ?",
                        (json.dumps(cfg), game_id),
                    )
                    updated_lobbies += 1

            fk_errors = conn.execute("PRAGMA foreign_key_check").fetchall()
            if fk_errors:
                raise RuntimeError(f"Foreign key check failed: {fk_errors}")

            conn.execute(f"PRAGMA user_version = {TO_VERSION}")
            conn.commit()
            total_games = conn.execute("SELECT COUNT(*) FROM games").fetchone()[0]
            print(
                f"{db_path}: migrated user_version {cur_ver} -> {TO_VERSION} "
                f"({total_games} game(s) set private, {updated_lobbies} lobby config(s) updated)"
            )
        except Exception:
            conn.rollback()
            raise
    finally:
        conn.close()


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit(f"Usage: {sys.argv[0]} <path-to-stars.db>")
    migrate(sys.argv[1])
