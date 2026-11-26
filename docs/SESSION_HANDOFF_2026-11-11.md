> Current-state pointer: [docs/STATUS.md](STATUS.md) (derived 2026-11-26; this file is retained).

# piefed-rs — Session Handoff (2026-11-11)

Supersedes `SESSION_HANDOFF_2026-08-14.md` for anything about parity measurement.
The August survey is still the reference for *what upstream has*; this file is the
reference for *how we measure it* and *what the numbers are*.

## Project status

Deployed and healthy: **https://piefed.polarisocial.xyz** — thinkcentre user unit
`piefed.service` behind nginx :8020, app 127.0.0.1:8021, Postgres `piefed`.
Last deploy this session: both deploys exit 0, nginx reload ok, `health: ok`.

Parity state, measured (all four instruments run today):

| instrument | number |
|---|---|
| routes the spec registers | **630** decorators / 20 files, 415 answer GET |
| page-shaped routes the port answers | **10/364 (2.7%)** |
| base.html shell, anonymous state | **0 missing** (62 classes, 20 ids — was 33 short) |
| routes whose DOM matches the reference | **2/8** comparable (`/about`, `/login`) |

## What's DONE this session (committed)

`e5115de` S0 harness — manifest, budget, shell parity, DOM parity, one command
`59abf17` snapshots record the vocabulary, not the raw DOM; `--compare` is a gate
`1586108` allowances file for deliberate absences; tags wrapper; the real cause of two reds
`03ab592` `/`'s missing count is a lower bound, not a constant
plus vault: `~/secondbrain/10-Projects/piefed-rs/2026-11-11f-s0-harness.md`

Shell ported from `app/templates/base.html` into `frontend/src/components.rs` +
`app.rs`: Communities dropdown (`communities_menu_parent`/`communities_menu`),
search item `#search`/`fe-search`, mobile `#search-link`, iOS back
`#navbar-back-ios`/`fe-back`, the three shell dialogs (voting/reaction/loading —
15 ids), `#btn_add_home_screen`, `#timeSpent`, and the colour icon's resting
`fe-eye`.

## The four instruments (read `docs/parity.md` before using them)

```bash
deploy/parity-check.sh                 # all four, one exit code (needs Chrome)
deploy/parity-check.sh --no-browser    # manifest + budget only

deploy/route_manifest.py --check       # docs/route-manifest.csv vs the spec (ast)
deploy/parity_budget.py --check        # docs/parity-budget.md vs manifest + app.rs
deploy/shell_parity.py                 # base.html per state; --strict, --dump-expected
deploy/dom-parity.sh /about            # one route; exits 0/1/2/3, all meaningful
deploy/reference_snapshot.py           # docs/reference/<date>/ — then --compare
```

Three facts that cost time to learn, do not re-derive them:

1. **The reference cannot be read with curl.** piefed.social closes plain-HTTP
   connections (`000` / `RemoteDisconnected`). Both sides are dumped with headless
   Chrome. `CHROME_BIN` or `~/.cache/ms-playwright/chromium-1248/...`.
2. **Do not compare base.html's flat class list to a page.** Every class in it is
   inside a Jinja branch; `shell_parity.py` evaluates each token's `{% if %}` stack
   per state. A flat comparison reports ~47 phantom gaps.
3. **Do not hash the reference DOM.** Nonces, csrf and per-post ids make it differ
   every load. The snapshot hashes the vocabulary; `--compare` names what moved and
   writes `UNSTABLE.txt`.

## Known reds, with the reason (do not "fix" these in markup)

| route | missing | real cause |
|---|---|---|
| `/tags` | `pt-4`, `table`, `table-responsive-sm`, `table-striped` | `select count(*) from tag` = **0** — the page renders "There are no tags to display" |
| `/statistics` | `table`, `table-responsive`, `fe-external` | its query needs `instance.active_1mo > 0`; both rows are 0 |
| `/` | 32–52, moves per run | the post teaser, S2 (M017–M032); count varies with the feed served |

Three tokens are allowed absences with an owner in `deploy/parity-allowances.txt`:
`baguetteBox-button` (S12 lightbox), `fe-explore` (S11), `fe-moon` (S1 theme
default). `--strict` re-checks them.

Not comparable, exit 3, never counted as a match: `/communities`, `/register`,
`/submit` (the reference answered 49 B or hung) and every parameterised route.

## S0 row status

| row | state |
|---|---|
| M001.1–2 harness red on today's code | done |
| M001.3 base.html class for class | done for `anonymous`; the four signed-in states exit 3 until the port has a session |
| M002.1–2 manifest red on today's code | done (630 routes; 620 unanswered, 354 page-shaped) |
| M002.3 / M003.3 / M004.3 "green without weakening" | **not closable in S0** — their gate is coverage, i.e. S1–S13 |
| M003.1–2 snapshots red on today's code | done (4 routes twice, diff empty; control run red) |
| M004.1–2 budget red on today's code | done (10/364, 2.7%) |

## Build / deploy / verify

```bash
# check the frontend compiles (wasm target)
cd frontend && cargo check --target wasm32-unknown-unknown

# deploy: rsync from the workstation, run the script on thinkcentre
# --exclude uploads is NOT optional: uploads/ lives only on the server (user
# media, recreated empty by deploy-piefed.sh:196), and a plain --delete from a
# workstation tree wipes it. frontend/dist/ is excluded for the same reason at
# lower stakes — it is build output, rebuilt by every deploy.
rsync -a --delete --exclude target --exclude .git --exclude node_modules \
  --exclude uploads --exclude frontend/dist \
  ./ thinkcentre:/home/alvaro/code/piefed-rs/
ssh thinkcentre 'cd /home/alvaro/code/piefed-rs && ./deploy/deploy-piefed.sh'

# verify what a reader actually gets
deploy/parity-check.sh
```

`deploy-piefed.sh` builds the backend and the Leptos CSR assets (trunk/wasm +
Tailwind), installs/restarts the unit and reloads nginx. It is idempotent; re-run
after any `rsync --delete`, because `frontend/dist/` is build output and not in git.

## Gotchas from this session

* `pkill -f reference_snapshot.py` kills your own wrapper shell too (the pattern
  matches the command string). Kill by PID.
* A full-manifest snapshot sweep (`--all`) is ~1 h and must be a scheduled job: the
  reference answers intermittently, and an inline run has now failed twice.
* `frontend/dist/` is a stale-SPA trap: a missing build renders every route blank
  with HTTP 200. `shell_parity.py` catches it (empty `#root` → exit 2).
* `rsync --delete` without `--exclude uploads` deletes the server's user media.
  This session's deploys ran without it; `uploads/` was empty (4 KB, no files), so
  nothing was lost — but the exclude is in the command above now, and once the
  instance accepts uploads, omitting it is data loss.
* The local `~/.local/share/concord/concord.db` has not been written since Nov 7 and
  holds 8 ferrisfeed features, no milestones — the live Concord is on thinkcentre.

## Ten next steps, in the order that costs least per row closed

1. **S1 M005–M008** — side pane, view-filter nav, skip links: the shell vocabulary
   is now exact, so these are page-level and each is a small diff the harness verifies.
2. **Close `/tags` and `/statistics` by giving them data** — add tags to the seeded
   posts and a monthly-active count, then both pages go green with no markup change.
3. **An authenticated shell state** — a test account on the port unlocks four
   `shell_parity.py` states (authenticated, unread, community, admin) that are
   currently exit 3; today that is the largest measured blind spot.
4. **Post teaser (M017–M032) is `/`'s 32–52 tokens** — the single biggest parity win
   per unit of work, because it is also every feed and community page.
5. **Wire the harness into CI or a nightly cron** — `parity-check.sh` on push, and
   `reference_snapshot.py --all` nightly with `--compare` against yesterday.
6. **Seed federated instances (S15)** — `/statistics` needs real peer rows; the
   fetch/send paths are stubs, so this is the first honest federation slice.
7. **Decide the `/search` destination** — the nav ships `#search` for parity but the
   page is S11; either port basic search or let it 404 loudly in the not-found page.
8. **S12 lightbox** — removes the `baguetteBox-button` allowance and with it the
   first line of `parity-allowances.txt`.
9. **S11 explore** — `/topics`, which removes the `fe-explore` allowance and gives
   the Explore dropdown a destination instead of a comment.
10. **Push the S0 rows into Concord's ferrisfeed board** (on thinkcentre, where the
    live DB is) so the board agrees with `docs/parity.md` instead of drifting.
