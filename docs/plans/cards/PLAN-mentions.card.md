# Plan card — PLAN — mentions: the route that could only return empty

- Source plan (unchanged): [`docs/PLAN-mentions.md`](../../../docs/PLAN-mentions.md)
- Derived: 2026-11-26 from the source file; no facts added.

## Objective

Two ends of the same feature are dead in this port, and each is dead on its own:

## Exact paths named in the source

- `backend/src/alpha_user_reply.rs:541`
- `backend/src/`
- `chat.rs:206`
- `chat.rs:950`
- `private_message.rs:414`
- `backend/src/activitypub.rs:541`
- `comment.rs:646`
- `app/constants.py:62`
- `targets.comment_id`
- `/home/alvaro/code/python/pyfedi`
- `app/shared/tasks/notes.py::send_reply`
- `pages.py::send_post`
- `r"@([a-zA-Z0-9_.-]*)@([a-zA-Z0-9_.-]*)\b"`
- `reply.body`
- `app/user/utils.py:115-134`
- `app/models.py:1588`
- `{SERVER_URL}/comment/{id}`
- `tag.extend(reply.tags_for_activitypub())`
- `[community.public_url()]`
- `backend/src/mentions.rs`
- `reply.post`
- `comment.rs`
- `mentions::notify_locals(...)`

## Copy-pasteable code (verbatim from source)

```
pub struct MentionRecipient {
    pub user_id: i64,
    pub href: String,       // public_url()
    pub name: String,       // mention_tag()
    pub is_local: bool,
    pub inbox_url: Option<String>,   // ap_inbox_url, else the instance's shared_inbox/inbox
}

pub fn parse_handles(body: &str) -> Vec<(String, String)>;      // lowercased, deduped, order kept
pub async fn resolve(pool, body, author_user_name, parent_author_id) -> Vec<MentionRecipient>;
pub async fn notify_locals(pool, recipients, reply_id, post_id, author_id, parent_author_id) -> usize;
```

```
cd ~/code-local/rust/piefed-rs/backend
cargo test --lib mentions                 # the parser table, no DB
cargo test --lib reply_to_note            # the tag/cc shape
bash ../scripts/test-lane.sh t2_alpha_user_reply_tests mention_tests
```

## Verification

- Repo gate: `cargo test --quiet` — expected: repo suite exits 0 (README Tests section) (source: `README.md`).
- Repo gate: `bash ~/estate-gates/run-gates.sh` — expected: must end: VERDICT: all gates clear (estate-wide gate) (source: `docs/CONTEXT.md`).

Source verification lines (verbatim):

- (`enqueue_comment_create`) and one test, so the compiler enumerates the whole blast radius.
- cargo test --lib mentions                 # the parser table, no DB
- cargo test --lib reply_to_note            # the tag/cc shape
- bash ../scripts/test-lane.sh t2_alpha_user_reply_tests mention_tests
- 5. **Mutation gate** — each probe must redden a *named* test:
- - drop the mention from `tag` → shape test;
- - resolve remote handles as local (`ap_id IS NULL` dropped) → the name-collision test;
- - include the parent author in the notifications → the negative test;
- - write `notif_type = 6` as the wrong subtype → the lane test asserts the subtype;
- - skip the self-exclusion → the parser/resolve test.

## RED/GREEN evidence

- No RED/GREEN evidence recorded in `docs/PLAN-mentions.md`.

The original plan remains at its source path; this card indexes it, it does not replace it.
