#!/usr/bin/env bash
# The S0 harness, in one command: route manifest, parity budget, shell parity and
# per-route DOM parity. Every later milestone cites one of these, so they run
# together and report one exit code.
#
#   deploy/parity-check.sh              # everything (needs a browser)
#   deploy/parity-check.sh --no-browser # manifest + budget only
#
# Exit: 0 all green · 1 something is red · 2 the harness could not run (no chrome)
#
# What "red" means here, per check:
#   manifest  docs/route-manifest.csv no longer matches what the spec registers
#   budget    docs/parity-budget.md no longer matches the manifest and app.rs
#   shell     base.html ships a class or id the port's shell does not (anonymous)
#   dom       a reference route has classes the port's page does not have
#
# A red check is a finding, not a flake: the counts printed next to it are the
# work remaining (see docs/parity-budget.md).
set -u
cd "$(dirname "$0")/.." || exit 2
BROWSER=1
[ "${1:-}" = "--no-browser" ] && BROWSER=0

fail=0
say() { printf '\n── %s\n' "$*"; }

say "route manifest (docs/route-manifest.csv)"
if python3 deploy/route_manifest.py --check; then :; else fail=1; fi

say "parity budget (docs/parity-budget.md)"
if python3 deploy/parity_budget.py --check; then :; else fail=1; fi

if [ "$BROWSER" = 0 ]; then
  say "browser checks skipped (--no-browser)"
  exit $fail
fi

say "shell parity — base.html class/id vocabulary on an anonymous page"
python3 deploy/shell_parity.py
rc=$?
case $rc in
  0) : ;;
  3) printf 'not comparable — the port cannot be put into that state yet\n'; fail=1 ;;
  *) fail=1 ;;
esac

say "DOM parity — every route this port declares, against the reference"
ROUTES=$(python3 - <<'PY'
import re
src = open("frontend/src/app.rs", encoding="utf-8").read()
for m in re.finditer(r'path!\(\s*"([^"]*)"\s*\)', src):
    p = m.group(1)
    if ":" in p or "*" in p:
        continue          # needs a sample value; not a URL
    print(p)
PY
)
if [ -z "$ROUTES" ]; then
  printf 'no comparable routes found in app.rs\n'
  fail=1
else
  # shellcheck disable=SC2086
  python3 deploy/dom_parity.py $ROUTES
  [ $? -eq 0 ] || fail=1
fi

say "summary"
if [ "$fail" = 0 ]; then
  printf 'all checks green\n'
else
  printf 'red — the counts above are the remaining work; docs/parity-budget.md tracks it\n'
fi
exit $fail
