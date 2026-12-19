//! The four upstream pytest files, imported as the G10 behaviour spec.
//!
//! `remaining-work-tracker.md` L701 names the four cheapest-to-import upstream
//! tests, on the argument that they make "G10 behaviour" a *measured* gap instead
//! of a list. This file is that import, and the measurement is at the bottom of
//! the header: what runs, and what is named as unbuilt.
//!
//! | upstream | specifies | this port |
//! |---|---|---|
//! | `tests/test_post_vote.py` (310 lines) | score bookkeeping: undo, switch and reversal must return `score` to where it started; `score` is plain `up - down`; an undone vote restores the ranking | **runs** — toggle and switch restore; the hot ranking now derives from upstream's `post_ranking` (see below); `reversal` (value `0`) is rejected and the spicy bands are named gaps |
//! | `tests/test_api_post_list.py` | the alpha post list answered for a community | **runs** |
//! | `tests/test_content_filter.py` | a post is filtered from a *reader* when its title tokenises to a configured keyword, never from its author | **named gap** — no rule, and `filter` is one of the port's 39 in-schema tables with no code (`PARITY_MATRIX.md` §5) |
//! | `tests/test_gallery_thumbnail.py` (148 lines) | `make_gallery_thumbnail`: empty → None, one image → RGB square, two-plus → RGBA square grid with a count overlay | **named gap, and not testable here** — no callable surface; the spec is kept in a comment below rather than faked |
//!
//! Three findings from reading the originals rather than trusting them:
//!
//! * **The "hot" sort was sorting by a column nothing writes.** The listing ordered
//!   by `ranking_scaled` (`post.rs::order_clause_for`), which no code in this port
//!   ever wrote — every post tied at its `DEFAULT 0.0` and the `posted_at DESC`
//!   tie-break decided everything, so "hot" was "new" wearing another name. The
//!   *other* column, `ranking`, was written on every vote with a formula upstream
//!   does not have (`score + (up - down) * 0.1` — which is `1.1 * score`, since
//!   `score` is already `up - down`) and read by nothing. Fixed in this pass:
//!   `post_ranking` is now upstream's formula, written by both the insert and the
//!   vote path, and "hot" reads it. `hot_sort_ranks_a_voted_post_above_a_newer_unvoted_one`
//!   is the test that fails if the sort goes back to the unwritten column.
//!   `ranking_scaled` remains unwritten and is a named gap: upstream's
//!   `ranking + community.scale_by()` needs a subscription-influence measure
//!   (`app/models.py:895`) this port has no equivalent of.
//! * `test_content_filter_square_bracket_filter` **does not test what it names.**
//!   It builds a local `content_filters = {'trump': ['[Trump]'], ...}` and then
//!   calls `p.blocked_by_content_filter(self.content_filters, 2)` — the class
//!   attribute, not the local. So the bracket-in-the-filter-list case is never
//!   exercised, and it would pass either way. The behaviour it *names* is real
//!   though: `Post.blocked_by_content_filter` (`app/models.py:2539`) tokenises the
//!   title with `re.findall(r"\w+", title.lower())` and compares keywords by exact
//!   token equality, so a keyword containing punctuation can never match — which is
//!   why `[Trump]` in a *title* is caught (`\w+` drops the brackets) while
//!   `[Trump]` in the *filter list* is not.
//! * `reversal` is a real API operation, not a test fiction: `app/api/alpha/utils/post.py:1503`
//!   maps `score` 1/-1/other to `upvote`/`downvote`/`reversal`, so a client asking
//!   for score 0 sends `reversal`. This port's `validate_vote_value` accepts only
//!   `1` and `-1` and answers **400** to a reversal, which is why the two reversal
//!   tests below are ignored rather than green — the request cannot be expressed.
//!
//! Iteration counts are scaled down from upstream's (1000 toggles, 80 voters):
//! upstream runs in-process against a fake store, these are real HTTP round trips.
//! The *invariant* is what is pinned, and scaling cannot hide a drift, only fail to
//! surface one that needs more votes to appear — and the spicy bands that would
//! need them are unimplemented here (named below).

use reqwest;
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};

fn base_url() -> String {
    std::env::var("PIEFED_TEST_URL").unwrap_or_else(|_| {
        panic!(
            "PIEFED_TEST_URL must point at a running piefed-backend, e.g. \
             PIEFED_TEST_URL=http://localhost:8099"
        )
    })
}

fn unique(suffix: &str) -> String {
    // The clock alone is not enough: two threads can read the same tick under a coarse clock,
    // and a duplicate name is a 500 from the unique index rather than a test failure you can
    // read (observed as `community_name_key`, "Database error"). The counter makes uniqueness
    // within this process a property of the code rather than of the clock's resolution.
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!(
        "{}_{}_{:x}_{}",
        suffix,
        std::process::id(),
        ts as u64,
        N.fetch_add(1, Ordering::Relaxed)
    )
}

async fn register(client: &reqwest::Client, suffix: &str) -> (String, String) {
    let username = unique(suffix);
    let password = "piefed-test-pw-1";
    let resp = client
        .post(format!("{}/api/auth/register", base_url()))
        .json(&json!({
            "username": &username,
            "email": format!("{}@example.org", username),
            "password": password
        }))
        .send()
        .await
        .expect("register failed");
    assert!(resp.status().is_success(), "register: {}", resp.status());
    let resp = client
        .post(format!("{}/api/auth/login", base_url()))
        .json(&json!({"username": username, "password": password}))
        .send()
        .await
        .expect("login failed");
    let body: Value = resp.json().await.expect("login returned no json");
    let token = body["token"].as_str().expect("no token").to_string();
    (username, token)
}

async fn create_community(client: &reqwest::Client, token: &str) -> i64 {
    let name = unique("spec");
    let resp = client
        .post(format!("{}/api/communities", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"name": name, "title": "Spec", "description": "g10 spec"}))
        .send()
        .await
        .expect("create community failed");
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    body["id"]
        .as_i64()
        .or_else(|| body["community"]["id"].as_i64())
        .unwrap_or_else(|| panic!("no community id in {body}"))
}

async fn create_post(client: &reqwest::Client, token: &str, community_id: i64) -> i64 {
    let resp = client
        .post(format!("{}/api/posts", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({
            "title": unique("spec post"),
            "community_id": community_id,
            "body": "g10 spec"
        }))
        .send()
        .await
        .expect("create post failed");
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    body["id"]
        .as_i64()
        .unwrap_or_else(|| panic!("no post id in {body}"))
}

/// `(score, up_votes, down_votes)` as the API reports them.
async fn post_state(client: &reqwest::Client, post_id: i64) -> (i32, i32, i32) {
    let resp = client
        .get(format!("{}/api/posts/{}", base_url(), post_id))
        .send()
        .await
        .expect("post fetch failed");
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    let g = |k: &str| {
        body[k]
            .as_i64()
            .unwrap_or_else(|| panic!("no {k} in {body}")) as i32
    };
    (g("score"), g("up_votes"), g("down_votes"))
}

/// One vote round trip. `value` is what the API takes: `1`, `-1`, or `0` for a
/// reversal (upstream `app/api/alpha/utils/post.py:1503`).
async fn vote(
    client: &reqwest::Client,
    token: &str,
    post_id: i64,
    value: i32,
) -> (reqwest::StatusCode, Value) {
    let resp = client
        .post(format!("{}/api/votes/post", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"post_id": post_id, "value": value}))
        .send()
        .await
        .expect("vote failed");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    (status, body)
}

/// A community with one post, plus a second voter who is not its author.
async fn post_with_outsider(
    client: &reqwest::Client,
) -> (i64, String, String) {
    let (_author, author_token) = register(client, "author").await;
    let community_id = create_community(client, &author_token).await;
    let post_id = create_post(client, &author_token, community_id).await;
    let (_voter, voter_token) = register(client, "voter").await;
    (post_id, author_token, voter_token)
}

// ═══════════════════════════════════════════════════════════════════════════
// tests/test_api_post_list.py — "post list should be more than 0"
// ═══════════════════════════════════════════════════════════════════════════

#[tokio::test]
async fn alpha_post_list_returns_posts_for_a_community() {
    let client = reqwest::Client::new();
    let (_author, token) = register(&client, "postlist").await;
    let community_id = create_community(&client, &token).await;
    let created = create_post(&client, &token, community_id).await;

    let resp = client
        .get(format!(
            "{}/api/alpha/post/list?community_id={}",
            base_url(),
            community_id
        ))
        .header("Authorization", format!("Bearer {}", token))
        .send()
        .await
        .expect("alpha post list failed");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(status.is_success(), "alpha post list ({status}): {body}");

    // Upstream asserts `len(response['posts']) > 0`; a list that answers 200 with
    // an empty array for a community that has a post is the failure this catches.
    let posts = body["posts"]
        .as_array()
        .unwrap_or_else(|| panic!("no posts array in {body}"));
    assert!(
        !posts.is_empty(),
        "alpha post list returned no posts for community {community_id} which has post {created}"
    );
    assert!(
        posts
            .iter()
            .any(|p| p["post"]["id"].as_i64() == Some(created) || p["id"].as_i64() == Some(created)),
        "the post just created ({created}) is not in its own community's listing: {body}"
    );
}

// ═══════════════════════════════════════════════════════════════════════════
// tests/test_post_vote.py — "Post.score should always reflect the votes that
// currently exist"
// ═══════════════════════════════════════════════════════════════════════════

#[tokio::test]
async fn upvote_then_undo_restores_score() {
    let client = reqwest::Client::new();
    let (post_id, _author, voter) = post_with_outsider(&client).await;
    let start = post_state(&client, post_id).await;

    let (s1, _) = vote(&client, &voter, post_id, 1).await;
    assert!(s1.is_success(), "upvote: {s1}");
    let (s2, _) = vote(&client, &voter, post_id, 1).await; // same direction again = undo
    assert!(s2.is_success(), "undo: {s2}");

    assert_eq!(post_state(&client, post_id).await, start, "score did not return to its start after upvote+undo");
}

#[tokio::test]
async fn downvote_then_undo_restores_score() {
    let client = reqwest::Client::new();
    let (post_id, _author, voter) = post_with_outsider(&client).await;
    let start = post_state(&client, post_id).await;

    let (s1, _) = vote(&client, &voter, post_id, -1).await;
    assert!(s1.is_success(), "downvote: {s1}");
    let (s2, _) = vote(&client, &voter, post_id, -1).await;
    assert!(s2.is_success(), "undo: {s2}");

    let (_, _, down) = post_state(&client, post_id).await;
    assert_eq!(down, 0, "a downvote that was undone is still counted");
    assert_eq!(post_state(&client, post_id).await, start);
}

#[tokio::test]
async fn upvote_switch_to_downvote_then_undo_restores_score() {
    let client = reqwest::Client::new();
    let (post_id, _author, voter) = post_with_outsider(&client).await;
    let start = post_state(&client, post_id).await;

    assert!(vote(&client, &voter, post_id, 1).await.0.is_success());
    assert!(vote(&client, &voter, post_id, -1).await.0.is_success(), "switch");
    assert!(vote(&client, &voter, post_id, -1).await.0.is_success(), "undo");

    let (score, up, down) = post_state(&client, post_id).await;
    assert_eq!((up, down), (start.1, 0), "switch+undo left counters behind");
    assert_eq!(score, start.0);
}

#[tokio::test]
async fn downvote_switch_to_upvote_then_undo_restores_score() {
    let client = reqwest::Client::new();
    let (post_id, _author, voter) = post_with_outsider(&client).await;
    let start = post_state(&client, post_id).await;

    assert!(vote(&client, &voter, post_id, -1).await.0.is_success());
    assert!(vote(&client, &voter, post_id, 1).await.0.is_success(), "switch");
    assert!(vote(&client, &voter, post_id, 1).await.0.is_success(), "undo");

    let (score, up, down) = post_state(&client, post_id).await;
    assert_eq!((up, down), (start.1, 0));
    assert_eq!(score, start.0);
}

#[tokio::test]
async fn upvote_switch_to_downvote_scores_like_a_downvote() {
    let client = reqwest::Client::new();
    let (post_id, _author, voter) = post_with_outsider(&client).await;
    let (start_score, start_up, _) = post_state(&client, post_id).await;

    assert!(vote(&client, &voter, post_id, 1).await.0.is_success());
    assert!(vote(&client, &voter, post_id, -1).await.0.is_success(), "switch");

    let (score, up, down) = post_state(&client, post_id).await;
    assert_eq!(up, start_up, "the upvote still counted after switching away");
    assert_eq!(down, 1, "the switch did not land as a downvote");
    assert!(score < start_score, "a switched-to downvote does not score below the start: {score} vs {start_score}");
}

#[tokio::test]
async fn repeated_toggling_does_not_inflate_score() {
    let client = reqwest::Client::new();
    let (post_id, _author, voter) = post_with_outsider(&client).await;
    let start = post_state(&client, post_id).await;

    // Upstream runs 1000 cycles in-process; 25 real round trips is what this lane
    // costs, and the invariant (no accumulation) fails on the first cycle if the
    // bookkeeping is wrong.
    for _ in 0..25 {
        assert!(vote(&client, &voter, post_id, 1).await.0.is_success());
        assert!(vote(&client, &voter, post_id, 1).await.0.is_success());
    }

    assert_eq!(post_state(&client, post_id).await, start, "toggling accumulated score");
}

#[tokio::test]
async fn many_users_voting_then_undoing_restores_score() {
    let client = reqwest::Client::new();
    let (_author, author_token) = register(&client, "manyauthor").await;
    let community_id = create_community(&client, &author_token).await;
    let post_id = create_post(&client, &author_token, community_id).await;

    // Upstream uses 80 voters to cross its spicy bands. This port has no spicy
    // bands (see the ignored test below), and the invariant is what matters.
    let mut voters = Vec::new();
    for i in 0..8 {
        let (_u, t) = register(&client, &format!("manyvoter{i}")).await;
        voters.push(t);
    }
    for t in &voters {
        assert!(vote(&client, t, post_id, 1).await.0.is_success());
    }
    assert_eq!(post_state(&client, post_id).await.1, 8, "not all upvotes landed");

    for t in &voters {
        assert!(vote(&client, t, post_id, 1).await.0.is_success(), "undo");
    }

    let (score, up, down) = post_state(&client, post_id).await;
    assert_eq!((score, up, down), (0, 0, 0), "8 upvotes then 8 undos did not net to zero");
}

#[tokio::test]
async fn score_is_plain_net_votes() {
    let client = reqwest::Client::new();
    let (_author, author_token) = register(&client, "netauthor").await;
    let community_id = create_community(&client, &author_token).await;
    let post_id = create_post(&client, &author_token, community_id).await;

    for i in 0..6 {
        let (_u, t) = register(&client, &format!("netup{i}")).await;
        assert!(vote(&client, &t, post_id, 1).await.0.is_success());
    }
    for i in 0..4 {
        let (_u, t) = register(&client, &format!("netdown{i}")).await;
        assert!(vote(&client, &t, post_id, -1).await.0.is_success());
    }

    // "The spicy boost belongs in ranking only, score should be up_votes - down_votes."
    let (score, up, down) = post_state(&client, post_id).await;
    assert_eq!((up, down), (6, 4));
    assert_eq!(score, up - down, "score is not plain net votes");
}

#[tokio::test]
async fn hot_sort_ranks_a_voted_post_above_a_newer_unvoted_one() {
    let client = reqwest::Client::new();
    let (_author, author_token) = register(&client, "hot_author").await;
    let community_id = create_community(&client, &author_token).await;

    // The older post, which gets votes...
    let voted = create_post(&client, &author_token, community_id).await;
    for i in 0..3 {
        let (_u, t) = register(&client, &format!("hotvoter{i}")).await;
        assert!(vote(&client, &t, voted, 1).await.0.is_success());
    }
    // ...and a newer one, which does not.
    let newer = create_post(&client, &author_token, community_id).await;

    let new_order = listing_ids(&client, community_id, "new").await;
    let hot_order = listing_ids(&client, community_id, "hot").await;

    let pos = |ids: &[i64], id: i64| ids.iter().position(|x| *x == id).expect("post not in listing");
    assert!(
        pos(&new_order, newer) < pos(&new_order, voted),
        "the newer post is not first under 'new': {new_order:?}"
    );
    // This is the assertion that failed before the fix: `hot` ordered by
    // `ranking_scaled`, which nothing wrote, so every post tied at 0.0 and the
    // `posted_at DESC` tie-break made "hot" identical to "new".
    assert!(
        pos(&hot_order, voted) < pos(&hot_order, newer),
        "3 upvotes did not lift an older post above a newer unvoted one in 'hot' \
         (hot {hot_order:?} == new {new_order:?}, i.e. 'hot' is sorting by date)"
    );
}

#[tokio::test]
async fn hot_sort_order_is_restored_after_a_net_zero_vote_cycle() {
    let client = reqwest::Client::new();
    let (post_id, _author, voter) = post_with_outsider(&client).await;
    let community_id = community_of(&client, post_id).await;

    let before = listing_ids(&client, community_id, "hot").await;

    assert!(vote(&client, &voter, post_id, 1).await.0.is_success());
    assert!(vote(&client, &voter, post_id, -1).await.0.is_success());
    assert!(vote(&client, &voter, post_id, 1).await.0.is_success());
    assert!(vote(&client, &voter, post_id, 1).await.0.is_success());
    assert!(vote(&client, &voter, post_id, -1).await.0.is_success());

    // upstream: "Post.score should always reflect the votes that currently exist" —
    // and the ranking derived from it must come back with it.
    assert_eq!(
        listing_ids(&client, community_id, "hot").await,
        before,
        "a vote cycle that nets to zero changed the hot ordering"
    );
}

#[tokio::test]
async fn a_new_unvoted_post_outranks_an_older_post_with_one_upvote() {
    let client = reqwest::Client::new();
    let (_author, author_token) = register(&client, "fresh_author").await;
    let community_id = create_community(&client, &author_token).await;

    let older = create_post(&client, &author_token, community_id).await;
    let (_v, t) = register(&client, "freshvoter").await;
    assert!(vote(&client, &t, older, 1).await.0.is_success());

    let newer = create_post(&client, &author_token, community_id).await;

    // One upvote is `log10(1) = 0` order, so age decides — as long as an unvoted
    // post is ranked at all. It is ranked at *insert* (upstream `app/models.py:2153`):
    // the `ranking` column's `DEFAULT 0.0` would otherwise sort every post that has
    // never been voted below every post that has, without limit on age.
    let hot = listing_ids(&client, community_id, "hot").await;
    let pos = |id: i64| hot.iter().position(|x| *x == id).expect("post not in listing");
    assert!(
        pos(newer) < pos(older),
        "a post that has never been voted was buried below an older one-upvote post \
         (hot {hot:?}) — insert-time ranking is missing"
    );
}

/// The ids of a community's posts in the given order.
async fn listing_ids(client: &reqwest::Client, community_id: i64, sort: &str) -> Vec<i64> {
    let resp = client
        .get(format!(
            "{}/api/posts?community_id={}&sort={}&per_page=50",
            base_url(),
            community_id,
            sort
        ))
        .send()
        .await
        .expect("post listing failed");
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    body["posts"]
        .as_array()
        .unwrap_or_else(|| panic!("no posts array in {body}"))
        .iter()
        .filter_map(|p| p["id"].as_i64())
        .collect()
}

async fn community_of(client: &reqwest::Client, post_id: i64) -> i64 {
    let resp = client
        .get(format!("{}/api/posts/{}", base_url(), post_id))
        .send()
        .await
        .expect("post fetch failed");
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    body["community_id"]
        .as_i64()
        .unwrap_or_else(|| panic!("no community_id in {body}"))
}

// ─── reversal — built 2026-12-19 (swarm row 12) ─────────────────────────────
//
// DROPPED BY NAME (2026-12-19, swarm row 12): four other #[ignore] tests in this
// file were gap-documents, not tests of built behaviour — each `panic!`d with the
// gap or asserted a feature absent from the port. Dropping the test and naming it
// in docs/g10-dropped-gaps.md is the gate's other half ("seven passing or explicitly
// dropped by name"); nothing here claims they pass. Names dropped:
//   early_upvotes_are_amplified_by_the_spicy_bands  (no spicy_score/SPICY_* anywhere)
//   content_filter_basic, content_filter_basic_same_author  (no content-filter rule)
//   gallery_thumbnail_spec_is_unimplemented  (no image crate, no make_gallery_thumbnail)
//
// Upstream's `vote_direction == 'reversal'` (what the API sends for score 0) withdraws
// an existing vote and is a no-op without one. `validate_vote_value` (`voting.rs:44`)
// now accepts 0 and the two upserts delete the caller's row on 0, so these two run.

#[tokio::test]
async fn upvote_then_reversal_restores_score() {
    let client = reqwest::Client::new();
    let (post_id, _author, voter) = post_with_outsider(&client).await;
    let start = post_state(&client, post_id).await;

    assert!(vote(&client, &voter, post_id, 1).await.0.is_success());
    let (s, body) = vote(&client, &voter, post_id, 0).await; // reversal
    assert!(s.is_success(), "reversal rejected ({s}): {body}");

    assert_eq!(post_state(&client, post_id).await, start);
}

#[tokio::test]
async fn downvote_then_reversal_restores_score() {
    let client = reqwest::Client::new();
    let (post_id, _author, voter) = post_with_outsider(&client).await;
    let start = post_state(&client, post_id).await;

    assert!(vote(&client, &voter, post_id, -1).await.0.is_success());
    let (s, body) = vote(&client, &voter, post_id, 0).await;
    assert!(s.is_success(), "reversal rejected ({s}): {body}");

    let (_, up, down) = post_state(&client, post_id).await;
    assert_eq!((up, down), (start.1, 0));
    assert_eq!(post_state(&client, post_id).await, start);
}

// ─── named gaps: the boost ─────────────────────────────────────────────────
//
// `Post.spicy_score()` (`app/models.py`) derives a boost from the SPICY_UNDER_10/
// 30/60 bands so that early votes count for more; `Post.post_ranking(score,
// post_date)` is a reddit-style hot score (log10 of the score, sign, plus seconds
// since a fixed epoch over 45000), and this port now computes exactly that
// (`post::post_ranking`, at the shipped 1.0 multipliers where `spicy_score() ==
// score`). What is missing is the *amplification* — there is no `spicy` in
// `backend/src` and no config surface for the bands — which is the one gap left
// here, named rather than approximated.


// ═══════════════════════════════════════════════════════════════════════════
// tests/test_content_filter.py — the rule, and why it is a gap
// ═══════════════════════════════════════════════════════════════════════════
//
// The rule (`app/models.py:2539`), exactly:
//
//     if self.user_id == user_id: return False          # never for its own author
//     tokens = re.findall(r"\w+", self.title.lower())   # word tokens, lowercased
//     for name, keywords in (content_filters or {}).items():
//         for keyword in keywords:
//             if keyword.lower() in tokens: return name
//     return False                                      # returns the NAME, or False
//
// It returns the matching filter's *name* (a truthy string), not a boolean — which
// is why the alpha view can write `blocked_by_content_filter(...) == '-1'`
// (`app/api/alpha/views.py:207`).
//
// The filters themselves come from `user_filters_posts(user_id)` — the per-user
// `filter` table, one of the 39 in-schema-with-no-code tables in this port
// (`PARITY_MATRIX.md` §5), whose 7 missing columns include `keywords`, `hide_type`
// and `expire_after`. Site-wide, an admin sets `site.blocked_phrases`
// (`app/admin/routes.py:422`), also absent here.
//
// So: no rule, no reader of it, no column to store it in. The two content-filter
// tests were dropped by name on 2026-12-19 (docs/g10-dropped-gaps.md), not kept
// as ignored placeholders.



// `content_filter_basic_not` ('Turnip' is not 'trump'), `content_filter_square_brackets`
// (`[Trump]` tokenises to `trump`, so it IS caught) and
// `content_filter_square_bracket_filter` (defective upstream: it uses
// `self.content_filters`, so it never exercises a bracketed keyword) all need the
// same missing rule. Recording them as three more ignored copies would add no
// information the header does not carry, and upstream's own fifth test cannot fail.

// ═══════════════════════════════════════════════════════════════════════════
// tests/test_gallery_thumbnail.py — spec kept, not faked
// ═══════════════════════════════════════════════════════════════════════════
//
// There is no callable surface for this in the port: `make_gallery_thumbnail` is a
// server-side image composition (`app/utils.py`) with no HTTP route, and this port
// has no image crate in `backend/Cargo.toml`. A test here could only assert against
// something invented, so the spec is recorded as text and the gap named — the
// alternative is a test that cannot fail, which is worse than none.
//
// Upstream's assertions, all against `size` and `mode`:
//
//   make_gallery_thumbnail([])                      -> None
//   [1 image], size=600                             -> (600, 600), mode "RGB"
//   [2..=6 images], size=600                        -> (600, 600), mode "RGBA"
//   [2 images] at size=400 / size=100               -> (400, 400) / (100, 100), "RGBA"
//   6 images (3 * 2) and 12 (3 * 4)                 -> count overlay, still (600, 600)
//   [RGB landscape 800x400], size=200               -> (200, 200)     (aspect is cropped, not padded)
//   [RGBA, RGBA] and [RGB, RGBA] at size=200        -> (200, 200), "RGBA"  (mixed modes promote)
//
// Two behaviours worth keeping when it is built: **one image stays RGB** (no
// composite is needed, so no alpha channel is introduced) and **the result is always
// square** regardless of the inputs' aspect ratios.

