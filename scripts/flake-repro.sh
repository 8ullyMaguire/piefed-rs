#!/usr/bin/env bash
# Reproduce the block_enforcement_tests flake. The backend must be RUNNING
# (the fixtures have no default PIEFED_TEST_URL), and the tests are a separate
# crate under tests/ -- the lane runs them from there, not from the repo root.
set -u
REPO="$HOME/code-local/rust/piefed-rs"
cd "$REPO/tests" || exit 1
export DATABASE_URL="postgres://piefed:piefed@localhost:5432/piefed"
export PIEFED_TEST_URL="http://localhost:8099"
export PORT=8099
export SEND_QUEUE_TICK_SECONDS=0
export INSTANCE_TICK_SECONDS=0
export INSTANCE_FETCH_SCHEME=http

N="${1:-12}"
for i in $(seq 1 "$N"); do
  echo "===== RUN $i ====="
  cargo test --test block_enforcement_tests -- --test-threads=1 2>&1 | \
    grep -E "test result|panicked|assertion|left:|right:|block user failed|Database error|error\[" | head -20
done
