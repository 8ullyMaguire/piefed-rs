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
REPO="$HOME/code-local/rust/piefed-rs"
PW="$(docker exec piefed-postgres printenv POSTGRES_PASSWORD)"
export DATABASE_URL="postgres://piefed:${PW}@localhost:5432/piefed"
export PIEFED_TEST_URL="http://localhost:8099"
export PORT=8099

pkill -f 'target/debug/ferrisfeed-backend' 2>/dev/null
sleep 1

cd "$REPO/backend" || exit 1
nohup cargo run --bin ferrisfeed-backend > /tmp/piefed-backend.log 2>&1 &
BACK_PID=$!

ready=0
code=none
for _ in $(seq 1 45); do
  code="$(curl -s -o /dev/null -w '%{http_code}' http://localhost:8099/ 2>/dev/null)"
  if [ "$code" = "200" ] || [ "$code" = "404" ]; then ready=1; break; fi
  if ! kill -0 "$BACK_PID" 2>/dev/null; then break; fi
  sleep 2
done
echo "== backend ready: $ready (last http code: $code) =="
if [ "$ready" != "1" ]; then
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
for t in "${TARGETS[@]}"; do
  echo "== $t =="
  cargo test --test "$t" -- --test-threads=1 2>&1 | tail -14
done

pkill -f 'target/debug/ferrisfeed-backend' 2>/dev/null
echo "== lane done =="
