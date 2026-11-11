#!/usr/bin/env sh
# Build frontend/dist/index.html from the single tracked shell (index.html),
# substituting a cache-busting stamp for __BUILD__.
#
# Why a stamp and not just a filename: the assets are build output with stable
# names, and with no Cache-Control the edge cached the previous build for four
# hours. A URL that changes per build makes "deployed" and "visible" the same
# event. The stamp is the contents' hash, so rebuilding unchanged assets
# produces the same URLs and nothing is re-downloaded.
#
# public/ is hashed too, and copied before the stamp is computed: pyfedi's
# stylesheet is vendored there, and a stylesheet change that left the stamp
# alone would be served from the edge for hours under the old URL — the exact
# failure this script exists to prevent.
set -eu
cd "$(dirname "$0")"

for f in dist/pkg/pyfedi.js dist/pkg/pyfedi_bg.wasm dist/pkg/pyfedi.css; do
  [ -s "$f" ] || { echo "missing $f — build the assets first"; exit 1; }
done

# Vendored, git-tracked assets: bootstrap.min.css, pyfedi's styles.css, the
# feather icon font, logo and favicon. Copied with their original path
# structure — pyfedi's CSS refers to /static/fonts/feather/feather.woff
# absolutely, so a flattened copy would 404 the whole icon font.
if [ -d public ]; then
  # Remove the two trees first: a file deleted from public/ must not linger in
  # dist/ (the deploy copies dist/ over /var/www/piefed with -L, no --delete).
  rm -rf dist/bootstrap dist/static
  cp -R public/. dist/
  echo "copied public/ to dist/ ($(find public -type f | wc -l) files)"
else
  echo "no public/ directory — the vendored pyfedi assets are missing" >&2
  exit 1
fi

STAMP=$({ cat dist/pkg/pyfedi.js dist/pkg/pyfedi_bg.wasm dist/pkg/pyfedi.css; \
          find public -type f -exec cat {} +; } | sha256sum | cut -c1-12)

sed "s/__BUILD__/$STAMP/g" index.html > dist/index.html

if grep -q '__BUILD__' dist/index.html; then
  echo "stamp substitution failed: __BUILD__ survived into dist/index.html"
  exit 1
fi
echo "stamped dist/index.html with $STAMP"
