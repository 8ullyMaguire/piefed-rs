# ROADMAP — ferrisfeed beyond upstream

Status: proposal, 2026-11-11. Owner: piefed-rs (FerrisFeed). Ledger rows: 412, 414, 415.

## The rule this document lives under

FerrisFeed is a **port**: pyfedi is the specification, and `docs/PARITY_MATRIX.md` is the product promise. So every feature below obeys three constraints,
without exception:

1. **Additive and opt-in.** Each lands behind a config key that defaults **off**; with the key off, every ported behaviour and every parity test is
   unchanged. A feature that changes a ported response by default is not a feature, it is a divergence with a wrapper.
2. **A new noun, never a mutation of an upstream noun.** Typed votes get their own table; they do not grow a column on `post_reply_vote`. The moment an
   upstream noun changes shape, the parity matrix becomes fiction and the next upstream sync is a merge war.
3. **Declared in the manifest.** Anything with a knob gets `[[site.features]]`-style declaration in `estate.toml`, so a reader can see what this instance
   actually runs without reading code.

That is the compromise the "drop-in replacement" rule allows: the port stays a port, and the additions are a **layer on top**, visible and switchable.

## Tier A — worth doing first (cheap, reversible, high value)

### A1. Typed votes and reader-side feed filters

**Donor: gravity, already shipped.** `migrations/20261107000004_rating.sql`:

    gravity_reaction    kind IN ('favorite','insightful','funny','wow','sad')          one row per (viewer,target,kind)
    gravity_typed_vote  reason IN ('insightful','funny','informative','agree',
                                   'troll','misleading','off_topic')                   UNIQUE (viewer,target) — one judgement, changeable
    gravity_point_ledger  delta, reason, at                                               a ledger, not a balance

Its own comment states the design rule worth stealing: *"A typed vote says 'here is my judgement, and here is why', costs a point, and is filterable by
the reason it gives. Free-text would be neither filterable nor rankable, so the reasons are a closed list."* And the uniqueness constraint's rationale is
the one that keeps the feature honest: *"A reader who can stack seven reasons on one post has seven votes."*

**What ferrisfeed adds:** the vote kinds (new table, upstream's binary votes untouched) and a **filter expression** on feeds — *exclude posts where
`troll` exceeds N% of typed votes*, *show only `informative`*, *hide anything with a `misleading` majority*. This is the user-facing half of the request
that started this document, and it composes with the blocks ferrisfeed already ships (`/{id}/block`, `/users/{username}/block`, `/{domain}/block`,
`/blocks` — `backend/src/lib.rs:155,197,306-308`).

**Gate:** a reader's feed with `exclude reason=troll, threshold=0.3` drops exactly the posts whose typed-vote share crosses 0.3 and no others; a second
typed vote by the same viewer on the same post updates rather than stacks; upstream's `/api/v3/votes/post` response is byte-identical with the feature off.

**Cost:** small. Two tables, one expression parser, one filter in the listing query path.

### A2. Edit proposals with a vote quorum (stash-box style)

**Donor: stash-box, whose model is exactly this.** `internal/database/migrations/postgres/05_edits.up.sql`:

    edits          id, user_id, operation, target_type, data jsonb, votes int, status, applied bool
    edit_comments  id, edit_id, user_id, text                    (a discussion thread per proposal)

and the status vocabulary observed in its own tests: `pending`, `immediate_accepted` (plus rejected). The rule that makes it work is not the vote count
alone — it is that **the vote is evidence and the edit is the action**: stash-box's resolver says so in a comment, and the identification board carries
`voteCount`, `votedByMe` and an undo, because *"a vote button that silently does nothing"* is the failure mode.

**What ferrisfeed adds:** a proposal object for community-level changes that today only a moderator can make — community description, rules, sidebar,
wiki pages, tag vocabulary. A proposal carries `data jsonb`, a diff, a comment thread, and one vote per account. It applies when the quorum declares it
does; until then nothing visible changes.

**Why a port needs this:** a federated forum's hardest problem is not posting, it is *editing shared state* with people who do not trust each other. Right
now that power is binary (moderator or not), which is the shape that produces both abuse and stagnation.

**Gate:** a proposal by an untrusted account stays `pending` with visible vote count and does not change the community; at quorum it applies in one
transaction and writes an audit row; the same proposal by an account above the trust rung applies immediately and says so in its status (the
`immediate_accepted` case, not a silent shortcut); rejecting requires a reason and appears in the thread.

**Cost:** medium. Three tables (`proposal`, `proposal_vote`, `proposal_comment`), one applier per target type, one page.

### A3. Trust rungs that decide "quorum or immediate"

**Donor: darkhold's ladder + stash-box's `immediate_accepted`.** The two halves already exist separately: darkhold has named rungs with admin overrides
(`/accounts/{id}/trust`), stash-box has the two-speed status. Neither has the other's half.

**What ferrisfeed adds:** the rung becomes a **quorum parameter**, not a badge — rung ≥ N means "your proposal applies immediately", rung < N means "yours
needs K votes". That is a single config table, and it is what stops A2 from becoming either a bottleneck (everything awaits votes) or a rubber stamp.

**Gate:** the same proposal applies immediately for an account at rung 4 and stays pending for an account at rung 1, with the declaration visible in the
response so the difference is observable rather than mysterious.

**Cost:** small, *after* A2 exists. Before it, a rung is decoration.

## Tier B — worth doing, but only once Tier A is real

### B1. Activity windows per community and per account

The port already ships instance-level `active_1mo` / `active_6mo` (`migrations/017_instance_activity_counts.sql`, `backend/src/instance.rs`, cached and
refreshed daily). Extend the same idea down one level: `{d1,d7,d30,d180}` per community and per account, so a listing can sort by "alive" instead of
"newest", and a dead community stops looking identical to a busy one. Donor: piefed-rs itself — this is reuse, not porting. Ledger row 410.

### B2. Curated user lists

Gravity ships §13.2 (`migrations/20261112000000_user_lists.up.sql`, `services/user_list.rs`); threadlight's `src/services/userlist.rs` (452 lines, 4
tables) was its reference. For ferrisfeed the useful shape is a **reading list** of posts/communities with collaborators — and the interesting part is
that a list is filterable by A1's vote kinds, so "my curated `informative` list" is a one-line composition rather than a feature. Ledger row 413.

### B3. A job service for its own scheduled work

The instance already needs periodic work (activity refresh, federation retries, digest). ADR 0048 declares the shared `polaris-jobs` crate with gravity as
donor; ferrisfeed should adopt it rather than grow a timer of its own — with the same refusal rule it applies elsewhere: **no functionality added to the
product**, only to the runner. Ledger row 409.

### B4. Consensus for community decisions (not content votes)

Gravity's `consensus` crate (`Stage`, `Proposal`, `EloMatch`, `VotingPolicy`) answers *decisions with a deadline* — how long a vote runs, what quorum
closes it early, what happens when it fails. If A2 grows past "apply an edit", it should borrow that arithmetic instead of inventing a second voting
engine. Explicitly **not** the same noun as A1: a content vote is an opinion about a post, a decision vote is a binding act on shared state.

## Refusals, and why (these are decisions, not gaps)

| idea | verdict | reason |
|---|---|---|
| Typed votes on **upstream's** post/comment vote endpoints | refuse | that response is a parity surface; the additions live in new endpoints (`/api/v3/typed-votes/...`) with the feature off by default |
| Quorum required for ordinary content votes | refuse | a vote that needs a second vote is not a vote; quorum belongs to shared-state edits (A2) |
| Reviving threadlight's `jury_panels` / `blocklist_entries` | refuse | both were migrated with nothing routing to them; a component for a feature nobody built has no second caller |
| Free-text vote reasons as the primary mechanism | refuse | not filterable, not rankable; free text belongs in the proposal thread (A2's `edit_comments` shape) |

## Order

1. **A1** — smallest change with a user-visible payoff, and it unblocks the composition in B2.
2. **A2** — needs A1's discipline (new nouns, config-gated) to be worth copying.
3. **A3** — reduces A2's false positives; useless before it.
4. **B1**, then **B3** (both are adoption work, not design), then **B2**, then **B4** if A2 grows.

## What "done" looks like for the first one

    # feature off (default): parity is intact
    curl -s localhost:8021/api/v3/votes/post -d '{"post_id":1,"score":1}' | jq -S . > before.json
    # turn on typed votes, vote twice with different reasons
    curl -s localhost:8021/api/v3/typed-votes -d '{"target_type":"post","target_id":1,"reason":"troll"}'
    curl -s localhost:8021/api/v3/typed-votes -d '{"target_type":"post","target_id":1,"reason":"off_topic"}'
    psql -d piefed -Atc "select reason, count(*) from typed_vote group by 1"      -- exactly one row: off_topic
    # the filter bites
    curl -s 'localhost:8021/api/v3/posts?exclude=troll:0.3' | jq '.posts | length'  -- drops the posts over the threshold, no others

A parity run (`bash scripts/test-lane.sh`) must be green with the feature off, and the only tests that change are the ones added beside it.
