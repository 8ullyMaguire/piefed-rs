#!/usr/bin/env bash
# DOM parity for one route: the class/id vocabulary the reference ships, against
# the one this port ships.
#
# The reference (pyfedi) server-renders, so it can be read with curl. The port is
# a wasm SPA: `curl` returns a shell with no page in it, so the port has to be
# read with a real browser — headless Chrome, DOM dumped after the app mounts.
# That is also what makes this the blank-page gate: an empty #root, or a
# #shell-loading that never went away, fails here before any class is compared.
#
# Usage:
#   deploy/dom-parity.sh /communities
#   deploy/dom-parity.sh / /communities /about
#   deploy/dom-parity.sh --all              # every route in docs/route-manifest.csv
#
# Environment: REF_BASE, PORT_BASE, CHROME_BIN.
#
# Exit: 0 match · 1 missing tokens · 2 port did not mount · 3 not comparable.
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
exec python3 "$HERE/dom_parity.py" "$@"
