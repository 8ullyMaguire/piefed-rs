#!/usr/bin/env bash
# CANONICAL COPY: this file also lives in the repo at
#   <repo>/deploy/deploy-piefed.sh
# and the two must stay byte-identical. They drifted once: the fix for the two
# gaps below (build the backend; restart the unit) was made in the vault's copy
# only, so a later pass reading the repo concluded the deploy could not have
# been fixed at all. If you change one, copy it to the other in the same commit.
#
# Deploy piefed-rs (FerrisFeed) on thinkcentre behind nginx.
#
#   cloudflared (remotely managed, dashboard) -> nginx :8020 -> app 127.0.0.1:8021 -> postgres 127.0.0.1:5432/piefed
#
# Same shape as every other service on this host: the app listens on loopback,
# nginx owns the public port, cloudflared targets the nginx port.
#
# Idempotent. Re-run after `rsync --delete` of the repo: the frontend assets are
# build output and are NOT in git, so a synced tree has frontend/dist/index.html
# and nothing to load with it.
#
# When you rsync, exclude what only exists on this host:
#   rsync -a --delete --exclude target --exclude .git --exclude node_modules \
#     --exclude uploads --exclude frontend/dist ./ thinkcentre:<repo>/
# `uploads/` is user media (created empty below) and a plain --delete from a
# workstation tree wipes it.
# build output and are NOT in git, so a synced tree has frontend/dist/index.html
# and nothing to load with it.
set -euo pipefail

PUBLIC_PORT=8020
APP_PORT=8021
DOMAIN=piefed.polarisocial.xyz

H=/home/alvaro
REPO=$H/code/piefed-rs
BIN=$H/.cargo-target/piefed-rs/release/ferrisfeed-backend
UNIT=$H/.config/systemd/user/piefed.service
ENV_FILE=$H/.config/systemd/user/piefed.env
PW_FILE=$H/.config/piefed-db-password
DB=piefed
ROLE=piefed

say() { printf '\n== %s\n' "$*"; }

# ------------------------------------------------------- 0. frontend assets
say "frontend assets (Leptos CSR: JS + wasm + Tailwind CSS)"
export PATH=$H/.local/share/cargo/bin:$H/.local/bin:$PATH
FE_TARGET=$H/.cargo-target/piefed-frontend

for t in wasm-bindgen; do
  command -v "$t" >/dev/null || {
    echo "MISSING $t on PATH. It is not installed by this script:"
    echo "  rustup target add wasm32-unknown-unknown"
    echo "  wasm-bindgen: https://github.com/wasm-bindgen/wasm-bindgen/releases  (version MUST match Cargo.lock)"
    exit 1
  }
done

# A wasm-bindgen CLI that does not match the crate version in Cargo.lock fails
# with an opaque parse error, so check it here where the message can say why.
LOCK_WB=$(awk -F'"' '/^name = "wasm-bindgen"$/{f=1} f&&/^version/{print $2; exit}' "$REPO/Cargo.lock")
CLI_WB=$(wasm-bindgen --version | awk '{print $2}')
if [ "$LOCK_WB" != "$CLI_WB" ]; then
  echo "wasm-bindgen CLI $CLI_WB != Cargo.lock $LOCK_WB — they must match exactly"
  exit 1
fi
echo "wasm-bindgen $CLI_WB matches Cargo.lock"

(
  cd "$REPO/frontend"
  CARGO_TARGET_DIR=$FE_TARGET cargo build --release --target wasm32-unknown-unknown --bin ferrisfeed-frontend
  mkdir -p dist/pkg
  wasm-bindgen --target web --no-typescript --out-dir dist/pkg --out-name pyfedi \
    "$FE_TARGET/wasm32-unknown-unknown/release/ferrisfeed-frontend.wasm"
)
# dist/index.html is derived: it rewrites the shell's __BUILD__ stamp with
# a hash of the assets, so a deploy changes the asset URLs and the edge
# cannot keep serving the previous build.
sh "$REPO/frontend/stamp-shell.sh"
ls -l "$REPO/frontend/dist/pkg"

# ------------------------------------------------- 0a. install the SPA files
# Building is not deploying. nginx serves the SPA from /var/www/piefed and NOT
# from the repo (ADR 0032: the backend has no route for "/"), so without this
# copy the unit runs the new binary while every browser keeps loading the
# previous wasm bundle — a deploy that reads as successful and changes nothing a
# visitor can see. `rm -rf` the three asset trees first: `cp -rL` without
# --delete leaves files that were removed from public/ behind forever.
say "install the SPA into /var/www/piefed"
sudo install -d -o www-data -g www-data /var/www/piefed
sudo rm -rf /var/www/piefed/pkg /var/www/piefed/static /var/www/piefed/bootstrap
sudo cp -rL "$REPO/frontend/dist/." /var/www/piefed/
sudo chown -R www-data:www-data /var/www/piefed
printf 'installed: %s files\n' "$(sudo find /var/www/piefed -type f | wc -l)"

# ------------------------------------------------- 0b. backend release binary
# This step used to be manual, and the failure mode is silent: the service keeps
# serving the previous binary, so a deploy "succeeds" while nothing changed.
# CARGO_TARGET_DIR is the same one BIN is read from, so the two cannot drift.
say "backend release binary"
(
  cd "$REPO"
  CARGO_TARGET_DIR=$H/.cargo-target/piefed-rs cargo build --release --bin ferrisfeed-backend
)
ls -l "$BIN"

# ---------------------------------------------------------------- 1. database
say "database"
if [ ! -s "$PW_FILE" ]; then
  umask 077
  openssl rand -hex 24 > "$PW_FILE"
fi
chmod 600 "$PW_FILE"
PW=$(cat "$PW_FILE")

if [ "$(sudo -u postgres psql -tAc "SELECT count(*) FROM pg_roles WHERE rolname='$ROLE'")" = "0" ]; then
  sudo -u postgres psql -v ON_ERROR_STOP=1 -c "CREATE ROLE $ROLE LOGIN PASSWORD '$PW'" >/dev/null
  echo "created role $ROLE"
else
  # Re-asserting the password keeps the env file and the database in step.
  sudo -u postgres psql -v ON_ERROR_STOP=1 -c "ALTER ROLE $ROLE LOGIN PASSWORD '$PW'" >/dev/null
  echo "role $ROLE already existed, password re-asserted"
fi

if [ "$(sudo -u postgres psql -tAc "SELECT count(*) FROM pg_database WHERE datname='$DB'")" = "0" ]; then
  sudo -u postgres createdb -O "$ROLE" "$DB"
  echo "created database $DB owned by $ROLE"
else
  echo "database $DB already existed"
fi

# Migration 000 creates both, but it does so as the app role. Pre-creating them
# as the superuser means the first start cannot fail on extension privileges.
sudo -u postgres psql -v ON_ERROR_STOP=1 -d "$DB" -q \
  -c "CREATE EXTENSION IF NOT EXISTS pg_trgm; CREATE EXTENSION IF NOT EXISTS pgcrypto;"
echo "extensions pg_trgm + pgcrypto present"

# ------------------------------------------------------------------ 2. env file
say "environment file ($ENV_FILE, mode 600)"
install -d -m 700 "$H/.config/systemd/user"
umask 077
if [ -f "$ENV_FILE" ] && grep -q '^JWT_SECRET=' "$ENV_FILE"; then
  JWT=$(grep '^JWT_SECRET=' "$ENV_FILE" | cut -d= -f2-)
  echo "keeping the existing JWT_SECRET (rotating it would invalidate live sessions)"
else
  JWT=$(openssl rand -hex 32)
  echo "generated a new JWT_SECRET"
fi
# ------------------------------------------------- 2a. federation, from the estate
# The declaration in estate.toml is the single source of truth: every site
# carries `[site.capabilities] federation = [...]`, nginx's
# estate-federation-off.conf refuses the six ActivityPub paths for the sites
# that declare none, and the app must answer the same way — measured 2026-11-11,
# `/post/1`, `/comment/1` and `/u/{name}` answered real activity+json from the
# app while the edge refused WebFinger and NodeInfo for the same host.
#
# So the declaration is read here and written into the env file, where
# `backend/src/federation.rs` reads it. No second place to edit, and no way for
# the app and the edge to disagree without one of them being restarted.
ESTATE_TOML=$H/code/estate/estate.toml
FEDERATION=$(python3 - "$ESTATE_TOML" "$DOMAIN" <<'PYFED'
import sys, tomllib
path, domain = sys.argv[1], sys.argv[2]
try:
    data = tomllib.load(open(path, "rb"))
except FileNotFoundError:
    # No estate checkout on this host: the app decides from FEDERATION's default
    # (on) rather than being told "off" by a missing file.
    print("unset")
    sys.exit(0)
sites = data.get("site") or []
caps = next((s.get("capabilities", {}) for s in sites if s.get("hostname") == domain), None)
if caps is None:
    print("unset")
else:
    print("activitypub" if "activitypub" in (caps.get("federation") or []) else "off")
PYFED
)
case "$FEDERATION" in
  activitypub) echo "estate.toml declares federation for $DOMAIN → the app will serve ActivityPub" ;;
  off)         echo "estate.toml declares no federation for $DOMAIN → the app refuses the AP surface (404, the edge's envelope)" ;;
  *)           echo "no declaration found for $DOMAIN in $ESTATE_TOML — leaving FEDERATION unset (the app's default: on)" ;;
esac

cat > "$ENV_FILE" <<EOF
# piefed-rs (FerrisFeed) — written by deploy-piefed.sh
# The app listens on loopback only; nginx :$PUBLIC_PORT is the public listener.
DATABASE_URL=postgres://$ROLE:$PW@127.0.0.1:5432/$DB
JWT_SECRET=$JWT
PORT=$APP_PORT
BIND_ADDR=127.0.0.1:$APP_PORT
DOMAIN=$DOMAIN
# The public URL is not derivable from PORT when a proxy sits in front: without
# this, every URL the app publishes would carry :$APP_PORT.
PUBLIC_URL=https://$DOMAIN
UPLOAD_DIR=$REPO/uploads
# From estate.toml's [site.capabilities] federation for this hostname
# (read by federation.rs). "off" refuses /.well-known/webfinger,
# /.well-known/nodeinfo, /inbox, /u/*, /c/*, /post/{id}, /comment/{id} and the
# collections under them, with the same JSON envelope the edge answers; unset
# means the app federates.
${FEDERATION:+FEDERATION=$FEDERATION}
EOF
chmod 600 "$ENV_FILE"
mkdir -p "$REPO/uploads"
echo "wrote DATABASE_URL/JWT_SECRET/PORT/BIND_ADDR/DOMAIN/PUBLIC_URL/UPLOAD_DIR"

# ------------------------------------------------------------- 3. systemd unit
say "systemd user unit"
cat > "$UNIT" <<EOF
[Unit]
Description=PieFed-RS (FerrisFeed) — federated link aggregator API + SPA
After=network.target postgresql.service

[Service]
Type=simple
# The SPA fallback serves frontend/dist/index.html relative to the working
# directory, so this must stay the repository root.
WorkingDirectory=$REPO
EnvironmentFile=$ENV_FILE
ExecStart=$BIN
Restart=on-failure
RestartSec=5

[Install]
WantedBy=default.target
EOF
echo "wrote $UNIT"

# --------------------------------------------------------------- 4. nginx site
say "nginx site on :$PUBLIC_PORT -> 127.0.0.1:$APP_PORT"
# The vhost this script would write is the pre-ADR-0032 shape: `location /` proxies
# EVERYTHING to the app, which has no route for "/" — that is ledger 372, the front
# page answering 404 while the unit was healthy. The live host runs the split
# version (static SPA at /var/www/piefed, /api/ + /uploads/ + /post/ +
# /.well-known/ proxied). Overwriting it silently would re-break the front door,
# so the write is skipped when the installed vhost already serves the SPA.
if sudo grep -q 'root /var/www/piefed' /etc/nginx/sites-available/piefed 2>/dev/null; then
  echo "existing vhost serves the SPA from /var/www/piefed (ADR 0032) — left untouched"
  echo "  to re-write it from this script (the OLD shape), run: sudo rm /etc/nginx/sites-available/piefed"
else
sudo tee /etc/nginx/sites-available/piefed >/dev/null <<EOF
server {
    listen $PUBLIC_PORT;
    server_name $DOMAIN;

    # $PUBLIC_PORT is the PUBLIC port -- it is what the Cloudflare route
    # ($DOMAIN -> http://localhost:$PUBLIC_PORT) targets, and nginx owns
    # it. The app is piefed-rs on loopback $APP_PORT under the
    # piefed.service user unit. Do not put the app on $PUBLIC_PORT.
    #
    # The app is bound with BIND_ADDR=127.0.0.1:$APP_PORT, so it is not
    # reachable directly on any interface -- if this vhost is down the port
    # refuses connections rather than serving the app unproxied.

    proxy_read_timeout 60s;
    proxy_send_timeout 60s;
    proxy_connect_timeout 10s;

    # Uploads (images/video) go through the API.
    client_max_body_size 25m;

    location = /sitemap.xml {
        proxy_pass http://127.0.0.1:$APP_PORT;
        proxy_set_header Host \$host;
        proxy_set_header X-Forwarded-Proto \$scheme;
        proxy_set_header Accept-Encoding "";
    }

    location / {
        proxy_pass http://127.0.0.1:$APP_PORT;
        proxy_http_version 1.1;
        proxy_set_header Host \$host;
        proxy_set_header X-Real-IP \$remote_addr;
        proxy_set_header X-Forwarded-For \$proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto \$scheme;
    }
}
EOF
fi
sudo ln -sfn /etc/nginx/sites-available/piefed /etc/nginx/sites-enabled/piefed
echo "enabled /etc/nginx/sites-enabled/piefed"

say "nginx config test"
sudo nginx -t

say "reload nginx"
sudo systemctl reload nginx

# ------------------------------------------------------- 5. enable (boot-safe)
say "enable the unit (Linger is set on this account, but an unenabled unit does not come back after a reboot)"
systemctl --user enable piefed.service
systemctl --user is-enabled piefed.service

# --------------------------------------------------- 5b. restart + health check
# Without this the unit keeps the binary it started with, so a rebuild is
# invisible from the public URL — the deploy reads as successful and changes
# nothing. Restart, then assert the app answers, so a bad binary fails here
# rather than at the next visitor.
say "restart onto the new binary"
systemctl --user restart piefed.service
for i in 1 2 3 4 5 6 7 8 9 10; do
  if curl -sf -m 3 "http://127.0.0.1:$APP_PORT/api/health" >/dev/null; then
    break
  fi
  sleep 1
done
printf 'active: %s\n' "$(systemctl --user is-active piefed.service)"
HEALTH=$(curl -s -m 5 "http://127.0.0.1:$APP_PORT/api/health" || true)
if printf '%s' "$HEALTH" | grep -q '"status":"ok"'; then
  echo "health: ok"
else
  echo "health: FAILED — $HEALTH"
  journalctl --user -u piefed.service -n 20 --no-pager || true
  exit 1
fi

# --------------------------------------------------------- 6. summary / checks
say "state"
printf 'binary:  %s\n' "$(ls -l "$BIN" 2>/dev/null || echo MISSING -- build --release first)"
printf 'linger:  %s (needed for a user unit to survive logout)\n' "$(loginctl show-user alvaro 2>/dev/null | grep -o 'Linger=.*' || echo unknown)"
printf 'public:  nginx :%s\napp:     127.0.0.1:%s\n' "$PUBLIC_PORT" "$APP_PORT"
printf '\nCloudflare route to add:\n  %s  ->  http://localhost:%s\n' "$DOMAIN" "$PUBLIC_PORT"
