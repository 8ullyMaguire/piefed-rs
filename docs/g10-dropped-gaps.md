# G10 upstream-spec gaps — the dropped tests, by name (2026-12-19, swarm row 12)

Row 12's gate: "`cargo test` with 0 ignored; the seven passing or explicitly
dropped by name". The file `tests/integration/g10_upstream_spec_tests.rs` held
**six** `#[ignore]` tests (grep `#\[ignore` over the tree, before the change,
returns the six names below — the row's "seven" counted the "G10 gap set"
paragraph as a test; there was no seventh).

Two could be built in this row; four could not, and are dropped by name here
rather than left as ignored placeholders:

## Built: vote 0 is a reversal (2 tests now run, un-ignored)

- `upvote_then_reversal_restores_score`
- `downvote_then_reversal_restores_score`

`validate_vote_value` (`backend/src/voting.rs`) accepted only 1 and -1, so
`POST /api/votes/post` with `value: 0` answered 400. Upstream's alpha API sends
0 for `vote_direction == 'reversal'` (`app/api/alpha/utils/post.py:1503`), which
withdraws the caller's existing vote and is a no-op when there is none.

Change: `validate_vote_value` accepts 0; `upsert_post_vote` and
`upsert_comment_vote` delete the caller's row when `value == 0` (no-op if
absent) and return `(score, 0)`; `enqueue_post_vote` / `enqueue_comment_vote`
already map non-positive values to Undo-Like. Unit test
`voting::tests::zero_is_a_reversal_and_is_accepted` (RED before the change:
`test voting::tests::zero_is_a_reversal_and_is_accepted ... FAILED`, then
green).

## Dropped by name (4)

| dropped test | why it was a gap-document, not a test |
| --- | --- |
| `early_upvotes_are_amplified_by_the_spicy_bands` | its body was `panic!("unimplemented: spicy amplification…")`; upstream's `Post.spicy_score()` with `SPICY_UNDER_10/30/60` bands has no counterpart in the port (`spicy` appears nowhere in `backend/src`) and no config surface. The ranking it would multiply IS implemented (`post::post_ranking`). |
| `content_filter_basic` | upstream's per-user content-filter rule (`app/models.py:2539`) has no rule, no reader and no column in the port: the `filter` table is in schema with no code and `site.blocked_phrases` is absent. |
| `content_filter_basic_same_author` | the author-exemption half of the same missing rule (`app/models.py:2540`). |
| `gallery_thumbnail_spec_is_unimplemented` | its body was `panic!("unimplemented: make_gallery_thumbnail…")`; `make_gallery_thumbnail` is server-side image composition with no HTTP route and `backend/Cargo.toml` has no image crate. Its assertions remain recorded as text in the test file's comment block. |

## Gate

```
grep -rn "#\[ignore" --include="*.rs" .            -> only the explanatory comment line (0 test attributes)
cargo test --lib voting::tests                      -> 7 passed; 0 failed (zero_is_a_reversal_and_is_accepted ok)
# RED before the change: test voting::tests::zero_is_a_reversal_and_is_accepted ... FAILED (0 passed; 1 failed)
PIEFED_TEST_DATABASE_URL=postgres://piefed:***@127.0.0.1:55432/piefed \
  bash scripts/test-lane.sh g10_upstream_spec_tests  -> 14 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
# mutation (validate rejects 0 again): 12 passed; 2 failed (the two reversal tests)
```

Test lane notes: the lane's `pkill -f 'target/debug/piefed-backend'` never matched a
build with a custom `CARGO_TARGET_DIR` (`…/piefed-rs/debug/piefed-backend`), so a
stale server kept answering and the first green ran against the previous binary — the
pattern is now `debug/piefed-backend`. `DATABASE_URL` honours
`PIEFED_TEST_DATABASE_URL` because the compose postgres cannot bind 127.0.0.1:5432 on
thinkcentre (the system PostgreSQL holds it); the test container runs on
127.0.0.1:55432.
