# The parity harness (S0)

Four instruments and one command. Every later milestone's "matches pyfedi" claim
cites one of these, so they are described here once: what each one measures, the
gate command, and what it says today.

```bash
deploy/parity-check.sh                 # all four, one exit code
deploy/parity-check.sh --no-browser    # manifest + budget only (no Chrome needed)
```

## Why the whole harness reads through a browser

The reference must be read with a browser and so must the port:

* **the reference** (piefed.social) closes plain-HTTP connections at its edge.
  `curl` gets `000`/0 bytes and `urllib` gets `RemoteDisconnected` — both
  reproduced 2026-11-11. A browser is the only client that gets the HTML.
* **the port** is a wasm SPA: `curl` returns a shell with no page in it.

So both sides are dumped with headless Chrome (`--dump-dom`,
`--virtual-time-budget=20000`) and compared as DOM, not as bytes. That is also
what makes the reading immune to template refactors on the reference while still
catching what matters: the class and id vocabulary `styles.css` actually targets.

The cost is real: ~8 s per dump, so a full-manifest sweep is about an hour. The
defaults are scoped to the routes that matter (the port's own routes).

## 1. `deploy/route_manifest.py` — what the spec registers

```bash
deploy/route_manifest.py            # write docs/route-manifest.csv
deploy/route_manifest.py --check    # exit 1 if the CSV is stale
```

Parsed with `ast`, one row per `@bp.route` decorator.

**Today: 630 routes across 20 files, 415 of them answer GET.**

The milestone catalogue said 485, from
`grep -rc "@bp.route(" app/ --include=*.py`. That formula counts two things it
should not: it only matches the blueprint literally named `bp` (a `@post_bp.route`
is invisible to it), and it counts the two decorators that are commented out
(`app/community/routes.py:264`, `app/feed/routes.py:342`). Counted three ways on
the same tree:

| formula | count | what it counts |
|---|---|---|
| `grep -rc "@bp.route("` | 504 | only `bp`, comments included |
| `grep -rcE "@[a-z_]+\.route\("` | 632 | every blueprint, comments included |
| `ast` (this tool) | **630** | every blueprint, comments excluded |

630 is the number the budget uses.

## 2. `deploy/parity_budget.py` — how much of that surface has a page

```bash
deploy/parity_budget.py            # write docs/parity-budget.md
deploy/parity_budget.py --check    # exit 1 if stale
```

**Today: `10/364 (2.7%)` of the page-shaped surface.** 364 = the 415 GET routes
minus API, feed and ActivityPub paths. Coverage counts exact path matches after
parameter normalisation (`/post/:id` ≈ `/post/<int:post_id>/`), so it is a lower
bound. The file also names the two port routes with no spec counterpart
(`/submit`, `/tags/:name`).

## 3. `deploy/shell_parity.py` — base.html, class for class

```bash
deploy/shell_parity.py                      # anonymous state, live port
deploy/shell_parity.py --state unread       # a state the port cannot enter yet
deploy/shell_parity.py --dump-expected      # token counts per state, no network
```

A naive "every class in base.html" check is wrong: all 32 classes and 15 ids the
port was missing were inside a Jinja branch — `current_user.is_authenticated`,
`current_user.unread_notifications`, `active_parent == 'communities'`,
`show_explore()`, `current_user.font == 'dyslexic'`. That first version reported
47 gaps, none of which were gaps. So the expected set is computed **per state**:
each token carries the stack of `{% if %}` conditions enclosing it (including
`{% else %}` as the negation of its branch, and inline one-line conditionals),
and only the tokens whose conditions hold in the named state are required.

`anonymous` is the only state the deployed port can be put into today; the others
report **NOT COMPARABLE** and exit 3 rather than comparing two empty sets.

**Before the shell port: 33 tokens missing (18 classes, 15 ids).** After it:
**0 missing — 62/62 classes and 20/20 ids present.**

Can it fail? Pointed at a control file containing one class the port does not
have:

```
$ BASE_HTML=/tmp/fake_base.html deploy/shell_parity.py
MISSING 1 (1 classes, 0 ids):
  class zzz_not_in_port
exit=1
```

What the shell port added (`frontend/src/components.rs`, `app.rs`), all from
`base.html`:

| element | base.html | why it was missing |
|---|---|---|
| Communities dropdown (`communities_menu_parent`, `communities_menu`, `dropdown`) | `:200-215` | the port had a plain link; upstream's is a dropdown |
| search item (`#search`, `fe-search`) | `:297` | not ported |
| mobile search (`#search-link`) | `:347` | not ported |
| iOS back (`#navbar-back-ios`, `fe-back`) | `:160` | not ported |
| colour icon resting state (`fe-eye`) | `:298` | the port started at `fe-sun`/`fe-moon` |
| voting + reaction dialogs, `#loading_animation` | `:354-382` | not ported |
| install prompt (`#btn_add_home_screen`), `#timeSpent` | `:324`, `:339` | not ported |

## 4. `deploy/dom_parity.py` — one route, reference against port

```bash
deploy/dom-parity.sh /communities            # one route
deploy/parity-check.sh                       # every route the port declares
```

Exit codes are the contract: `0` every reference token is present · `1` tokens
are missing (they are listed) · `2` the port did not mount (empty `#root`, or
`#shell-loading` still there — the blank-page gate) · `3` not comparable (the
reference answered nothing).

Three tokens are noise in the reference itself, not findings, and are dropped
before the comparison: `class="None"` (a Jinja template rendering a None
variable), and any expression fragment glued to a class name.

Three more are real absences the port has decided not to have yet. They live in
`deploy/parity-allowances.txt` with the reason and what would remove each one:

| token | why it is allowed | removed by |
|---|---|---|
| `baguetteBox-button` | injected by pyfedi's lightbox after load | shipping a lightbox (S12) |
| `fe-explore` | the Explore item, gated on `show_explore()` | an `/explore` or `/topics` page (S11) |
| `fe-moon` | the colour icon for a light theme; the port defaults to dark and ships `fe-sun` | a light default, or a stored-theme seed (S1) |

An allowed token is printed as `allowed`, never counted, and `--strict` re-checks
them: run strict and the allowance disappears, which is the point of keeping the
list in a file with reasons instead of in the code.

**Today, on the 8 comparable routes:**

| route | result |
|---|---|
| `/about` | **ok** — every reference token present, 3 allowed |
| `/login` | **ok** — every reference token present, 3 allowed |
| `/tags` | 4 missing: `pt-4`, `table`, `table-responsive-sm`, `table-striped` — the *data* is missing, not the markup |
| `/statistics` | 3 missing: `table`, `table-responsive`, `fe-external` — same |
| `/` | 32–52 missing depending on the run (ref 156c/111i, then 173c/393i) — the post teaser, i.e. S2 |

`/`'s number moves because the reference serves a different feed each load: a
page with 12 posts has more of the teaser's vocabulary than one with 3. The count
is a lower bound, not a constant, and it is the same reason the snapshot records
a vocabulary rather than a hash.

The two red pages are red for a measured reason, checked against the database
rather than guessed at:

```
$ psql -d piefed -c "select count(*) from tag"        → 0
$ psql -d piefed -c "select domain, active_1mo from instance"
  suki.polarisocial.xyz   | 0
  piefed.polarisocial.xyz | 0
```

`/tags` renders "There are no tags to display" because the instance has no tags;
`/statistics` renders "There are no instances to show" because its query requires
`active_1mo > 0` and this instance's own monthly-active count is 0. The table
markup with the reference's exact classes is in `pages.rs` and renders as soon as
there is a row to put in it. Neither is a markup defect, and neither is fixed by
editing markup — which is exactly why the check names the tokens instead of
reporting "page differs".

`/communities`, `/register`, `/submit` were not comparable in this run: the
reference answered 49 bytes or hung. `dom_parity.py` exits 3 for those rather than
counting them as matches.

## 5. `deploy/reference_snapshot.py` — the reference, frozen

```bash
deploy/reference_snapshot.py             # the port's routes → docs/reference/<date>/
deploy/reference_snapshot.py --all       # every manifest route (~1 h)
```

One file per route: the class/id vocabulary, a sha256 **of that vocabulary**, and
whether it rendered. No timestamps, sorted keys.

The raw DOM is deliberately not hashed. Two runs of the same page returned
different `dom_sha256` values (nonces, csrf tokens, per-post element ids), and a
hash that differs every run turns "byte-identical" into a claim nobody can meet.
Hashing the vocabulary keeps the property that matters: it is stable when the
page's classes are.

Measured, twice, on the four routes the reference answers reliably:

```
$ deploy/reference_snapshot.py /about /login /tags /statistics
$ deploy/reference_snapshot.py --compare /tmp/rs_a /about /login /tags /statistics
compare: 4 snapshots, none moved — re-run is byte-identical      exit 0
```

And it fails when it should — one token added to a copy of the previous run:

```
$ deploy/reference_snapshot.py --compare /tmp/rs_bad /about
compare: 4 snapshots, 1 moved
  about.json: differs
      zzz_control_token                                          exit 1
```

`--compare` writes what moved to `UNSTABLE.txt` beside the snapshots, because a
live reference does inject a few tokens after load (`baguetteBox-*`, a
`low_bandwidth` session flag) and the honest form of "stable" is the stable set
plus a named exception list.

A full-manifest sweep (`--all`) is about an hour and is not run by
`parity-check.sh`: the reference answers intermittently, and a sweep slow enough
to be accurate is a scheduled job, not a pre-deploy gate.

Two things the snapshot does *not* record, and why: **status** and
**content-type**. The reference's edge closes plain-HTTP connections, so neither
is observable without a browser, and `--dump-dom` does not expose response
headers. `rendered: false` plus a `reason` is the honest substitute — a document
with no body is recorded as not rendered, never as a 200 that was never seen.

Routes with a parameter (`/c/:name`) or a catch-all are recorded as
`resolvable: false`, because no browser can be pointed at them: dumping one tells
you about a 404, not about the page.

## Wiring

`deploy/parity-check.sh` runs all four and returns one exit code. It is *not*
called from `deploy-piefed.sh`: the deploy runs on thinkcentre, which has no
browser, and a check that silently skips itself is worse than one you run on
purpose. Run it from a workstation before deploying, or after.

## Estate navigation exception

The desktop and mobile navbars carry one link that pyfedi does not: **Atlas**
(`https://atlas.polarisocial.xyz`), the Polaris estate metadata catalogue. It is deliberate estate
wiring in `frontend/src/components.rs`, not accidental drift. DOM parity compares the reference's
class/id vocabulary against the port (it catches tokens missing from the port, not extra port
links), and the route manifest is unchanged, so no allowance entry is needed; if a future strict
parity pass compares link sets, exempt the `Atlas` nav link by name rather than removing it.

## What S0 does not close

| row | state | what closes it |
|---|---|---|
| M001.1–2 harness, red on today's code | done | — |
| M001.3 base.html class for class | done for `anonymous` | the four signed-in states need a session on the port (shell_parity `--state`) |
| M002.1–2 manifest, red on today's code | done | — |
| M002.3 "green without weakening" | **not closable in S0** | green means the port answers 630 routes; that is S1–S13, and the number is `docs/parity-budget.md` |
| M003.1–2 snapshots, red on today's code | done | 4 routes twice, diff empty; control run red (above) |
| M003.3 "green without weakening" | **not closable in S0** | green means a snapshot of all 630 routes; the reference answers intermittently, so a full sweep is a scheduled job (~1 h), not a gate |
| M004.1–2 budget, red on today's code | done | — |
| M004.3 "green without weakening" | **not closable in S0** | same as M002.3: the budget goes green when the coverage does |

The three "green without weakening" rows are not failures of the harness — they
are the harness working. They are the only S0 rows whose gate is *coverage*, and
coverage is what S1–S13 are for. What S0 owes, and now has, is the instrument that
counts them and a red number that cannot flatter itself.
