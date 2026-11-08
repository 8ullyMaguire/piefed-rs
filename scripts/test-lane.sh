#!/usr/bin/env bash
# The local verification lane for the backend's integration targets.
#
# Nothing here is optional, and each piece was learned the hard way:
#
#   * the backend must be RUNNING, not just the database. The fixtures have no
#     default PIEFED_TEST_URL on purpose (the binary's own default port is held by
#     an unrelated service on the build host, so a defaulted run would test the
#     wrong server and report API failures that are not bugs).
#   * the readiness check must be able to FAIL. The first version read the status
#     code as `curl ... || echo 000` and then tested `!= "000"`, which the doubled
#     string "000000" satisfies -- so it declared an unready backend ready and ran
#     the target against nothing, producing five failures in 0.05s that read like
#     broken tests. A check whose failure mode is a plausible wrong result is worse
#     than no check.
#   * postgres comes from this repo's own compose service (`docker compose up -d
#     postgres`), NOT from any other container on the host: the one named sbx-pg is
#     a different project's database.
#
# Usage: bash scripts/test-lane.sh [cargo test target ...]  (defaults to the
# moderator and reply-collapse suites, which are the ones that touch the rule shared
# by every surface).
set -u
# Derived from the script's own location, not hardcoded: this was
# `$HOME/code-local/rust/piefed-rs`, a checkout that had drifted behind the repo it was meant to test, so the lane
# tested a stale tree and said nothing about it. Resolving from the script means the lane is always the tree it lives
# in, whichever checkout that is.
REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
[ -f "$REPO/Cargo.toml" ] || { echo "not a repo root: $REPO" >&2; exit 1; }
PW="$(docker exec piefed-postgres printenv POSTGRES_PASSWORD)"
export DATABASE_URL="postgres://piefed:${PW}@localhost:5432/piefed"
export PIEFED_TEST_URL="http://localhost:8099"
export PORT=8099
# The suite must not have a background ticker delivering behind it: a test that
# asserts what a drain did cannot share the queue with a drain it did not ask for.
# (The RSS ticker is left as it is rather than changed under this pass.)
export SEND_QUEUE_TICK_SECONDS=0
# the instance-health sweep would otherwise fetch https://<real domain>/ for every
# instance row in the test database; the fixture tests set the scheme to http
# through the same variable the deployed instance leaves at its default.
export INSTANCE_TICK_SECONDS=0
export INSTANCE_FETCH_SCHEME=http

pkill -f 'target/debug/ferrisfeed-backend' 2>/dev/null
sleep 1

cd "$REPO" || exit 1
# From the REPO ROOT, not backend/: the binary serves the SPA from the relative path
# `frontend/dist` (main.rs:507), which is why the deployed unit sets
# `WorkingDirectory=/opt/piefed`. Started from backend/ the SPA 404s, and because the
# readiness check below used to accept 404 as ready, the lane then ran targets that need
# the SPA against a server that could not serve it -- eight tests failing `404 != 200`
# for a reason no part of their code explains.
nohup cargo run -p ferrisfeed-backend --bin ferrisfeed-backend > /tmp/piefed-backend.log 2>&1 &
BACK_PID=$!

# The build must finish BEFORE the readiness budget starts.
#
# `cargo run` compiles first, and a change to the backend makes that a ~2 minute debug rebuild.
# The loop below used to be 45 x 2 s = 90 s, so any pass that touched the backend timed out and
# was reported as "-- / returned 000, but the SPA must be served ..." -- a false diagnosis whose
# suggested cause (the SPA path) was not the cause, and which cost a re-run to see through. The
# window is now wide (300 s) and the compile happens here, where its own log is separate from the
# server's so that the failure text at the bottom of this file is the server's own.
if ! cargo build -p ferrisfeed-backend --bin ferrisfeed-backend > /tmp/piefed-lane-build.log 2>&1; then
  grep -E "^error" -A12 /tmp/piefed-lane-build.log | head -40
  echo "-- the lane's build failed; full log /tmp/piefed-lane-build.log --"
  exit 1
fi

ready=0
code=none
for _ in $(seq 1 150); do
  code="$(curl -s -o /dev/null -w '%{http_code}' http://localhost:8099/ 2>/dev/null)"
  # 200, or nothing. 404 here means the SPA is not being served at all -- and a
  # readiness check whose failure mode is a plausible-looking "ready" is worse than no
  # check.
  if [ "$code" = "200" ]; then ready=1; break; fi
  if ! kill -0 "$BACK_PID" 2>/dev/null; then break; fi
  sleep 2
done
echo "== backend ready: $ready (last http code: $code) =="
if [ "$ready" != "1" ]; then
  echo "-- / returned $code, but the SPA must be served for the whole lane to mean anything --"
  echo "-- the binary looks for frontend/dist relative to its cwd; it is running from $PWD --"
  echo "-- backend log tail --"
  tail -15 /tmp/piefed-backend.log
  exit 2
fi

cd "$REPO/tests" || exit 1
# The targets are arguments, as this script's own header says. The default set is the
# ones that touch the moderator rule every surface shares.
TARGETS=("$@")
if [ ${#TARGETS[@]} -eq 0 ]; then
  TARGETS=(t2_alpha_post_pm_tests t2_alpha_user_reply_tests)
fi

# A single argument carrying whitespace is a shell-splitting mistake, not a target name. `zsh` does
# not word-split an unquoted `$LIST`, so a sweep invoked from a zsh shell as
# `bash scripts/test-lane.sh $TARGETS` arrives here as ONE target named the whole list: the lane
# then pays the build and the readiness wait, and reports every target as "no test result", which
# reads as a diagnosis of the tests rather than of the invocation. Named at the door instead.
for t in "${TARGETS[@]}"; do
  case "$t" in
    *[[:space:]]*)
      echo "!! one of the targets contains whitespace: '${t:0:60}...'"
      echo "!! that is a shell-splitting mistake, not a target name. From zsh, pass a list through"
      echo '!! invoke it as  bash -c "bash scripts/test-lane.sh $TARGETS"  -- zsh does not word-split'
      echo '!! an unquoted var. (The quotes around the inner command are the point, not decoration.)'
      exit 2
      ;;
  esac
done
FAILED=0
for t in "${TARGETS[@]}"; do
  echo "== $t =="
  # Never pipe a target through `tail`. It throws away the file, the line and the
  # message of a failing test, and it erases the difference between "ran and
  # passed" and "never ran at all": a target name that does not exist printed
  # `error: no test target named ...` and this lane still exited 0, so a phantom
  # green was one typo away. Capture to a log, grep the lines that matter, and
  # require each target to have actually reported a result.
  log="/tmp/piefed-lane-$t.log"
  cargo test --test "$t" -- --test-threads=1 > "$log" 2>&1
  status=$?
  grep -E "^error|panicked|^test result" "$log" | tail -12
  if ! grep -q "^test result" "$log"; then
    echo "!! $t REPORTED NO TEST RESULT -- it did not run (wrong target name, build failure,"
    echo "!! or a unit target living under tests/unit). Full output: $log"
    FAILED=1
  fi
  if [ "$status" -ne 0 ]; then
    FAILED=1
  fi
done

pkill -f 'target/debug/ferrisfeed-backend' 2>/dev/null
if [ "$FAILED" -ne 0 ]; then
  echo "== lane FAILED =="
  exit 1
fi
echo "== lane done =="
