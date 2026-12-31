#!/usr/bin/env bash
# Frozen AIs. The WASM files are not in git: legacy/manifest.json lists each one's source commit
# and hash. Each file is a GitHub release called legacy-<id>, tagged at that commit.
#   ./legacy.sh freeze <bin>...   build AIs (house_hard, verdant...) from the current commit and list
#                                 them as <name>-<year>-<month>
#   ./legacy.sh get [id]          download a listed AI (default: all), or rebuild it if that fails
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"
manifest=legacy/manifest.json
releases=https://github.com/marktsui01/gaseous-orbs/releases/download
usage() { sed -n '2,7s/^# \{0,1\}//p' "$0" >&2; exit 1; }

# A fixed path, because cargo mixes the path of the source into the build. It also stops two runs at once.
work=/tmp/gaseous-orbs-legacy
mkdir "$work" || { echo "another run is using $work (delete it if not)" >&2; exit 1; }
cleanup() {
  git worktree remove --force "$work/src" 2>/dev/null || true
  rm -rf "$work"
}
trap cleanup EXIT

# build <commit> <bin> <out.wasm>
build() {
  [[ -d "$work/src" ]] || git worktree add -q --detach "$work/src" "$1"
  git -C "$work/src" checkout -q --detach "$1"
  (
    cd "$work/src/bots"
    export CARGO_TARGET_DIR="$work/target"
    export RUSTFLAGS="--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo"
    cargo build -q --locked --release --target wasm32-wasip1 --bin "$2"
  )
  cp "$work/target/wasm32-wasip1/release/$2.wasm" "$3"
}
hash_of() { sha256sum "$1" | cut -d' ' -f1; }

case "${1:-}" in
  freeze)
    shift
    [[ $# -gt 0 ]] || usage
    if [[ -n "$(git status --porcelain -- . ../crates ../rust-toolchain.toml)" ]]; then
      echo "commit your changes first: a frozen AI is built from a commit" >&2
      exit 1
    fi
    commit="$(git rev-parse HEAD)"
    for bin in "$@"; do
      id="${bin#house_}-$(date -u +%Y-%m)"
      if jq -e --arg id "$id" 'any(.[]; .id == $id)' "$manifest" >/dev/null; then
        echo "'$id' is already frozen" >&2
        exit 1
      fi
      build "$commit" "$bin" "$work/new.wasm"
      jq --arg id "$id" --arg bin "$bin" --arg date "$(date -u +%F)" --arg commit "$commit" \
        --arg sha "$(hash_of "$work/new.wasm")" \
        '. + [{id: $id, bin: $bin, frozen: $date, commit: $commit, sha256: $sha}]' \
        "$manifest" >"$work/manifest.json"
      cp "$work/new.wasm" "legacy/$id.wasm"
      cp "$work/manifest.json" "$manifest"
      echo "froze $id. Commit the manifest, then publish legacy/$id.wasm as release legacy-$id on $commit"
    done
    ;;
  get)
    list="$(jq -r --arg id "${2:-}" '.[] | select($id == "" or .id == $id) | "\(.id) \(.bin) \(.commit) \(.sha256)"' "$manifest")"
    [[ -n "$list" ]] || { echo "no such legacy AI" >&2; exit 1; }
    while read -r id bin commit sha; do
      if [[ -f "legacy/$id.wasm" && "$(hash_of "legacy/$id.wasm")" == "$sha" ]]; then
        echo "$id is already here"
        continue
      fi
      if curl -fsSL -o "$work/$id.wasm" "$releases/legacy-$id/$id.wasm" &&
        [[ "$(hash_of "$work/$id.wasm")" == "$sha" ]]; then
        cp "$work/$id.wasm" "legacy/$id.wasm"
        echo "downloaded $id"
        continue
      fi
      echo "no good download of $id, rebuilding it from $commit" >&2
      build "$commit" "$bin" "$work/$id.wasm"
      if [[ "$(hash_of "$work/$id.wasm")" != "$sha" ]]; then
        echo "$id: the rebuilt file does not match its hash" >&2
        exit 1
      fi
      cp "$work/$id.wasm" "legacy/$id.wasm"
      echo "rebuilt $id"
    done <<<"$list"
    ;;
  *) usage ;;
esac
