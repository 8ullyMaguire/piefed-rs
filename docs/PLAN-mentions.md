# PLAN — mentions: the route that could only return empty

## Why this, measured rather than inherited

Two ends of the same feature are dead in this port, and each is dead on its own:

| end | evidence |
|---|---|
| **nothing writes it** | `GET /user/mentions` (`backend/src/alpha_user_reply.rs:541`) reads `notification WHERE notif_type = 6`. Nothing in `backend/src/` ever inserts `notif_type = 6`; the only writers are `7` (chat message, `chat.rs:206`) and `20` (report, `chat.rs:950`, `private_message.rs:414`). The route can only ever return an empty list. |
| **nothing reads it** | A reply's ActivityStreams Note hardcodes `"tag": []` (`backend/src/activitypub.rs:541`), while the post's Page fills the same field from its hashtags (`:440`). So a reply that mentions someone federates with no `Mention`, on a path that is live: `comment.rs:646` → `enqueue_comment_create` → `reply_to_activity` → `reply_to_note`. |

`NOTIF_MENTION = 6` in upstream (`app/constants.py:62`), and the port's own reader agrees on the
number, the `targets.comment_id` key, and the URL shape. The reader is the spec here.

## The upstream reference (pyfedi, read at `/home/alvaro/code/python/pyfedi`)

`app/shared/tasks/notes.py::send_reply` (`:82-236`) is the reply half; `pages.py::send_post` is the
post half of the same feature. Every rule below is a line in it:

| rule | upstream |
|---|---|
| handle pattern | `r"@([a-zA-Z0-9_.-]*)@([a-zA-Z0-9_.-]*)\b"` over `reply.body` (`:90-91`) |
| recipients | `recipients = [parent.author]` **plus** each resolvable handle (`:89`) |
| local vs remote lookup | `search_for_user(user_name)` when the handle's server is `SERVER_NAME`, else `search_for_user(f"{name}@{server}")` (`app/user/utils.py:115-134`) |
| self-exclusion | local branch only: `if user_name != user.user_name` (`:96`) |
| dedupe | by `ap_id` when the candidate has one, else by `user_name` (`:106-111`) |
| `mention_tag()` | `'@' + user_name + '@' + (ap_domain or SERVER_NAME)` (`app/models.py:1588`) |
| `public_url()` | `ap_public_url or f"{SERVER_URL}/u/{user_name}"` (`:1457`) |
| `is_local()` | `ap_id is None or ap_profile_id.startswith(SERVER_URL)` (`:1247`) |
| notify locals | `NOTIF_MENTION`, title `You have been mentioned in comment {id}`, url `{SERVER_URL}/comment/{id}`, subtype `comment_mention`, targets `{gen, post_id, author_user_name, comment_id, comment_body}`, skipping the parent author, incrementing `unread_notifications` (`:118-147`) |
| `tag` | `[{'href': r.public_url(), 'name': r.mention_tag(), 'type': 'Mention'} for r in recipients]` then `tag.extend(reply.tags_for_activitypub())` (`:155-158`) |
| `cc` | `[community.public_url()]` plus every recipient's `public_url()` (`:150-158`) |
| delivery | a copy of the Create is POSTed to each recipient whose instance domain was not already addressed (`:224-227`) |

## What changes, and the decisions inside it

### 1. `backend/src/mentions.rs` (new)

```rust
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

- **A handle with an empty half is skipped, not queried.** Upstream's `search_for_user` throws on
  `@foo@` (it splits on `@` and unpacks two values), and `send_reply`'s `except: pass` swallows it,
  so the observable behaviour is "skipped". The port says that outright.
- **Resolution does not fetch remote actors.** Upstream's `search_for_user` defaults to
  `allow_fetch=True` and will fetch an unknown remote actor over AP. This port resolves against
  known users only. Named gap, not an accident: an outbound actor fetch inside a reply write path
  is its own feature with its own failure modes (network in a user-facing write, and an unbounded
  actor table). A mention of an unknown remote handle is therefore *absent* rather than wrong.
- **The local lookup keeps upstream's `ap_id IS NULL`,** which is what distinguishes a local user
  from a remote user who happens to share the name — the mutation that will be tested.
- **A blocked instance is not consulted.** Upstream raises for a handle whose server is in
  `BannedInstances`; the port's defederation lives in `instance`/`instance_block` and is not wired
  here. Named gap.

### 2. `reply_to_note` / `reply_to_activity` take the recipients

`reply_to_note(reply, mentions: &[MentionRecipient])`, same for `reply_to_activity`. They cannot be
resolved inside: both are sync and pure, and the two call sites that matter are async. The
signature change is deliberate — there is exactly one caller of `reply_to_activity`
(`enqueue_comment_create`) and one test, so the compiler enumerates the whole blast radius.

### 3. `OutboxReplyRow` gains `parent_author_id: Option<i64>`

Upstream's `parent` is the parent *reply* when there is one, and `reply.post` otherwise, so the
loader selects `COALESCE(parent.user_id, p.user_id)`. Without it the Note cannot carry the parent
author's `Mention`, which is upstream's first recipient.

### 4. `comment.rs` notifies after the insert

`mentions::notify_locals(...)` runs immediately after the reply row exists — before the federation
enqueue, mirroring upstream, where the notification happens **before** the delivery guards
(`:118` precedes `:147`). A notification must not depend on federation succeeding.

### 5. Delivery to mentioned inboxes

`enqueue_comment_create` enqueues one copy of the Create to each **remote** recipient's inbox, via
the existing `enqueue_to_inbox`. Deviation, named: upstream dedupes by *instance domain* against the
domains it already addressed; this port dedupes by inbox URL within the call. A mentioned user who
is also a follower of the author may therefore receive the activity twice, which ActivityPub
tolerates (the duplicate is idempotent on the receiver) but upstream would not send.

### 6. What is NOT in this slice, said out loud

- **Hashtags on replies.** `tag.extend(reply.tags_for_activitypub())` has no port equivalent: there
  is no reply↔tag table (`tag` and `post_tag` exist; `reply_tag`/`comment_tag` do not). This slice
  makes `tag` carry mentions and leaves the hashtag half as a schema task.
- **`to`/`cc` parity beyond recipients.** Upstream's reply Note is `to=[Public]`, `cc=[community]`
  + recipients; this port also addresses the parent author in `to` and the author's followers in
  `cc`. That is this port's delivery choice and this slice does not relitigate it — it appends.
- Post bodies are not parsed for mentions here. `send_post` does the same thing for posts; the post
  path is a second slice with its own loader.

## Verification

```bash
cd ~/code-local/rust/piefed-rs/backend
cargo test --lib mentions                 # the parser table, no DB
cargo test --lib reply_to_note            # the tag/cc shape
bash ../scripts/test-lane.sh t2_alpha_user_reply_tests mention_tests
```

1. **Parser, unit:** local handle, remote handle, two handles, the same handle twice, a handle that
   is the author, `@foo@` (empty server) skipped, no handle at all, case folded, a handle followed
   by punctuation.
2. **Object shape, unit:** with one recipient, `note["tag"]` contains
   `{"type":"Mention","href":…,"name":…}` and `note["cc"]` contains the href; with no recipients
   `tag` is `[]` (the pre-existing assertion must keep passing).
3. **End to end, lane:** user B replies to a post mentioning local user C →
   a `notification` row exists for C with `notif_type = 6`, `subtype = comment_mention`,
   `targets->>'comment_id'` equal to the new reply; `GET /user/mentions` as C returns exactly that
   row; and C's `unread_notifications` moved.
4. **Negative:** the same reply does **not** notify the parent author (upstream's exclusion), and a
   reply with no handle writes no notification.
5. **Mutation gate** — each probe must redden a *named* test:
   - drop the mention from `tag` → shape test;
   - resolve remote handles as local (`ap_id IS NULL` dropped) → the name-collision test;
   - include the parent author in the notifications → the negative test;
   - write `notif_type = 6` as the wrong subtype → the lane test asserts the subtype;
   - skip the self-exclusion → the parser/resolve test.
