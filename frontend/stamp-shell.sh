#!/usr/bin/env sh
# Build frontend/dist/index.html from the single tracked shell (index.html),
# substituting a cache-busting stamp for __BUILD__.
#
# Why a stamp and not just a filename: the assets are build output with stable
# names, and with no Cache-Control the edge cached the previous build for four
# hours. A URL that changes per build makes "deployed" and "visible" the same
# event. The stamp is the contents' hash, so rebuilding unchanged assets
# produces the same URLs and nothing is re-downloaded.
set -eu
cd "$(dirname "$0")"

for f in dist/pkg/pyfedi.js dist/pkg/pyfedi_bg.wasm dist/pkg/pyfedi.css; do
  [ -s "$f" ] || { echo "missing $f — build the assets first"; exit 1; }
done

STAMP=$(cat dist/pkg/pyfedi.js dist/pkg/pyfedi_bg.wasm dist/pkg/pyfedi.css \
  | sha256sum | cut -c1-12)

sed "s/__BUILD__/$STAMP/g" index.html > dist/index.html

if grep -q '__BUILD__' dist/index.html; then
  echo "stamp substitution failed: __BUILD__ survived into dist/index.html"
  exit 1
fi
echo "stamped dist/index.html with $STAMP"
