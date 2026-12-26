#!/usr/bin/env bash
set -euo pipefail

# Standardized local pre-commit CI gate mirroring .github/workflows/ci.yml.
# Override parallelism on stronger hosts with CI_CLIPPY_JOBS / CI_TEST_JOBS.
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

CLIPPY_JOBS="${CI_CLIPPY_JOBS:-1}"
TEST_JOBS="${CI_TEST_JOBS:-1}"

echo "==> Toolchain"
rustc --version
cargo clippy --version

echo "==> Cargo clippy (--workspace --all-targets -j ${CLIPPY_JOBS} -- -D warnings)"
cargo clippy --workspace --all-targets -j "${CLIPPY_JOBS}" -- -D warnings

echo "==> Cargo test (--workspace -j ${TEST_JOBS})"
cargo test --workspace -j "${TEST_JOBS}"

echo "==> Web UI unit tests"
node scripts/ui_unit_test.mjs

echo "==> CI checks passed"
