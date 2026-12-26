# Contributing & Workflow

This repository keeps core engineering, verification, and safety practices explicit so both human contributors and AI agents follow the same workflow.

## Mandatory Pre-Commit CI Gate

Before every commit, run:

```bash
./scripts/ci_check.sh
```

This script mirrors `.github/workflows/ci.yml` on the repository's pinned Rust toolchain (`rust-toolchain.toml`, currently `1.101.0` to match GitHub CI `stable`):

1. `cargo clippy --workspace --all-targets -- -D warnings`
2. `cargo test --workspace`
3. `node scripts/ui_unit_test.mjs`

Always keep `rust-toolchain.toml` and your local toolchain aligned with CI's `stable` release (`rustup update stable`, or `rustup toolchain install <ver> --component clippy --target wasm32-wasip1`) so new Rust/Clippy lints are caught locally before pushing.

## Resource-Constrained Hosts (e.g. Raspberry Pi)

- `scripts/ci_check.sh` defaults to `-j 1` for workspace `clippy` and `test` (especially `arena_worker` / Wasmtime) to avoid OOM and swap thrashing.
- On machines with more RAM/CPU, override parallelism via:
  ```bash
  CI_CLIPPY_JOBS=4 CI_TEST_JOBS=4 ./scripts/ci_check.sh
  ```

## Security Rules

- **Never execute untrusted or user-uploaded `.wasm` binaries locally** on developer machines or the Raspberry Pi (including artifacts extracted from production `arena.db` backups).
- Local `arena_worker` runs are strictly for trusted first-party bots and synthetic `.wat` tests. Untrusted execution belongs exclusively inside the isolated ephemeral Fly worker VM.

## Architecture & Migrations

- **No backwards-compatibility shims in core code:** keep core data structures and simulation logic strictly aligned with the current design.
- Handle persisted SQLite/save-state updates via explicit migration scripts documented in `MIGRATIONS.md`.
- Write clean, descriptive commit messages that capture the *why* behind each change.
