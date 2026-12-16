# piefed-rs

A **faithful Rust port of [PieFed](https://codeberg.org/rimu/pyfedi)** — the
federated link-aggregation / forum platform — aiming at behaviour-for-behaviour
parity with upstream, with **no enhancements of its own**.

Backend: Rust (Axum 0.8) + PostgreSQL (SQLx 0.8, migrations embedded).
Frontend: Leptos 0.8 (skeleton) + [Photon](https://github.com/Xyphyn/photon) (SvelteKit).

> Looking for the enhanced fork? It is **FerrisFeed**, a separate project built
> on this port that adds features on top of it. It is **not published yet**:
> `git.polarisocial.xyz` does not resolve (measured 2026-11-11), so the fork
> exists only as a local checkout at `/personal/documents/code/rust/ferrisfeed`
> on the build host. This repository is the baseline it is diffed against —
> keep it clean.
>
> The two are different projects with different promises: this one is parity
> with pyfedi and **no enhancements of its own**; FerrisFeed is parity *plus*
> declared additions, every one of them opt-in and default-off, and its own
> README states the three rules that keep it mergeable back into this port.
> Any older link to a `hirrolot19/FerrisFeed` repository was wrong: no such
> repository exists, and this file previously carried *FerrisFeed's* README
> (H1 "FerrisFeed", its tag namespace, its feature list), which is why the two
> were described identically wherever a description is generated from a README.

## Scope

The port's job is to track upstream. When upstream releases a tag, the port
advances **tag by tag**, and nothing is marked done until the previous tag is
complete and verified.

Parity is measured **per behaviour, not per route**: a release can add a dozen
migrations and change helper code by hundreds of lines while adding zero
endpoints. Do not use the route count as a progress metric.

Current upstream target: `codeberg.org/rimu/pyfedi`, `main`. The diff notes and
the gate list (G0–G10, T0+) live in the vault project folder
(`~/secondbrain/10-Projects/piefed-rs/`).

## Tag namespace

- **`v*`** (e.g. `v1.7`) — this port's parity tags, tracking an upstream release.

## Layout

```
backend/          Rust backend (binary: piefed-backend)
frontend/         Leptos CSR frontend (served from frontend/dist)
migrations/       SQLx migrations, ordered; embedded at compile time
tests/            Integration tests (see tests/Cargo.toml for the targets)
docs/             PARITY_MATRIX.md, CONTEXT.md, ARCHITECTURE.md, ...
```

The backend binary is named `piefed-backend`; the deployed unit stays
`piefed.service`. This was a binary rename, not a product rename.

## Running

```sh
CARGO_TARGET_DIR=~/.cache/cargo-target cargo build -p piefed-backend
DATABASE_URL="postgres://piefed@127.0.0.1:5455/piefed" \
  JWT_SECRET=dev-secret-change-me PORT=8099 \
  ~/.cache/cargo-target/debug/piefed-backend
```

Migrations run on startup. **`PORT` defaults to 8006**, which is held by an
unrelated service on the build host, so pass an explicit `PORT` — the binary now
says so and exits 1 rather than panicking.

## Tests

```sh
PIEFED_TEST_URL=http://localhost:8099 PORT=8099 \
  DATABASE_URL="postgres://piefed@127.0.0.1:5455/piefed" JWT_SECRET=dev-secret-change-me \
  cargo test --workspace --no-fail-fast
```

`--no-fail-fast` is required: without it cargo stops at the first failing target
and the remaining targets never run, so a run with one failure looks like a clean
pass.

Two things that bite:

- **Adding a migration does not trigger a rebuild.** `sqlx::migrate!` embeds the
  directory at compile time and cargo does not track it — `touch
  backend/src/main.rs` before rebuilding, or the new migration silently never
  applies.
- **Nullable columns must decode into `Option<T>`** (or the query must
  `COALESCE`). A non-`Option` decode of a NULL column is a latent 500.

## Keeping up with the port

This port tracks `codeberg.org/rimu/pyfedi` `main` tag by tag; local commits are
port fixes only. FerrisFeed is a separate downstream checkout at
`/personal/documents/code/rust/ferrisfeed` (the forge URL is unresolved); it
merges this tree with:

```sh
git remote add port /personal/documents/code/rust/piefed-rs
git fetch port && git log --oneline HEAD..port/main
git merge port/main
```

A conflict is a design defect, not a merge nuisance: fix the addition in
FerrisFeed, never the merge. Never merge FerrisFeed back into this tree.

## License

AGPL-3.0
