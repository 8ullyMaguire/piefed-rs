#!/usr/bin/env bash
# Every route the client declares, fetched through the estate's public entry
# point — not `localhost:8020`, and not only `/`.
#
# The list is read out of `frontend/src/app.rs`, so a route added there and not
# here cannot hide: `app.rs` is the single list of routes the SPA serves, and
# this script asserts that each one comes back from the edge as the SPA shell.
# What it cannot see is what the shell renders; the DOM half of the gate is a
# browser pass (see the UI ledger, row 18).
#
# Usage:  deploy/route-parity.sh [base-url]
set -u

BASE=${1:-${BASE:-https://piefed.polarisocial.xyz}}
REPO=$(cd "$(dirname "$0")/.." && pwd)
APP="$REPO/frontend/src/app.rs"

[ -r "$APP" ] || { echo "cannot read $APP"; exit 1; }

# A route's parameters need a live sample: `:name` and `:id` are not fetchable
# as written.
sample() {
  case "$1" in
    *":name"*) printf '%s' "${1//:name/meta}" ;;
    *":id"*)   printf '%s' "${1//:id/1}" ;;
    *"*any"*)  printf '%s' "${1//\*any/no-such-route}" ;;
    *)         printf '%s' "$1" ;;
  esac
}

# The shell is all the edge serves; the SPA turns it into a page. A browser's
# Accept header matters on `/post/:id`, which answers `application/activity+json`
# to anything that does not ask for HTML.
fail=0
rows=0
while IFS= read -r raw; do
  rows=$((rows + 1))
  path=$(sample "$raw")
  url="$BASE$path"

  headers=$(curl -s -D- -o /tmp/route-parity.$$ \
      -H 'Accept: text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8' \
      "$url")
  code=$(printf '%s\n' "$headers" | head -1 | awk '{print $2}')
  ctype=$(printf '%s\n' "$headers" | tr -d '\r' | awk 'tolower($1)=="content-type:"{print $2}')
  root=$(grep -c 'id="root"' /tmp/route-parity.$$ 2>/dev/null || true)
  root=${root:-0}

  verdict=ok
  case "$ctype" in
    text/html*) ;;
    *) verdict="not html ($ctype)" ;;
  esac
  [ "$code" = "200" ] || verdict="HTTP $code"
  [ "$root" -ge 1 ] || verdict="no #root in body"

  printf '%-22s %-3s %-26s %s\n' "$path" "$code" "$ctype" "$verdict"
  [ "$verdict" = "ok" ] || fail=1
done < <(grep -o 'path!( *"[^"]*" *)' "$APP" | sed 's/path!( *"//; s/" *)//')

rm -f /tmp/route-parity.$$

echo
if [ "$rows" -eq 0 ]; then
  echo "FAIL — no routes were read out of $APP; the extractor is broken, not the site"
  exit 1
fi
if [ "$fail" -ne 0 ]; then
  echo "FAIL — a route did not come back as the SPA shell through $BASE"
  exit 1
fi
echo "PASS — $rows routes served the SPA shell through $BASE"
