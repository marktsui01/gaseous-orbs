#!/usr/bin/env bash
# Upgrade the live Fly database from schema v2 to v3 and deploy the matching server.
#
#   scripts/deploy_v3.sh                      full upgrade (asks once before downtime)
#   scripts/deploy_v3.sh --check              rehearse only: no build, no downtime, live data untouched
#   scripts/deploy_v3.sh --rollback <dir>     restore the pre-upgrade database and image
#
#   --yes          don't ask for confirmation
#   --skip-worker  don't redeploy the Arena worker app
#
# The server is down from the "Freeze" step until the deploy finishes. If anything fails before
# the database is swapped, the old server is restarted untouched. Backups stay in backups/v3-*.
set -euo pipefail

APP="${FLY_APP:-gaseous-orbs}"
URL="${STARS_URL:-https://$APP.fly.dev}"
DB=/data/stars.db
REMOTE_BACKUP=/data/stars.pre-v3.db
REMOTE_NEW=/data/stars.v3.db
REMOTE_REHEARSAL=/data/stars.rehearsal.db

MODE=upgrade
ASSUME_YES=0
WORKER=1
ROLLBACK_DIR=""
while [ $# -gt 0 ]; do
  case "$1" in
    --check) MODE=check ;;
    --rollback) MODE=rollback; ROLLBACK_DIR="${2:-}"; [ $# -lt 2 ] || shift ;;
    --yes) ASSUME_YES=1 ;;
    --skip-worker) WORKER=0 ;;
    *) sed -n '2,13p' "$0"; exit 2 ;;
  esac
  shift
done

step() { printf '\n==> %s\n' "$*"; }
die() { printf 'ERROR: %s\n' "$*" >&2; exit 1; }

cd "$(dirname "$0")/.."
FLY="$(command -v fly || command -v flyctl || true)"
[ -n "$FLY" ] || die "flyctl is not installed"

# Fly suspends an idle machine, which cuts off SSH; any request to the site wakes it again.
FROZEN=0
wake() { [ "$FROZEN" = 1 ] || curl -fsS -m 30 "$URL/api/health" >/dev/null 2>&1 || true; }

# Runs a shell snippet on the Fly machine. The snippet must not contain single quotes.
remote() { wake; "$FLY" ssh console -a "$APP" -q -C "sh -c '$1'" </dev/null | tr -d '\r'; }
# Runs it as the server's user, so SQLite never leaves root-owned files next to a live database.
remote_sql() { remote "runuser -u app -- sqlite3 \"$1\" \"$2\""; }
file_sha() { python3 -c 'import hashlib,sys
h=hashlib.sha256()
with open(sys.argv[1],"rb") as f:
    for b in iter(lambda: f.read(1<<20), b""): h.update(b)
print(h.hexdigest())' "$1"; }
remote_sha() { remote "sha256sum $1" | awk '/^[0-9a-f]+ /{print $1}'; }

# Prints "<machine id> <image>" and fails unless the app has exactly one machine.
machine_info() {
  "$FLY" machine list -a "$APP" --json </dev/null | python3 -c 'import json,sys
ms=[m for m in json.load(sys.stdin) if m.get("state") not in ("destroyed","destroying")]
if len(ms)!=1: sys.exit("expected exactly 1 machine, found %d" % len(ms))
print(ms[0]["id"], ms[0]["config"]["image"])'
}

wait_healthy() {
  for _ in $(seq 1 40); do
    if curl -fsS -m 10 "$URL/api/health" >/dev/null 2>&1; then return 0; fi
    sleep 3
  done
  return 1
}

# Stops the server but keeps the machine, its volume and SSH available.
freeze() {
  wake
  "$FLY" machine update "$MACHINE" -a "$APP" --command "sleep 7200" \
    --autostop=false --skip-health-checks --yes </dev/null
  FROZEN=1
  local out=""
  for _ in $(seq 1 30); do
    out="$(remote "for p in /proc/[0-9]*/comm; do read c < \$p; [ \"\$c\" = server ] && echo RUNNING; done; echo REACHED" 2>/dev/null || true)"
    case "$out" in
      *RUNNING*) ;;
      *REACHED*) return 0 ;;
    esac
    sleep 3
  done
  die "could not confirm that the server stopped"
}

deploy_image() {
  "$FLY" deploy -a "$APP" --image "$1" --ha=false </dev/null || return 1
  FROZEN=0
}

confirm() {
  [ "$ASSUME_YES" = 0 ] || return 0
  local answer
  printf '\n%s\nType "%s" to continue: ' "$1" "$2"
  read -r answer || true
  [ "$answer" = "$2" ] || die "cancelled"
}

# download <remote> <local>: the copy must match byte for byte.
download() {
  rm -f "$2"
  wake
  "$FLY" ssh sftp get -a "$APP" "$1" "$2" </dev/null
  [ "$(remote_sha "$1")" = "$(file_sha "$2")" ] || die "download of $1 is corrupt"
}

upload() {
  remote "rm -f $2"
  "$FLY" ssh sftp put -a "$APP" "$1" "$2" </dev/null
  [ "$(remote_sha "$2")" = "$(file_sha "$1")" ] || die "upload of $2 is corrupt"
}

# migrate_copy <v2 file> <v3 file>: migrates a copy, then checks every table and snapshot.
migrate_copy() {
  cp "$1" "$2"
  "$PY" scripts/migrate_v3_compress.py "$2"
  "$PY" - "$1" "$2" <<'PY'
import sqlite3, sys
try:
    from compression import zstd
    unpack = zstd.decompress
except ImportError:
    import zstandard
    unpack = zstandard.ZstdDecompressor().decompress
old, new = (sqlite3.connect(p) for p in sys.argv[1:3])
def check(ok, what):
    if not ok:
        sys.exit("migrated copy is wrong: " + what)
check(new.execute("PRAGMA integrity_check").fetchone() == ("ok",), "integrity_check")
check(new.execute("PRAGMA user_version").fetchone() == (3,), "user_version")
tables = [r[0] for r in old.execute(
    "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'")]
for t in tables:
    a, b = (c.execute(f"SELECT count(*) FROM {t}").fetchone()[0] for c in (old, new))
    check(a == b, f"{t} has {b} rows, expected {a}")
n = 0
for t, a, b in (("games", "universe_json", "universe_zst"),
                ("turn_history", "universe_json", "universe_zst"),
                ("turn_history", "replays_json", "replays_zst")):
    for row_id, text in old.execute(f"SELECT id, {a} FROM {t}"):
        (blob,) = new.execute(f"SELECT {b} FROM {t} WHERE id = ?", (row_id,)).fetchone()
        check((unpack(blob).decode() if blob else "") == (text or ""), f"{t} {row_id} {b}")
        n += 1
print(f"verified: {len(tables)} tables, {n} snapshots identical")
PY
}

public_games() {
  curl -fsS -m 60 "$URL/api/public/games" | python3 -c 'import json,sys
print(" ".join(str(g["id"]) for g in json.load(sys.stdin)))'
}

# ---------------------------------------------------------------------------------- rollback
if [ "$MODE" = rollback ]; then
  if [ ! -f "$ROLLBACK_DIR/pre-v3.db" ] || [ ! -f "$ROLLBACK_DIR/old_image" ]; then
    die "usage: $0 --rollback backups/v3-<timestamp>"
  fi
  OLD_IMAGE="$(cat "$ROLLBACK_DIR/old_image")"
  INFO="$(machine_info)"; MACHINE="${INFO%% *}"
  confirm "This restores $ROLLBACK_DIR/pre-v3.db on $APP. Anything played since then is lost." rollback
  step "Freeze the server"
  freeze
  step "Restore the old database"
  upload "$ROLLBACK_DIR/pre-v3.db" /data/stars.restore.db
  remote "chown app:app /data/stars.restore.db && mv /data/stars.restore.db $DB && rm -f $DB-wal $DB-shm"
  step "Deploy the old image"
  deploy_image "$OLD_IMAGE"
  wait_healthy || die "the old server did not become healthy; see: $FLY logs -a $APP"
  step "Rolled back to $OLD_IMAGE"
  exit 0
fi

# --------------------------------------------------------------------------------- preflight
step "Preflight"
grep -q 'SCHEMA_VERSION: i32 = 3;' crates/server/src/db.rs || die "this checkout is not schema v3; pull main first"
[ -z "$(git status --porcelain --untracked-files=no)" ] || die "uncommitted changes in the checkout"
COMMIT="$(git rev-parse --short HEAD)"
"$FLY" auth whoami >/dev/null || die "not logged in; run: $FLY auth login"
INFO="$(machine_info)"
MACHINE="${INFO%% *}"
OLD_IMAGE="${INFO#* }"
echo "app $APP, machine $MACHINE, commit $COMMIT"
echo "current image $OLD_IMAGE"

DIR="backups/v3-$(date +%Y%m%d-%H%M%S)"
mkdir -p "$DIR"
printf '%s\n' "$OLD_IMAGE" >"$DIR/old_image"

PY="$(command -v python3)"
"$PY" -c 'import sqlite3,sys; sys.exit(sqlite3.sqlite_version_info < (3,35))' ||
  die "python3 has SQLite older than 3.35; use a newer python3"
if ! "$PY" -c 'from compression import zstd' 2>/dev/null && ! "$PY" -c 'import zstandard' 2>/dev/null; then
  "$PY" -m venv "$DIR/venv"
  "$DIR/venv/bin/pip" install -q zstandard
  PY="$DIR/venv/bin/python"
fi

wait_healthy || die "$URL is not healthy before the upgrade"  # also wakes a suspended machine
VERSION="$(remote_sql "$DB" "PRAGMA user_version;" | tail -1)"
[ "$VERSION" = 2 ] || die "live database is at schema '$VERSION', expected 2"
SPACE="$(remote "echo SPACE \$(stat -c %s $DB) \$(df -Pk /data | tail -1)" | grep '^SPACE')"
echo "$SPACE" | awk '{need=$2*2/1024+51200; printf "database %.0f MB, volume free %.0f MB\n", $2/1048576, $6/1024; exit !($6>need)}' ||
  die "the volume needs free space for two copies of the database; extend it with: $FLY volumes extend"

# --------------------------------------------------------------------------------- rehearsal
step "Rehearse on a copy (the site stays up)"
remote "rm -f $REMOTE_REHEARSAL"
remote_sql "$DB" ".backup $REMOTE_REHEARSAL"
download "$REMOTE_REHEARSAL" "$DIR/rehearsal-v2.db"
remote "rm -f $REMOTE_REHEARSAL"
migrate_copy "$DIR/rehearsal-v2.db" "$DIR/rehearsal-v3.db"
rm -f "$DIR/rehearsal-v3.db"
if [ "$MODE" = check ]; then
  step "Check passed. Nothing was changed. Backup copy: $DIR/rehearsal-v2.db"
  exit 0
fi

step "Build the new image (the site stays up)"
LABEL="v3-$COMMIT"
"$FLY" deploy -a "$APP" --build-only --push --image-label "$LABEL" </dev/null
NEW_IMAGE="registry.fly.io/$APP:$LABEL"

confirm "Ready. The site will be down for a few minutes while the database is swapped." migrate

# ----------------------------------------------------------------------------------- upgrade
STAGE=frozen
on_exit() {
  local code=$?
  [ "$code" != 0 ] || return 0
  if [ "$STAGE" = frozen ]; then
    step "FAILED before the database was changed; restarting the old server"
    if deploy_image "$OLD_IMAGE" && wait_healthy; then
      echo "The site is back on the old version with its data untouched."
    else
      echo "Restart it by hand: $FLY deploy -a $APP --image $OLD_IMAGE --ha=false"
    fi
  elif [ "$STAGE" = swapped ]; then
    step "FAILED during or after the database swap; the site is down"
    echo "Look at:       $FLY logs -a $APP"
    echo "To go back:    scripts/deploy_v3.sh --rollback $DIR"
  fi
  exit "$code"
}
trap on_exit EXIT
trap 'exit 130' INT TERM

step "Freeze the server"
freeze

step "Back up the live database"
remote "rm -f $REMOTE_BACKUP $REMOTE_NEW"
remote_sql "$DB" ".backup $REMOTE_BACKUP"
download "$REMOTE_BACKUP" "$DIR/pre-v3.db"

step "Migrate"
migrate_copy "$DIR/pre-v3.db" "$DIR/v3.db"

step "Swap in the new database"
upload "$DIR/v3.db" "$REMOTE_NEW"
STAGE=swapped
remote "chown app:app $REMOTE_NEW && mv $REMOTE_NEW $DB && rm -f $DB-wal $DB-shm"

step "Deploy the new server"
deploy_image "$NEW_IMAGE"

step "Verify"
wait_healthy || die "the new server did not become healthy"
[ "$(remote_sql "$DB" "PRAGMA user_version;" | tail -1)" = 3 ] || die "live database is not at schema 3"
GAMES="$(public_games)"
for id in $GAMES; do
  curl -fsS -m 60 "$URL/api/public/games/$id" >/dev/null || die "game $id does not load"
done
STAGE=verified
rm -f "$DIR/rehearsal-v2.db" "$DIR/v3.db"
echo "healthy, schema 3, public games load: ${GAMES:-none}"

if [ "$WORKER" = 1 ]; then
  step "Redeploy the Arena worker"
  "$FLY" deploy -c fly.worker.toml --ha=false </dev/null ||
    echo "WARNING: the site is upgraded, but the worker deploy failed. Retry: $FLY deploy -c fly.worker.toml --ha=false"
fi

step "Done"
echo "Backup:    $DIR/pre-v3.db (also $REMOTE_BACKUP on the volume)"
echo "Undo:      scripts/deploy_v3.sh --rollback $DIR"
echo "Clean up:  $FLY ssh console -a $APP -C \"rm -f $REMOTE_BACKUP\"   # once you are happy"
