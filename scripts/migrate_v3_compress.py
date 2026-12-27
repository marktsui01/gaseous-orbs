#!/usr/bin/env python3
"""Migrate stars.db from SCHEMA_VERSION 2 to 3 (zstd-compressed snapshots).

Replaces the JSON text columns games.universe_json, turn_history.universe_json and
turn_history.replays_json with zstd-compressed universe_zst / replays_zst blobs.
The JSON itself is unchanged. Idempotent when user_version is already 3.

Needs Python 3.14+, or `pip install zstandard` on older versions. VACUUM needs free
disk space of about the size of the migrated database.
"""

import os
import sqlite3
import sys

try:
    from compression import zstd

    def compress(raw: bytes) -> bytes:
        return zstd.compress(raw, level=3)

    decompress = zstd.decompress
except ImportError:
    try:
        import zstandard
    except ImportError:
        raise SystemExit("Needs Python 3.14+ or: python3 -m pip install zstandard")

    def compress(raw: bytes) -> bytes:
        return zstandard.ZstdCompressor(level=3).compress(raw)

    def decompress(packed: bytes) -> bytes:
        return zstandard.ZstdDecompressor().decompress(packed)


FROM_VERSION = 2
TO_VERSION = 3

COLUMNS = [
    ("games", "universe_json", "universe_zst"),
    ("turn_history", "universe_json", "universe_zst"),
    ("turn_history", "replays_json", "replays_zst"),
]


def convert_column(conn: sqlite3.Connection, table: str, old: str, new: str) -> int:
    conn.execute(f"ALTER TABLE {table} ADD COLUMN {new} BLOB NOT NULL DEFAULT X''")
    ids = [row[0] for row in conn.execute(f"SELECT id FROM {table}")]
    for row_id in ids:
        (text,) = conn.execute(
            f"SELECT {old} FROM {table} WHERE id = ?", (row_id,)
        ).fetchone()
        if not text:
            continue  # a lobby has no universe yet
        raw = text.encode("utf-8")
        packed = compress(raw)
        if decompress(packed) != raw:
            raise RuntimeError(f"{table}.id={row_id}: {old} did not survive compression")
        conn.execute(f"UPDATE {table} SET {new} = ? WHERE id = ?", (packed, row_id))
    conn.execute(f"ALTER TABLE {table} DROP COLUMN {old}")
    return len(ids)


def migrate(db_path: str) -> None:
    if not os.path.exists(db_path):
        raise SystemExit(f"{db_path}: no such file")
    conn = sqlite3.connect(db_path, isolation_level=None)
    try:
        cur_ver = conn.execute("PRAGMA user_version").fetchone()[0]
        if cur_ver == TO_VERSION:
            print(f"{db_path}: already at user_version {TO_VERSION} (no-op)")
            return
        if cur_ver != FROM_VERSION:
            raise RuntimeError(
                f"{db_path}: expected PRAGMA user_version = {FROM_VERSION}, found {cur_ver}"
            )
        before = os.path.getsize(db_path)

        conn.execute("BEGIN IMMEDIATE")
        try:
            for table, old, new in COLUMNS:
                count = convert_column(conn, table, old, new)
                print(f"{table}.{old} -> {new}: {count} row(s)")
            fk_errors = conn.execute("PRAGMA foreign_key_check").fetchall()
            if fk_errors:
                raise RuntimeError(f"Foreign key check failed: {fk_errors}")
            conn.execute(f"PRAGMA user_version = {TO_VERSION}")
            conn.execute("COMMIT")
        except Exception:
            conn.execute("ROLLBACK")
            raise

        conn.execute("VACUUM")
        conn.execute("PRAGMA wal_checkpoint(TRUNCATE)")
        after = os.path.getsize(db_path)
        print(
            f"{db_path}: migrated user_version {FROM_VERSION} -> {TO_VERSION} "
            f"({before / 1e6:.1f} MB -> {after / 1e6:.1f} MB)"
        )
    finally:
        conn.close()


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit(f"Usage: {sys.argv[0]} <path-to-stars.db>")
    migrate(sys.argv[1])
