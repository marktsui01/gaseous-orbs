# Contributing & Workflow

This repository keeps core engineering, verification, and safety practices explicit so both human contributors and AI agents follow the same workflow.

## Mandatory Pre-Commit CI Gate

Before every commit, run:

```bash
./scripts/ci_check.sh
```

This script mirrors `.github/workflows/ci.yml` on the repository's pinned Rust toolchain (`1.101.0`, pinned across `rust-toolchain.toml`, `.github/workflows/ci.yml`, `Dockerfile`, and `Dockerfile.worker`):

1. `cargo clippy --workspace --all-targets -- -D warnings`
2. `cargo test --workspace`
3. `node scripts/ui_unit_test.mjs`

GitHub CI also verifies that `.github/workflows/ci.yml`'s `toolchain:` matches `channel` in `rust-toolchain.toml`, so bump all four files together when upgrading Rust (`rustup toolchain install <ver> --component clippy --target wasm32-wasip1`).

GitHub CI also runs a `Browser & End-to-End Tests` job (`ui_browser_test.mjs`, `ui_mobile_test.mjs`, `e2e_playtest.mjs`) that the local gate skips because it needs Chromium.

In addition, `.github/workflows/ci.yml` runs a `Security Audit (cargo-audit)` job via `rustsec/audit-check@v2` on pushes, pull requests, manual dispatch, and a weekly Monday schedule to catch RustSec vulnerabilities without installing `cargo-audit` on resource-constrained hosts like the Raspberry Pi.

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
