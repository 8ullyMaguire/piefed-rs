# Architecture — piefed-rs

Derived 2026-11-26 from repository files and host probes (`systemctl`, `ss`, `estate.toml`). No diagram is guessed; each claim names its evidence.

## Runtime processes

- Cargo workspace members `backend`, `frontend`, `tests` (Cargo.toml); frontend is a Leptos crate with csr/hydrate/ssr features (frontend/Cargo.toml).
- Live: `piefed.service` active, WorkingDirectory `/home/alvaro/code/piefed-rs`, env `~/.config/systemd/user/piefed.env`; two ExecStart binaries (`ferrisfeed-backend`, `piefed-backend`) observed listening on 127.0.0.1:8031 and 8021; nginx on 8020 (host probe).

## Data stores and boundaries

- Data: PostgreSQL via sqlx (backend/Cargo.toml) with migrations run at startup (docs/CONTEXT.md); Redis is described in PROMPT.md technology mapping.

Observed module files (first 25, from the repo tree): .

## Deploy chain

- Deploy chain: unit runs release binaries from `~/.cargo-target/piefed-rs/release/`; `docs/DEPLOY.md` records the Orange Pi/docker path (separate from the live systemd unit).

## Re-derive

```bash
systemctl --user cat piefed.service
ss -ltnp | grep 127.0.0.1
python3 -c "import tomllib;print([s for s in tomllib.load(open('/personal/documents/code/estate/estate.toml','rb'))['site'] if s.get('name')=='piefed'])"
```
