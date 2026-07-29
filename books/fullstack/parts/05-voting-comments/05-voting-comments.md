# Part 5: Voting and Comments

In this part, you will add voting and comments to FerrisFeed. Voting lets users express whether they like a post (upvote) or dislike it (downvote). The total score of a post is the sum of all votes. Comments let users discuss posts. Every comment belongs to a specific post, and comments can have parent comments to support threaded replies.

These two features introduce patterns you have not used yet. Voting uses an upsert pattern with PostgreSQL's `ON CONFLICT DO UPDATE` clause. Instead of checking whether a vote exists before inserting, you write a single SQL statement that inserts a new row or updates an existing one. This pattern is faster and avoids race conditions. Comments introduce a self-referencing foreign key. A comment can optionally reference another comment as its parent, which allows nested replies. The listing endpoint uses a `LEFT JOIN` to calculate each comment's score from the `comment_votes` table.

By the end of this part, your server will expose four new routes:

```rust
.route("/vote", axum_post(voting::vote))
.route("/comments", get(comment::list))
.route("/comments", axum_post(comment::create))
```

The vote endpoint accepts a value of 1 (upvote), -1 (downvote), or 0 (remove vote). The comments endpoints support creating comments and listing comments with their scores.

Here are the database tables from the migration that support these features:

```sql
CREATE TABLE IF NOT EXISTS votes (
    id SERIAL PRIMARY KEY,
    post_id TEXT REFERENCES posts(id) ON DELETE CASCADE,
    user_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    value INTEGER NOT NULL CHECK (value IN (-1, 1)),
    created_at TIMESTAMPTZ DEFAULT NOW(),
    UNIQUE(post_id, user_id)
);

CREATE TABLE IF NOT EXISTS comments (
    id TEXT PRIMARY KEY DEFAULT gen_random_uuid()::text,
    post_id TEXT REFERENCES posts(id) ON DELETE CASCADE,
    author_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    parent_id TEXT REFERENCES comments(id) ON DELETE CASCADE,
    body TEXT NOT NULL,
    created_at TIMESTAMPTZ DEFAULT NOW(),
    updated_at TIMESTAMPTZ DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS comment_votes (
    id SERIAL PRIMARY KEY,
    comment_id TEXT REFERENCES comments(id) ON DELETE CASCADE,
    user_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    value INTEGER NOT NULL CHECK (value IN (-1, 1)),
    created_at TIMESTAMPTZ DEFAULT NOW(),
    UNIQUE(comment_id, user_id)
);
```

The `votes` table stores individual vote records. Each row records one user's vote on one post. The `UNIQUE(post_id, user_id)` constraint ensures that a user can only have one vote per post. This is the constraint that makes the upsert pattern work. The `CHECK (value IN (-1, 1))` constraint restricts values to upvote (1) or downvote (-1). The vote endpoint accepts value 0 to remove a vote, but the actual vote row in the database always stores either 1 or -1.

The `comments` table stores comment text. Each comment has a `post_id` that links it to a post and an optional `parent_id` that links it to another comment. The `parent_id` column references the same `comments` table, which is a self-referencing foreign key. When `parent_id` is NULL, the comment is a top-level comment. When `parent_id` points to another comment, the comment is a reply to that comment.

The `comment_votes` table mirrors the `votes` table but for comments. It has the same structure: a `comment_id`, a `user_id`, a `value` constrained to 1 or -1, and a `UNIQUE(comment_id, user_id)` constraint. Comments have their own voting system separate from posts.

There are indexes to speed up common queries:

```sql
CREATE INDEX IF NOT EXISTS idx_votes_post_id ON votes(post_id);
CREATE INDEX IF NOT EXISTS idx_comments_post_id ON comments(post_id);
CREATE INDEX IF NOT EXISTS idx_comments_parent_id ON comments(parent_id);
```

The `idx_votes_post_id` index speeds up the score calculation query, which groups votes by `post_id` and sums their values. The `idx_comments_post_id` index speeds up the comment listing query, which fetches all comments for a given post. The `idx_comments_parent_id` index speeds up queries that find replies to a specific comment.

Now let me walk you through each chapter.

## Chapter 5.1: The votes table and upsert pattern (ON CONFLICT DO UPDATE)

### The Goal

By the end of this chapter, you will understand the upsert pattern used for voting. You will write the `VoteRequest` struct, the `VoteResponse` struct, and the hard-coded user ID that replaces authentication for now. You will see how PostgreSQL's `ON CONFLICT DO UPDATE` clause lets you write a single INSERT statement that handles both new votes and vote changes.

### Red Phase - The Failing Test

Create a new file at `backend/src/voting.rs`. Add this minimal skeleton:

```rust
use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

#[derive(Debug, Deserialize)]
pub struct VoteRequest {
    pub post_id: String,
    pub value: i32,
}

pub async fn vote(
    State(pool): State<PgPool>,
    Json(req): Json<VoteRequest>,
) -> Result<Json<()>, (axum::http::StatusCode, String)> {
    todo!()
}
```

Now add a unit test at the bottom of the file:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_vote_request_deserialize() {
        let json = r#"{"post_id": "test-id", "value": 1}"#;
        let req: VoteRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.post_id, "test-id");
        assert_eq!(req.value, 1);
    }
}
```

Run the test:

```bash
cargo test -p ferrisfeed-backend voting::tests -- --nocapture
```

The test will fail to compile because the `VoteRequest` struct needs to derive `Deserialize`. Once you add the derive, the test passes, but the `todo!()` in the `vote` function remains. The test does not call `vote`, so the `todo!()` does not panic. The purpose of this initial failing test is to verify that the request type deserializes correctly from JSON.

Now register the module in `main.rs`:

```rust
mod voting;
```

And add the route:

```rust
.route("/vote", axum_post(voting::vote))
```

Run the compiler check:

```bash
cargo check -p ferrisfeed-backend
```

This will fail because the `vote` function returns `Result<Json<()>, ...>` and the body contains `todo!()`. The compiler emits a warning about unused variables `pool` and `req`. The check passes the type-checking phase but will panic at runtime if `vote` is called.

### Tips and Hints

Why use `ON CONFLICT DO UPDATE` instead of a SELECT-then-INSERT pattern? The naive approach is to query the `votes` table to see if a row exists for this user and post, then either INSERT a new row or UPDATE the existing one. That requires two database round-trips and has a race condition: between the SELECT and the INSERT, another request could insert a conflicting row. The upsert pattern does everything in one statement.

What does the `VoteResponse` struct need to contain? Think about what the frontend needs after a user votes: the post ID, the new total score, and the user's current vote value.

What happens when `req.value` is 0? The database only stores 1 or -1. Zero means "remove the vote." How do you remove a vote? The DELETE statement.

### Your Turn

Open `backend/src/voting.rs`. Replace the `todo!()` with real code. You will need:

1. A `VoteResponse` struct with fields: `post_id` (String), `score` (i64), `user_vote` (i32).
2. A `VoteRow` struct (private) with fields: `post_id` (String), `score` (i64), deriving `sqlx::FromRow`.
3. A `vote` handler that:
   - Accepts `State(pool)` and `Json(req)`.
   - Uses a placeholder `user_id` of `"00000000-0000-0000-0000-000000000001"`.
   - If `req.value == 0`, runs DELETE FROM votes WHERE post_id = $1 AND user_id = $2.
   - If `req.value != 0`, runs INSERT INTO votes ... ON CONFLICT (post_id, user_id) DO UPDATE SET value = $3.
   - After the insert or delete, queries the total score with `SELECT post_id, COALESCE(SUM(value), 0) as score FROM votes WHERE post_id = $1 GROUP BY post_id`.
   - Maps the result to a `VoteResponse` and returns `Ok(Json(response))`.

Run the tests after each change. The unit test only checks deserialization, so it should pass quickly. Then confirm the full code compiles with `cargo check -p ferrisfeed-backend`.

### Green Phase - One Solution

Here is the complete `vote` function and supporting types:

```rust
use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

#[derive(Debug, Deserialize)]
pub struct VoteRequest {
    pub post_id: String,
    pub value: i32,  // 1 = upvote, -1 = downvote, 0 = remove vote
}

#[derive(Debug, Serialize)]
pub struct VoteResponse {
    pub post_id: String,
    pub score: i64,
    pub user_vote: i32,
}

#[derive(Debug, sqlx::FromRow)]
struct VoteRow {
    post_id: String,
    score: i64,
}

pub async fn vote(
    State(pool): State<PgPool>,
    Json(req): Json<VoteRequest>,
) -> Result<Json<VoteResponse>, (axum::http::StatusCode, String)> {
    // In production, get user_id from session
    let user_id = "00000000-0000-0000-0000-000000000001".to_string();

    if req.value == 0 {
        // Remove vote
        sqlx::query(
            r#"
            DELETE FROM votes
            WHERE post_id = $1 AND user_id = $2
            "#
        )
        .bind(&req.post_id)
        .bind(&user_id)
        .execute(&pool)
        .await
        .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    } else {
        // Upsert vote
        sqlx::query(
            r#"
            INSERT INTO votes (post_id, user_id, value)
            VALUES ($1, $2, $3)
            ON CONFLICT (post_id, user_id)
            DO UPDATE SET value = $3
            "#
        )
        .bind(&req.post_id)
        .bind(&user_id)
        .bind(req.value)
        .execute(&pool)
        .await
        .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    }

    // Get updated score
    let result = sqlx::query_as::<_, VoteRow>(
        r#"
        SELECT post_id, COALESCE(SUM(value), 0) as score
        FROM votes
        WHERE post_id = $1
        GROUP BY post_id
        "#
    )
    .bind(&req.post_id)
    .fetch_optional(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let (score, user_vote) = match result {
        Some(r) => (r.score, req.value),
        None => (0, 0),
    };

    Ok(Json(VoteResponse {
        post_id: req.post_id,
        score,
        user_vote,
    }))
}
```

Let me explain each piece.

**The request struct:**

`VoteRequest` has two fields. `post_id` identifies which post the user is voting on. `value` is an `i32` that holds 1 for upvote, -1 for downvote, or 0 to remove the existing vote. The database column `value` only accepts 1 or -1 (enforced by a CHECK constraint). Zero is a special sentinel value that triggers a DELETE instead of an INSERT. You could have designed this as an enum (`Upvote`, `Downvote`, `Remove`), but using an integer keeps the code simple and matches how the raw SQL will work.

**The response struct:**

`VoteResponse` has three fields. `post_id` echoes back the post ID so the frontend knows which post's score changed. `score` is the new total after the vote was applied. `user_vote` tells the frontend what the user's current vote is: 1, -1, or 0 (if they removed their vote). The frontend uses this to highlight the active vote button.

**The placeholder user ID:**

The line `let user_id = "00000000-0000-0000-0000-000000000001".to_string();` is a placeholder. In production, this would come from the authenticated user's session. For now, every vote uses the same user ID. This means all votes in development come from the same user. That is fine for testing the upsert and score calculation patterns. When you add real authentication, you will replace this line with `let user_id = session.get("user_id")...`.

**The DELETE branch:**

When `req.value == 0`, the user wants to remove their vote. The handler runs a DELETE statement targeting the specific post and user combination. If no matching row exists (the user never voted), the DELETE affects zero rows and no error occurs. This is safe: removing a non-existent vote is a no-op.

**The upsert branch:**

When `req.value` is 1 or -1, the handler uses the upsert pattern. The INSERT statement includes an `ON CONFLICT` clause:

```sql
INSERT INTO votes (post_id, user_id, value)
VALUES ($1, $2, $3)
ON CONFLICT (post_id, user_id)
DO UPDATE SET value = $3
```

The `ON CONFLICT (post_id, user_id)` clause names the unique constraint. PostgreSQL checks whether a row already exists with the same `post_id` and `user_id` values. If no such row exists, the INSERT proceeds normally. If a row already exists, PostgreSQL runs the `DO UPDATE SET` clause instead of throwing a duplicate-key error. The `value = $3` expression sets the value column to the new value, which is the same bound parameter used in the INSERT.

This is a textbook upsert. It replaces the old value with the new one. If a user upvoted (value=1) and then downvotes (value=-1), the upsert changes the row from 1 to -1. If the user downvotes again (value=-1), the upsert sets value to -1 again, which is a no-op. The row count from `execute` tells you how many rows were affected: 1 for a new insert, 1 for an update, 0 if nothing changed.

**The `execute` vs `fetch_one` distinction:**

Notice that the DELETE and INSERT statements use `.execute(&pool)` instead of `.fetch_one(&pool)`. The `execute` method runs the query and returns a `PgQueryResult` that tells you how many rows were affected, but it does not return any data rows. We use `execute` here because we do not need data back from these statements. We only need to know they ran successfully. The subsequent score query is a separate statement that returns the data we need.

If you used `fetch_one` on the DELETE statement and no rows matched the WHERE clause, `fetch_one` would return an error because it expects exactly one row. Using `execute` avoids this problem: it succeeds even when zero rows are deleted, which is the correct behavior for removing a non-existent vote.

**The score calculation:**

After the INSERT or DELETE, the handler runs a SELECT that calculates the total score:

```sql
SELECT post_id, COALESCE(SUM(value), 0) as score
FROM votes
WHERE post_id = $1
GROUP BY post_id
```

This query groups all votes for the given post and sums their values. The `COALESCE(SUM(value), 0)` expression handles the case where no votes exist. Without `COALESCE`, `SUM(value)` returns NULL when there are no rows in the group. The `fetch_optional` method returns `None` when no rows match, which happens when the post has no votes (all votes were removed, or no one ever voted).

The `match` expression on the result handles both cases:

```rust
let (score, user_vote) = match result {
    Some(r) => (r.score, req.value),
    None => (0, 0),
};
```

When the query returns a row, we use the calculated score and the user's requested value as `user_vote`. When the query returns no rows (no votes at all), the score is 0 and the user's vote is 0.

The final expression constructs the `VoteResponse` and returns it as JSON:

```rust
Ok(Json(VoteResponse {
    post_id: req.post_id,
    score,
    user_vote,
}))
```

### Refactor and Try More

Add validation to reject values other than -1, 0, or 1. The `VoteRequest` struct accepts any `i32`, but the database only accepts -1 and 1. If a client sends value=5, the handler would try to insert it, and PostgreSQL would reject it with a CHECK constraint violation. Return a 400 Bad Request with a descriptive error message instead:

```rust
if req.value < -1 || req.value > 1 {
    return Err((
        axum::http::StatusCode::BAD_REQUEST,
        "Value must be -1, 0, or 1".to_string(),
    ));
}
```

If you add this validation, update the score query to use `COALESCE` correctly. When validation is in place, the database CHECK constraint becomes a safety net rather than the primary validation mechanism. This is defense in depth: the handler catches invalid values early, and the database catches anything that slips through.

Change the score calculation to return early with 0 score if no votes exist. The current implementation always runs two queries: the DELETE/INSERT and the score SELECT. You could optimize by combining the score calculation into the INSERT using a RETURNING clause:

```sql
INSERT INTO votes (post_id, user_id, value)
VALUES ($1, $2, $3)
ON CONFLICT (post_id, user_id)
DO UPDATE SET value = $3
RETURNING post_id, value
```

But this does not give you the aggregate score. Calculating the aggregate requires a separate query or a subquery. The two-query approach is simpler to understand and the performance difference is negligible for a single vote operation. Do not optimize prematurely.

### Watch Out

The `ON CONFLICT` clause names the constraint, not the column. The constraint is `UNIQUE(post_id, user_id)`, which is defined at the table level. If you change the constraint name or add additional unique constraints, you must update the `ON CONFLICT` clause accordingly. Some databases allow `ON CONFLICT (post_id, user_id)` with column names instead of constraint names, but PostgreSQL requires the constraint name or the set of columns that make up a unique constraint.

The `CHECK (value IN (-1, 1))` constraint on the `votes` table does not allow 0. The value 0 is only used in the `VoteRequest` struct as a signal to remove the vote. It is never written to the database. If you accidentally bind `req.value` directly in the INSERT without checking for 0, you will get a database error. The `if req.value == 0` guard prevents this.

The `execute` method returns a `PgQueryResult` that implements `std::fmt::Debug`. You can inspect the number of affected rows with `result.rows_affected()`. This is useful for debugging but not necessary for the handler logic.

The placeholder user ID is hard-coded. Every vote in development comes from the same user. This means a single user can vote multiple times (changing their vote each time), which exercises the upsert path. But it does not test the multi-user scenario where different users cast different votes. You will test multi-user voting in the integration tests in Chapter 5.7.

## Chapter 5.2: The vote endpoint (upvote/downvote/remove)

### The Goal

By the end of this chapter, you will understand how the vote handler handles all three vote actions: upvote (value=1), downvote (value=-1), and remove vote (value=0). You will see how the DELETE path and the upsert path work together, and how the response always includes the current score and the user's vote state.

### Red Phase - The Failing Test

If you have not already, add this unit test to `backend/src/voting.rs` in the `tests` module:

```rust
#[test]
fn test_vote_response_serialize() {
    let resp = VoteResponse {
        post_id: "test-id".to_string(),
        score: 10,
        user_vote: 1,
    };
    let json = serde_json::to_string(&resp).unwrap();
    assert!(json.contains("\"score\":10"));
}
```

Run the test:

```bash
cargo test -p ferrisfeed-backend voting::tests -- --nocapture
```

This test checks that `VoteResponse` serializes to JSON correctly. It creates a `VoteResponse` with a score of 10 and asserts that the JSON output contains the string `"score":10`. The test does not check the full JSON output, only that the score field appears with the correct value. This is a minimal sanity check that the `Serialize` derive works.

If `VoteResponse` does not derive `Serialize`, the test will fail to compile. If the derive is present but the struct fields change, the `Serialize` derive produces JSON that may not match the frontend's expectations. The test catches this.

### Tips and Hints

The `VoteResponse` struct derives `Serialize`. The `Serialize` macro from serde generates code that converts each field to a JSON key-value pair. The default behavior maps field names directly to JSON keys: `post_id` becomes `"post_id"`, `score` becomes `"score"`, `user_vote` becomes `"user_vote"`.

The assertion uses `contains` instead of an exact string comparison. This is deliberate: exact string comparison is fragile because the JSON field order is not guaranteed. The `assert!(json.contains(...))` pattern checks that the important value appears without caring about field order or formatting.

### Your Turn

Make sure `VoteResponse` derives `Serialize`. Add the `Serialize` derive macro to the struct definition if it is not already there:

```rust
#[derive(Debug, Serialize)]
pub struct VoteResponse {
    pub post_id: String,
    pub score: i64,
    pub user_vote: i32,
}
```

Run the tests to confirm they pass. Then test the full handler by starting the server and sending curl requests.

First, make sure the module is registered and the route is added. In `main.rs`:

```rust
mod voting;

// In the api_routes builder:
.route("/vote", axum_post(voting::vote))
```

Start the server:

```bash
cargo run -p ferrisfeed-backend
```

In another terminal, send an upvote:

```bash
curl -X POST http://localhost:8080/api/vote \
  -H "Content-Type: application/json" \
  -d '{"post_id": "test-post-id", "value": 1}'
```

The server responds with the post's score. If the post exists and has no other votes, the score is 1 (one upvote). If the post does not exist in the foreign key reference, the INSERT fails with a foreign key violation. For testing purposes, use a post ID that exists in your database or accept the error.

Send a downvote:

```bash
curl -X POST http://localhost:8080/api/vote \
  -H "Content-Type: application/json" \
  -d '{"post_id": "test-post-id", "value": -1}'
```

This changes the vote from upvote to downvote. The upsert updates the existing row's value from 1 to -1. The response shows score 0 after this change.

Remove the vote:

```bash
curl -X POST http://localhost:8080/api/vote \
  -H "Content-Type: application/json" \
  -d '{"post_id": "test-post-id", "value": 0}'
```

This deletes the vote row. The response shows score 0 and user_vote 0.

### Green Phase - One Solution

The complete vote handler already shown in Chapter 5.1 handles all three cases. Here is a focused explanation of each path.

**Upvote path (value=1):**

The handler enters the `else` branch because `req.value != 0`. It runs the upsert INSERT:

```sql
INSERT INTO votes (post_id, user_id, value)
VALUES ('test-post-id', '00000000-...', 1)
ON CONFLICT (post_id, user_id)
DO UPDATE SET value = 1
```

If this is the first vote from this user on this post, PostgreSQL inserts a new row. If a row already exists (the user had previously downvoted), PostgreSQL updates the value to 1. In either case, the statement succeeds and does not return an error. The `execute` call returns a result indicating that one row was affected.

**Downvote path (value=-1):**

The handler follows the same `else` branch but with value=-1. The upsert either inserts a new row with value=-1 or updates an existing row to value=-1. The `ON CONFLICT` clause handles the transition from upvote to downvote in one statement.

**Remove vote path (value=0):**

The handler enters the `if req.value == 0` branch. It runs a DELETE:

```sql
DELETE FROM votes
WHERE post_id = 'test-post-id' AND user_id = '00000000-...'
```

This removes the vote row if it exists. If no vote row exists for this user and post, the DELETE affects zero rows, which is fine. The handler does not check `rows_affected()` because the outcome is the same either way: the user has no vote on this post.

**Score recalculation:**

After either the INSERT or DELETE, the handler recalculates the score. The score query is the same regardless of which path was taken:

```sql
SELECT post_id, COALESCE(SUM(value), 0) as score
FROM votes
WHERE post_id = 'test-post-id'
GROUP BY post_id
```

After an upvote on a post with no previous votes, the sum of all values is 1. After a downvote, the sum is -1. After removing a vote from a post that had a single vote, the sum of remaining values is NULL (no rows), and `COALESCE` converts that to 0.

**The response:**

The handler returns a `VoteResponse` with the post ID, the calculated score, and the user's current vote value. For value=1 or value=-1, `user_vote` matches the request value. For value=0, `user_vote` is set to 0 in the `None` branch of the match.

### Refactor and Try More

Add a comment to the code explaining why `execute` is used instead of `fetch_one` for the DELETE and INSERT statements. A future developer might not understand the distinction and could change it to `fetch_one`, which would break the DELETE when no rows match.

Add a check for whether the post exists before trying to upsert a vote. If the `post_id` does not reference an existing post, the INSERT fails with a foreign key violation. The current handler returns a generic 500 error in this case. A better implementation would return 404 Not Found:

```rust
// Check post exists
let exists = sqlx::query_scalar::<_, bool>(
    "SELECT EXISTS(SELECT 1 FROM posts WHERE id = $1)"
)
.bind(&req.post_id)
.fetch_one(&pool)
.await
.map_err(|e| ...)?;

if !exists {
    return Err((StatusCode::NOT_FOUND, "Post not found".to_string()));
}
```

This adds an extra database query but provides a much better error message. The trade-off is one more round trip. For a high-traffic endpoint, you might skip the existence check and let the foreign key constraint be the guard. The error message would be less user-friendly but the performance would be better.

### Watch Out

The `value` field in the `VoteRequest` is an `i32`. The `score` field in the `VoteResponse` is an `i64`. These are different integer sizes. The `i64` for score is necessary because `SUM(value)` in PostgreSQL returns a `bigint` (64-bit integer) when summing multiple rows. Even though each vote value is small, the sum could theoretically overflow a 32-bit integer if there are billions of votes. Using `i64` avoids this.

The `user_vote` field in the response is set to `req.value` when the match finds a `Some` result. This means it reports the value the user requested, not necessarily the value that was stored. If the user sends value=1 but the upsert fails silently, the response would still report user_vote=1. In practice, this does not happen because the upsert either succeeds or returns an error. But it is worth being aware of the assumption.

When using the placeholder user ID, every request comes from the same user. You cannot test multi-user scenarios with curl unless you modify the placeholder to simulate different users. The integration tests in Chapter 5.7 will use the real database with proper test setup, but for curl testing, you are limited to a single user's perspective.

## Chapter 5.3: Calculating post scores with COALESCE(SUM)

### The Goal

By the end of this chapter, you will understand the score calculation pattern used in FerrisFeed. The pattern uses `SUM` to aggregate vote values and `COALESCE` to handle the case where no votes exist. You will know why `COALESCE` is necessary, how it interacts with `GROUP BY`, and what happens when a post has zero votes.

### Red Phase - The Failing Test

Open a psql shell connected to your ferrisfeed database:

```bash
psql -d ferrisfeed
```

Insert a test post and a few votes:

```sql
INSERT INTO posts (id, title, body, community_id, author_id)
VALUES ('test-score-post', 'Score Test', 'Testing scores', '00000000-0000-0000-0000-000000000001', '00000000-0000-0000-0000-000000000001');

INSERT INTO votes (post_id, user_id, value)
VALUES
  ('test-score-post', '00000000-0000-0000-0000-000000000002', 1),
  ('test-score-post', '00000000-0000-0000-0000-000000000003', 1),
  ('test-score-post', '00000000-0000-0000-0000-000000000004', -1);
```

Now run the score calculation:

```sql
SELECT post_id, COALESCE(SUM(value), 0) as score
FROM votes
WHERE post_id = 'test-score-post'
GROUP BY post_id;
```

You should see score = 1 (two upvotes worth 2, minus one downvote worth -1, total 1).

Now delete all votes and run the query again:

```sql
DELETE FROM votes WHERE post_id = 'test-score-post';

SELECT post_id, COALESCE(SUM(value), 0) as score
FROM votes
WHERE post_id = 'test-score-post'
GROUP BY post_id;
```

This time, the result is different. There are no rows at all, not a row with score 0. The `GROUP BY` clause groups by `post_id`, but when there are no matching rows, there is nothing to group. The query returns zero rows. If you remove `COALESCE` and run the query, you still get zero rows. The `COALESCE` only matters when there is at least one row but the `SUM` is NULL. With zero rows, even `COALESCE` does not produce a row.

The failing test in our Rust code is hidden: if you call `fetch_optional` when there are no votes, you get `None`. The match expression converts this to score=0. But if you accidentally use `fetch_one` instead of `fetch_optional`, the handler panics with an error like "expected exactly one row, got zero rows." This is the real danger: using the wrong fetch method can crash the server.

Create a unit test that demonstrates this:

```rust
#[test]
fn test_vote_response_serialize() {
    // ... same as before ...
}

#[test]
fn test_vote_response_zero_score() {
    let resp = VoteResponse {
        post_id: "unvoted-post".to_string(),
        score: 0,
        user_vote: 0,
    };
    let json = serde_json::to_string(&resp).unwrap();
    assert!(json.contains("\"score\":0"));
}
```

This test verifies that a zero-score response serializes correctly. It does not test the database query itself, but it confirms that the response type handles zero values.

### Tips and Hints

`SUM(value)` returns NULL when there are no rows in the group. `COALESCE(SUM(value), 0)` replaces that NULL with 0. But if the WHERE clause matches zero rows, there is no group at all. The difference is subtle: no rows vs one row with NULL sum.

`fetch_optional` returns `Ok(None)` when no rows match. `fetch_one` returns an error. Always use `fetch_optional` for queries that might return zero rows.

### Your Turn

Review the score calculation in `voting.rs`. Make sure you understand why `fetch_optional` is used instead of `fetch_one`. Trace through the code path for these scenarios:

1. Post has 3 upvotes and 1 downvote. The vote upsert runs. The score query finds 4 rows. `SUM(value)` = 3 + (-1) = 2. `COALESCE(2, 0)` = 2. `fetch_optional` returns `Some(VoteRow { score: 2 })`. The response has score=2.

2. Post has no votes. The score query finds 0 rows. `fetch_optional` returns `None`. The match hits the `None` arm. The response has score=0, user_vote=0.

3. Post has exactly one upvote, then the user removes it. First request: upsert creates a vote, score=1. Second request with value=0: DELETE removes the vote, score query finds 0 rows, response has score=0.

Test scenario 3 manually with curl. Create a post, upvote it, check the score, remove the vote, check the score is back to 0.

### Green Phase - One Solution

The score calculation is implemented by the `VoteRow` struct and the `fetch_optional` pattern:

```rust
#[derive(Debug, sqlx::FromRow)]
struct VoteRow {
    post_id: String,
    score: i64,
}

let result = sqlx::query_as::<_, VoteRow>(
    r#"
    SELECT post_id, COALESCE(SUM(value), 0) as score
    FROM votes
    WHERE post_id = $1
    GROUP BY post_id
    "#
)
.bind(&req.post_id)
.fetch_optional(&pool)
.await
.map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

let (score, user_vote) = match result {
    Some(r) => (r.score, req.value),
    None => (0, 0),
};
```

Let me explain each part in detail.

**The VoteRow struct:**

`VoteRow` is a private struct that matches the columns returned by the score query. It has two fields: `post_id` and `score`. The `FromRow` derive macro maps column names to struct fields. The `as score` alias in the SQL query ensures the `COALESCE` expression is named `score`, which matches the struct field name.

If you do not use an alias, PostgreSQL would name the column `coalesce`, which would not match the field name `score`. The `FromRow` derive would fail at compile time because it cannot find a struct field named `coalesce`. Always alias calculated columns.

**The COALESCE function:**

`COALESCE` is a standard SQL function that returns the first non-NULL argument. `COALESCE(SUM(value), 0)` returns the sum if it is not NULL, or 0 if the sum is NULL. The sum is NULL when there are no rows in the group. But wait: how can there be a group with no rows?

This is where the interaction with `GROUP BY` matters. The query groups rows by `post_id`. If there are votes for this post, the GROUP BY creates one group. `SUM(value)` adds up all values in that group. If there are no votes for this post, the GROUP BY creates zero groups. The query returns zero rows. `fetch_optional` returns `None`.

So when does `COALESCE` matter? It matters when there are rows but `SUM(value)` is NULL. `SUM` is NULL if the group has rows but all values are NULL. In the `votes` table, the `value` column has a `NOT NULL` constraint, so this cannot happen. But the pattern is used in many PostgreSQL queries where NULL values are possible. Using `COALESCE` is a defensive habit that protects against unexpected NULLs.

**The fetch_optional method:**

`fetch_optional` runs the query and returns `Result<Option<T>>`. It returns `Ok(Some(row))` if exactly one row matches, `Ok(None)` if zero rows match, and `Err(...)` if the query itself fails (connection error, syntax error, etc.).

Why not use `fetch_one`? Because `fetch_one` requires exactly one row. If the query returns zero rows, `fetch_one` returns an error. The error type depends on the database driver, but it is always a runtime error that must be handled. Using `fetch_optional` and matching on the result is cleaner.

**The match expression:**

```rust
let (score, user_vote) = match result {
    Some(r) => (r.score, req.value),
    None => (0, 0),
};
```

When the query returns a row (votes exist), we extract the score from the row and set `user_vote` to the value the user requested. When the query returns no rows (no votes), both score and user_vote are 0. The user_vote is 0 because the user's vote was removed (either by value=0 request or because no vote exists).

This match expression destructures the `Option<VoteRow>` into a tuple. If you have two values to extract, using a tuple avoid repeating code. The alternative would be:

```rust
let score = match result {
    Some(r) => r.score,
    None => 0,
};
let user_vote = match result {
    Some(_) => req.value,
    None => 0,
};
```

The tuple version is more concise and runs the match only once.

### Refactor and Try More

Try running the score query without `COALESCE`:

```sql
SELECT post_id, SUM(value) as score
FROM votes
WHERE post_id = 'test-score-post'
GROUP BY post_id;
```

For a post with at least one vote, the result is the same: the sum of values. For a post with no votes, the query returns zero rows, just like with `COALESCE`. The difference only appears when you have a group with NULL values. Since the `votes` table has a `NOT NULL` constraint on `value`, the `COALESCE` is technically unnecessary here. But keeping it is a good habit.

Add a second score query that shows the count of upvotes and downvotes separately:

```sql
SELECT
    post_id,
    COUNT(*) FILTER (WHERE value = 1) as upvotes,
    COUNT(*) FILTER (WHERE value = -1) as downvotes,
    COALESCE(SUM(value), 0) as score
FROM votes
WHERE post_id = $1
GROUP BY post_id;
```

The `FILTER` clause is a PostgreSQL extension to standard SQL. It counts only those rows that match the condition. This gives you the upvote count and downvote count separately, which you might want to display in the frontend.

### Watch Out

The `score` field in `VoteRow` is `i64`. PostgreSQL's `SUM` function returns `numeric` for `integer` columns, but SQLx maps `numeric` to `i64` when the sum fits in a 64-bit integer. If your application could have more than 2^63 votes on a single post, use `i64` or `BigDecimal` instead. For a social media application, `i64` is more than sufficient.

If you change the score query's column alias from `score` to something else (like `total`), you must update the `VoteRow` struct field name to match. The `FromRow` derive macro maps column names to struct fields case-insensitively, but the names must match. A mismatch causes a compile-time error.

The `fetch_optional` method is only available when the query returns at most one row. If you use `GROUP BY` and the group could have multiple result rows (like listing all posts grouped by community), use `fetch_all` instead. `fetch_optional` is specifically for queries where you expect zero or one row.

## Chapter 5.4: Creating comments on posts

### The Goal

By the end of this chapter, you will write the `create` function in `backend/src/comment.rs`. This function handles a POST request to `/api/comments`. It accepts a JSON body with `post_id`, `body`, and an optional `parent_id`. It inserts a new row into the `comments` table and returns the created comment with its score set to 0.

### Red Phase - The Failing Test

Create a new file at `backend/src/comment.rs`. Add this minimal skeleton:

```rust
use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use chrono::{DateTime, Utc};

#[derive(Debug, Deserialize)]
pub struct CreateCommentRequest {
    pub post_id: String,
    pub body: String,
    pub parent_id: Option<String>,
}

pub async fn create(
    State(pool): State<PgPool>,
    Json(req): Json<CreateCommentRequest>,
) -> Result<Json<()>, (axum::http::StatusCode, String)> {
    todo!()
}
```

Now add a unit test at the bottom of the file:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_comment_request_deserialize() {
        let json = r#"{"post_id": "test-id", "body": "Great post!"}"#;
        let req: CreateCommentRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.post_id, "test-id");
        assert_eq!(req.body, "Great post!");
        assert_eq!(req.parent_id, None);
    }
}
```

Run the test:

```bash
cargo test -p ferrisfeed-backend comment::tests -- --nocapture
```

The test will compile and pass if `CreateCommentRequest` derives `Deserialize`. The `todo!()` in the `create` function does not affect the unit test because the test does not call `create`.

Now register the module in `main.rs`:

```rust
mod comment;
```

And add the route:

```rust
.route("/comments", axum_post(comment::create))
```

Run the compiler check:

```bash
cargo check -p ferrisfeed-backend
```

This compiles but warns about unused variables in the `create` function. The `todo!()` would panic if the endpoint is called.

### Tips and Hints

The `comments` table has a `parent_id` column that references the same `comments` table. This is a self-referencing foreign key. When `parent_id` is NULL, the comment is a top-level comment. When `parent_id` points to another comment, the comment is a reply.

The INSERT statement should use `RETURNING` to get back the auto-generated values: `id`, `created_at`, and `updated_at`. The score for a new comment is always 0 because no votes exist yet.

The `CreateCommentRequest` has a `parent_id` field of type `Option<String>`. This means the client can omit `parent_id` in the JSON (for top-level comments) or include it (for replies). The deserialization handles both cases.

The `author_id` should be a placeholder for now, just like in the post creation endpoint.

### Your Turn

Open `backend/src/comment.rs`. Replace the `todo!()` with real code. You will need:

1. A `CommentResponse` struct with fields: `id`, `post_id`, `body`, `author_id`, `parent_id`, `score` (i64), `created_at` (DateTime<Utc>).
2. A `CommentRow` struct with the same fields, deriving `sqlx::FromRow`.
3. A `create` handler that:
   - Accepts `State(pool)` and `Json(req)`.
   - Uses a placeholder `author_id` of `"00000000-0000-0000-0000-000000000001"`.
   - Runs `INSERT INTO comments (post_id, body, author_id, parent_id) VALUES ($1, $2, $3, $4) RETURNING id, post_id, body, author_id, parent_id, 0 as score, created_at`.
   - Maps the `CommentRow` to a `CommentResponse`.
   - Returns `Ok(Json(comment_response))`.

Run the tests after each change. Then confirm compilation with `cargo check -p ferrisfeed-backend`.

### Green Phase - One Solution

Here is the complete `create` function and supporting types:

```rust
use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use chrono::{DateTime, Utc};

#[derive(Debug, Deserialize)]
pub struct CreateCommentRequest {
    pub post_id: String,
    pub body: String,
    pub parent_id: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct CommentResponse {
    pub id: String,
    pub post_id: String,
    pub body: String,
    pub author_id: String,
    pub parent_id: Option<String>,
    pub score: i64,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct CommentRow {
    id: String,
    post_id: String,
    body: String,
    author_id: String,
    parent_id: Option<String>,
    score: i64,
    created_at: DateTime<Utc>,
}

pub async fn create(
    State(pool): State<PgPool>,
    Json(req): Json<CreateCommentRequest>,
) -> Result<Json<CommentResponse>, (axum::http::StatusCode, String)> {
    // In production, get author_id from session
    let author_id = "00000000-0000-0000-0000-000000000001".to_string();

    let comment = sqlx::query_as::<_, CommentRow>(
        r#"
        INSERT INTO comments (post_id, body, author_id, parent_id)
        VALUES ($1, $2, $3, $4)
        RETURNING id, post_id, body, author_id, parent_id, 0 as score, created_at
        "#
    )
    .bind(&req.post_id)
    .bind(&req.body)
    .bind(&author_id)
    .bind(&req.parent_id)
    .fetch_one(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(CommentResponse {
        id: comment.id,
        post_id: comment.post_id,
        body: comment.body,
        author_id: comment.author_id,
        parent_id: comment.parent_id,
        score: comment.score,
        created_at: comment.created_at,
    }))
}
```

Let me explain each piece.

**The request struct:**

`CreateCommentRequest` has three fields. `post_id` identifies which post the comment belongs to. `body` contains the comment text. `parent_id` is an `Option<String>` that is NULL for top-level comments and Some for replies.

The `parent_id` field is an `Option<String>`. In JSON, this means the client can:

- Omit the field entirely: `{"post_id": "...", "body": "..."}` -> `parent_id` is `None`.
- Include the field with a null value: `{"post_id": "...", "body": "...", "parent_id": null}` -> `parent_id` is `None`.
- Include the field with a string value: `{"post_id": "...", "body": "...", "parent_id": "other-comment-id"}` -> `parent_id` is `Some(...)`.

The `Deserialize` derive handles all three cases correctly by default when the field type is `Option<String>`.

**The response struct:**

`CommentResponse` has seven fields that mirror the `comments` table columns. The `score` field starts at 0 for a new comment because no one has voted on it yet. The `created_at` field is populated by the database's `DEFAULT NOW()` and returned via the `RETURNING` clause.

**The row struct:**

`CommentRow` is identical to `CommentResponse`. It exists for the same reason as `PostRow` in Part 4: separation of concerns between the database layer and the API layer. The `FromRow` derive maps the RETURNING columns to struct fields. The `0 as score` expression in the SQL gives the `score` column a value for `FromRow` to map.

**The INSERT with RETURNING:**

The SQL statement is:

```sql
INSERT INTO comments (post_id, body, author_id, parent_id)
VALUES ($1, $2, $3, $4)
RETURNING id, post_id, body, author_id, parent_id, 0 as score, created_at
```

The `0 as score` expression is a literal integer 0 cast to the column name `score`. This is necessary because the `CommentRow` struct expects a `score` column. Without this expression, the `RETURNING` clause would only return the actual columns in the `comments` table, which does not include `score`. The score is calculated from the `comment_votes` table, but for a new comment, there are no votes, so the score is 0.

**The fetch_one method:**

Unlike the vote handler, the comment create handler uses `fetch_one` instead of `execute`. This is because the INSERT ... RETURNING statement returns one row containing the inserted data. The `fetch_one` method expects exactly one row and returns an error if zero or more than one row is returned. Since INSERT ... RETURNING always returns exactly one row for a successful insert, `fetch_one` is the correct choice here.

**The binding order:**

The bind calls must match the order of the `$N` parameters in the SQL string. `$1` is bound first (`post_id`), `$2` second (`body`), `$3` third (`author_id`), `$4` fourth (`parent_id`). If you reorder the binds, the values will be assigned to the wrong columns. SQLx does not enforce this at compile time; it only checks at runtime when you execute the query. A bind order mismatch produces a runtime error, not a compile-time error.

### Refactor and Try More

Add validation to check that the `post_id` exists before inserting the comment. Like the post existence check in the vote handler, this prevents foreign key violations:

```rust
let post_exists = sqlx::query_scalar::<_, bool>(
    "SELECT EXISTS(SELECT 1 FROM posts WHERE id = $1)"
)
.bind(&req.post_id)
.fetch_one(&pool)
.await
.map_err(|e| ...)?;

if !post_exists {
    return Err((StatusCode::NOT_FOUND, "Post not found".to_string()));
}
```

If `parent_id` is provided, validate that it references an existing comment on the same post. A comment cannot be a reply to a comment on a different post:

```rust
if let Some(ref parent_id) = req.parent_id {
    let parent_exists = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM comments WHERE id = $1 AND post_id = $2)"
    )
    .bind(parent_id)
    .bind(&req.post_id)
    .fetch_one(&pool)
    .await
    .map_err(|e| ...)?;

    if !parent_exists {
        return Err((StatusCode::NOT_FOUND, "Parent comment not found".to_string()));
    }
}
```

This validation ensures that the parent comment belongs to the same post as the new comment. Without this check, a client could create a reply chain that crosses post boundaries, which would confuse the frontend.

Add a character limit for the comment body. A 10,000 character comment might be reasonable for a long-form discussion platform, but for a typical social media site, 500-2000 characters is more appropriate:

```rust
if req.body.len() > 2000 {
    return Err((
        StatusCode::BAD_REQUEST,
        "Comment body must be at most 2000 characters".to_string(),
    ));
}
```

### Watch Out

The `parent_id` in the `comments` table is a self-referencing foreign key. This means you cannot delete a comment that has replies without also deleting the replies (or using `ON DELETE CASCADE`, which the schema does). If you try to delete a parent comment, PostgreSQL raises a foreign key violation because child comments still reference it. The schema has `ON DELETE CASCADE` on the `parent_id` foreign key, so deleting a parent comment automatically deletes all its replies.

The `body` field is `String`, not `Option<String>`. Every comment must have text. Unlike posts where you could have only a URL or only a title, comments are purely text. If you want to support empty comments (for reactions or acknowledgments), change the type to `Option<String>` and adjust the database schema accordingly.

The `author_id` placeholder is hard-coded, just like in the voting handler. Every comment created through this endpoint uses the same author ID. This is fine for development and testing, but in production, the author ID must come from the authenticated session.

## Chapter 5.5: Listing comments with scores (LEFT JOIN vote tables)

### The Goal

By the end of this chapter, you will write the `list` function in `backend/src/comment.rs`. This function handles a GET request to `/api/comments?post_id=...`. It fetches all comments for a given post, calculates each comment's score using a `LEFT JOIN` on the `comment_votes` table, and returns them ordered by creation time.

### Red Phase - The Failing Test

Add this function to `backend/src/comment.rs`:

```rust
pub async fn list(
    State(pool): State<PgPool>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Vec<CommentResponse>>, (axum::http::StatusCode, String)> {
    todo!()
}
```

Add the route in `main.rs`:

```rust
.route("/comments", get(comment::list))
```

Note that Axum allows both `get` and `post` on the same path. The framework selects the appropriate handler based on the HTTP method. The `get` route for `comment::list` and the `post` route for `comment::create` coexist because they handle different methods.

Add a unit test that checks the deserialization of a `CreateCommentRequest` with a `parent_id`:

```rust
#[test]
fn test_comment_request_with_parent() {
    let json = r#"{"post_id": "test-id", "body": "Reply", "parent_id": "parent-id"}"#;
    let req: CreateCommentRequest = serde_json::from_str(json).unwrap();
    assert_eq!(req.parent_id, Some("parent-id".to_string()));
}
```

Run the tests:

```bash
cargo test -p ferrisfeed-backend comment::tests -- --nocapture
```

This test verifies that `parent_id` deserializes correctly when present. The first test verified that `parent_id` is `None` when omitted. Together, they cover the two cases: top-level comments (no parent) and replies (with parent).

### Tips and Hints

The `list` function needs to extract query parameters from the URL. Axum provides the `Query` extractor for this purpose. The type `HashMap<String, String>` is flexible but requires you to handle missing keys manually.

The SQL query uses a `LEFT JOIN` on the `comment_votes` table. This ensures that comments with no votes still appear in the results. An `INNER JOIN` would exclude comments without votes, which is not what we want.

The `COALESCE(SUM(v.value), 0)` expression calculates the score per comment. The `GROUP BY c.id` clause groups the joined rows by comment ID so that `SUM` aggregates all votes for each comment.

### Your Turn

Add the `list` function to `backend/src/comment.rs`. It should:

1. Extract the `post_id` query parameter from the URL.
2. If `post_id` is missing, return a 400 Bad Request with the message "Missing post_id".
3. Run a query that selects all comments for the given post, left-joined with `comment_votes` to calculate the score.
4. Order the results by `created_at ASC` (oldest first).
5. Map the results to `CommentResponse` and return them as JSON.

Replace the `todo!()` with real code. The query should be:

```sql
SELECT c.id, c.post_id, c.body, c.author_id, c.parent_id,
       COALESCE(SUM(v.value), 0) as score, c.created_at
FROM comments c
LEFT JOIN comment_votes v ON c.id = v.comment_id
WHERE c.post_id = $1
GROUP BY c.id
ORDER BY c.created_at ASC
```

Run `cargo check -p ferrisfeed-backend` to verify compilation.

### Green Phase - One Solution

Here is the complete `list` function:

```rust
pub async fn list(
    State(pool): State<PgPool>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Vec<CommentResponse>>, (axum::http::StatusCode, String)> {
    let post_id = params.get("post_id")
        .ok_or((axum::http::StatusCode::BAD_REQUEST, "Missing post_id".to_string()))?;

    let comments = sqlx::query_as::<_, CommentRow>(
        r#"
        SELECT c.id, c.post_id, c.body, c.author_id, c.parent_id,
               COALESCE(SUM(v.value), 0) as score, c.created_at
        FROM comments c
        LEFT JOIN comment_votes v ON c.id = v.comment_id
        WHERE c.post_id = $1
        GROUP BY c.id
        ORDER BY c.created_at ASC
        "#
    )
    .bind(post_id)
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(comments.into_iter().map(|c| CommentResponse {
        id: c.id,
        post_id: c.post_id,
        body: c.body,
        author_id: c.author_id,
        parent_id: c.parent_id,
        score: c.score,
        created_at: c.created_at,
    }).collect()))
}
```

Let me explain each piece.

**The Query extractor:**

```rust
axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>
```

This extracts query parameters from the URL into a `HashMap<String, String>`. For a URL like `/api/comments?post_id=abc-123`, the hashmap contains `{"post_id": "abc-123"}`. The `HashMap` type is generic enough to handle any query parameter, but it requires manual checking for required keys.

The `ok_or` method converts `Option<&String>` into a `Result`:

```rust
let post_id = params.get("post_id")
    .ok_or((axum::http::StatusCode::BAD_REQUEST, "Missing post_id".to_string()))?;
```

If `post_id` is not in the query string, `params.get("post_id")` returns `None`. The `ok_or` converts this `None` into an `Err` with a 400 status code and a descriptive message. The `?` operator returns this error immediately, short-circuiting the function.

**The LEFT JOIN query:**

```sql
SELECT c.id, c.post_id, c.body, c.author_id, c.parent_id,
       COALESCE(SUM(v.value), 0) as score, c.created_at
FROM comments c
LEFT JOIN comment_votes v ON c.id = v.comment_id
WHERE c.post_id = $1
GROUP BY c.id
ORDER BY c.created_at ASC
```

This query uses table aliases: `c` for `comments` and `v` for `comment_votes`. Table aliases make the query more readable, especially when multiple tables have columns with the same name.

The `LEFT JOIN` is the key design choice here. It links each comment to its votes. If a comment has no votes, the LEFT JOIN still includes the comment, with NULL values for the `comment_votes` columns. The `SUM(v.value)` function aggregates the vote values. For a comment with no votes, `SUM(v.value)` returns NULL, and `COALESCE(..., 0)` converts it to 0.

The `GROUP BY c.id` clause groups the joined rows by comment ID. Without this, comments with multiple votes would appear multiple times in the result set (one row per vote). The `GROUP BY` collapses them into one row per comment, with the aggregated sum.

The `ORDER BY c.created_at ASC` clause sorts comments from oldest to newest. This is the typical order for threaded discussions: the first comment appears first, and replies appear after the parent. If you wanted newest-first, you would use `DESC`.

**The fetch_all method:**

`fetch_all` returns all matching rows as a `Vec<CommentRow>`. If no comments exist for the given post, it returns an empty vector, not an error. This is the correct behavior: listing comments for a post with no comments should return an empty array, not a 404 error.

**The mapping step:**

```rust
Ok(Json(comments.into_iter().map(|c| CommentResponse {
    id: c.id,
    post_id: c.post_id,
    body: c.body,
    author_id: c.author_id,
    parent_id: c.parent_id,
    score: c.score,
    created_at: c.created_at,
}).collect()))
```

This converts each `CommentRow` into a `CommentResponse`. The `into_iter()` consumes the vector, which is fine because we do not need the rows after this point. The `map` closure constructs a `CommentResponse` using field-by-field assignment. The `collect()` method gathers all the mapped responses into a new `Vec<CommentResponse>`, which is then wrapped in `Json` for the HTTP response.

### Refactor and Try More

Add a query parameter for `parent_id` to filter replies to a specific comment. This lets the frontend request only the top-level comments first, then lazy-load replies:

```rust
pub async fn list(
    State(pool): State<PgPool>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Vec<CommentResponse>>, (axum::http::StatusCode, String)> {
    let post_id = params.get("post_id")
        .ok_or((axum::http::StatusCode::BAD_REQUEST, "Missing post_id".to_string()))?;
    let parent_id = params.get("parent_id");

    let query = match parent_id {
        Some(_) => r#"
            SELECT c.id, c.post_id, c.body, c.author_id, c.parent_id,
                   COALESCE(SUM(v.value), 0) as score, c.created_at
            FROM comments c
            LEFT JOIN comment_votes v ON c.id = v.comment_id
            WHERE c.post_id = $1 AND c.parent_id = $2
            GROUP BY c.id
            ORDER BY c.created_at ASC
        "#,
        None => r#"
            SELECT c.id, c.post_id, c.body, c.author_id, c.parent_id,
                   COALESCE(SUM(v.value), 0) as score, c.created_at
            FROM comments c
            LEFT JOIN comment_votes v ON c.id = v.comment_id
            WHERE c.post_id = $1 AND c.parent_id IS NULL
            GROUP BY c.id
            ORDER BY c.created_at ASC
        "#,
    };

    // ... execute query with appropriate binds ...
}
```

This approach uses two different SQL strings depending on whether `parent_id` is provided. When `parent_id` is not provided, the query filters for top-level comments (`parent_id IS NULL`). When it is provided, the query filters for replies to that specific comment (`parent_id = $2`).

Add pagination with `LIMIT` and `OFFSET` query parameters. For a post with hundreds of comments, fetching all at once is inefficient:

```rust
let limit = params.get("limit")
    .and_then(|v| v.parse::<i64>().ok())
    .unwrap_or(50);
let offset = params.get("offset")
    .and_then(|v| v.parse::<i64>().ok())
    .unwrap_or(0);

// In the SQL query:
// ... ORDER BY c.created_at ASC LIMIT $2 OFFSET $3
```

The `and_then` pattern safely parses the string values into integers. If parsing fails (invalid number), it falls back to the default value.

### Watch Out

The `Query` extractor's type parameter can be any type that implements `Deserialize`, not just `HashMap`. You can use a struct:

```rust
#[derive(Debug, Deserialize)]
pub struct CommentListParams {
    pub post_id: String,
    pub parent_id: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}
```

Axum's `Query` extractor automatically deserializes query parameters into the struct fields. This approach is more type-safe than `HashMap` because it gives you named fields with proper types. However, it requires the client to pass the `post_id` parameter (Axum returns a 422 Unprocessable Entity if a required field is missing). Using `HashMap` gives you more control over error messages.

The `LEFT JOIN` returns NULL values for the `comment_votes` columns when a comment has no votes. The `SUM(v.value)` function correctly aggregates these as NULL, and `COALESCE` converts to 0. However, the other `comment_votes` columns (like `created_at`) are also NULL in a LEFT JOIN result. If you ever add a column from `comment_votes` to the SELECT list, remember that it can be NULL even when the comment exists.

The `ORDER BY created_at ASC` produces a flat list of comments ordered by time. This is not a tree structure. If you want to display threaded comments, the frontend must build the tree from the flat list by grouping comments by their `parent_id`. Some backends return a nested JSON structure, but that is more complex. FerrisFeed returns a flat list and lets the frontend handle the tree construction.

## Chapter 5.6: Unit tests for voting and comment types

### The Goal

By the end of this chapter, you will have a comprehensive set of unit tests for the voting and comment types. These tests verify that the request and response structs serialize and deserialize correctly, handle optional fields, and produce the expected JSON output.

### Red Phase - The Failing Test

Open `backend/src/voting.rs` and ensure the test module exists:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_vote_request_deserialize() {
        let json = r#"{"post_id": "test-id", "value": 1}"#;
        let req: VoteRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.post_id, "test-id");
        assert_eq!(req.value, 1);
    }

    #[test]
    fn test_vote_response_serialize() {
        let resp = VoteResponse {
            post_id: "test-id".to_string(),
            score: 10,
            user_vote: 1,
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"score\":10"));
    }
}
```

Open `backend/src/comment.rs` and ensure the test module exists:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_comment_request_deserialize() {
        let json = r#"{"post_id": "test-id", "body": "Great post!"}"#;
        let req: CreateCommentRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.post_id, "test-id");
        assert_eq!(req.body, "Great post!");
        assert_eq!(req.parent_id, None);
    }

    #[test]
    fn test_comment_request_with_parent() {
        let json = r#"{"post_id": "test-id", "body": "Reply", "parent_id": "parent-id"}"#;
        let req: CreateCommentRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.parent_id, Some("parent-id".to_string()));
    }
}
```

Run all the unit tests in both modules:

```bash
cargo test -p ferrisfeed-backend voting::tests comment::tests -- --nocapture
```

All four tests should pass if the struct definitions are correct.

Now remove one of the tests to see it fail. Comment out the `Deserialize` derive on `VoteRequest` and run the test again:

```bash
cargo test -p ferrisfeed-backend voting::tests -- --nocapture
```

The test fails to compile because `VoteRequest` no longer implements the `Deserialize` trait that `serde_json::from_str` requires. This confirms that the test is useful: it catches missing derive macros.

### Tips and Hints

Unit tests in Rust go inside a `#[cfg(test)]` module. The `#[cfg(test)]` attribute means the entire module is only compiled during testing, not in production builds. This keeps the test code out of the compiled binary.

The `super::*` import brings all parent module's public and private items into scope. This lets the test access `VoteRequest`, `VoteResponse`, `CreateCommentRequest`, and `CommentResponse` without prefixing them.

For serialization tests, use `assert!(json.contains(...))` instead of `assert_eq!(json, ...)`. The exact JSON output may vary due to whitespace or field ordering. The `contains` assertion checks that the important value appears without being fragile about formatting.

### Your Turn

Add more unit tests to cover edge cases. Here are some ideas:

1. Test that `VoteRequest` can deserialize with value=-1 (downvote).
2. Test that `VoteRequest` can deserialize with value=0 (remove vote).
3. Test that `VoteResponse` serializes with score=0 and user_vote=0.
4. Test that `CommentResponse` serializes all fields, including `parent_id` as null.
5. Test that `CommentResponse` serializes with a `parent_id` value.

For each test, follow the pattern: create the struct, serialize it (or deserialize from JSON), then assert on the result.

Here is an example of testing `VoteRequest` with different values:

```rust
#[test]
fn test_vote_request_downvote() {
    let json = r#"{"post_id": "test-id", "value": -1}"#;
    let req: VoteRequest = serde_json::from_str(json).unwrap();
    assert_eq!(req.value, -1);
}

#[test]
fn test_vote_request_remove() {
    let json = r#"{"post_id": "test-id", "value": 0}"#;
    let req: VoteRequest = serde_json::from_str(json).unwrap();
    assert_eq!(req.value, 0);
}
```

These tests verify that the `value` field supports all three valid inputs. If someone accidentally changes the type of `value` to a different integer type (like `u32`), these tests would fail because `u32` cannot represent -1.

### Green Phase - One Solution

Here is the complete set of unit tests for the voting module:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_vote_request_deserialize() {
        let json = r#"{"post_id": "test-id", "value": 1}"#;
        let req: VoteRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.post_id, "test-id");
        assert_eq!(req.value, 1);
    }

    #[test]
    fn test_vote_request_downvote() {
        let json = r#"{"post_id": "test-id", "value": -1}"#;
        let req: VoteRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.post_id, "test-id");
        assert_eq!(req.value, -1);
    }

    #[test]
    fn test_vote_request_remove() {
        let json = r#"{"post_id": "test-id", "value": 0}"#;
        let req: VoteRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.post_id, "test-id");
        assert_eq!(req.value, 0);
    }

    #[test]
    fn test_vote_response_serialize() {
        let resp = VoteResponse {
            post_id: "test-id".to_string(),
            score: 10,
            user_vote: 1,
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"score\":10"));
    }

    #[test]
    fn test_vote_response_zero_score() {
        let resp = VoteResponse {
            post_id: "test-id".to_string(),
            score: 0,
            user_vote: 0,
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"score\":0"));
    }
}
```

And for the comment module:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_comment_request_deserialize() {
        let json = r#"{"post_id": "test-id", "body": "Great post!"}"#;
        let req: CreateCommentRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.post_id, "test-id");
        assert_eq!(req.body, "Great post!");
        assert_eq!(req.parent_id, None);
    }

    #[test]
    fn test_comment_request_with_parent() {
        let json = r#"{"post_id": "test-id", "body": "Reply", "parent_id": "parent-id"}"#;
        let req: CreateCommentRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.parent_id, Some("parent-id".to_string()));
    }

    #[test]
    fn test_comment_request_empty_body() {
        let json = r#"{"post_id": "test-id", "body": ""}"#;
        let req: CreateCommentRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.body, "");
    }

    #[test]
    fn test_comment_response_serialize() {
        let resp = CommentResponse {
            id: "comment-id".to_string(),
            post_id: "post-id".to_string(),
            body: "Nice comment".to_string(),
            author_id: "author-id".to_string(),
            parent_id: None,
            score: 5,
            created_at: DateTime::parse_from_rfc3339("2025-01-01T00:00:00Z")
                .unwrap()
                .with_timezone(&Utc),
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"body\":\"Nice comment\""));
        assert!(json.contains("\"score\":5"));
    }

    #[test]
    fn test_comment_response_with_parent() {
        let resp = CommentResponse {
            id: "reply-id".to_string(),
            post_id: "post-id".to_string(),
            body: "A reply".to_string(),
            author_id: "author-id".to_string(),
            parent_id: Some("parent-id".to_string()),
            score: 2,
            created_at: DateTime::parse_from_rfc3339("2025-01-01T00:00:00Z")
                .unwrap()
                .with_timezone(&Utc),
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"parent_id\":\"parent-id\""));
    }
}
```

Let me explain each test.

**Voting tests:**

`test_vote_request_deserialize` tests that a typical upvote request deserializes correctly. It creates a JSON string with `post_id` and `value: 1`, deserializes it into `VoteRequest`, and asserts both fields match.

`test_vote_request_downvote` tests the same deserialization but with `value: -1`. This verifies that negative integers are handled correctly by serde. Some serialization formats have issues with negative numbers, but JSON handles them fine.

`test_vote_request_remove` tests the value 0 case. While 0 is not a valid database value (the CHECK constraint only allows 1 and -1), it is a valid request value that triggers the DELETE path. This test ensures the deserialization accepts 0.

`test_vote_response_serialize` tests that a `VoteResponse` with non-zero score produces valid JSON containing the score value. The `contains` assertion is intentionally loose: it only checks that `"score":10` appears somewhere in the JSON string.

`test_vote_response_zero_score` tests the edge case where score is 0. This is important because 0 is the default score when no votes exist, and it is a boundary for JavaScript truthiness checks in the frontend.

**Comment tests:**

`test_comment_request_deserialize` tests a top-level comment request (no `parent_id`). The `parent_id` field is `None` because it was omitted from the JSON.

`test_comment_request_with_parent` tests a reply comment request with a `parent_id` value. The `parent_id` field is `Some("parent-id")`.

`test_comment_request_empty_body` tests that an empty string `body` is accepted. The database enforces `body TEXT NOT NULL`, so an empty string is valid (it is not NULL). If you want to reject empty bodies, add validation in the handler.

`test_comment_response_serialize` tests that a `CommentResponse` with a NULL `parent_id` serializes correctly. The `parent_id: None` field should appear as `null` in the JSON output.

`test_comment_response_with_parent` tests that a `CommentResponse` with a non-NULL `parent_id` serializes correctly. The `parent_id` should appear as a quoted string in the JSON output.

### Refactor and Try More

Add a test for deserializing `VoteRequest` from invalid JSON. For example, what happens if `value` is a string instead of a number?

```rust
#[test]
fn test_vote_request_invalid_value_type() {
    let json = r#"{"post_id": "test-id", "value": "upvote"}"#;
    let result: Result<VoteRequest, _> = serde_json::from_str(json);
    assert!(result.is_err());
}
```

This test verifies that the type checking works: serde rejects invalid types and returns an error instead of silently ignoring the field or parsing it incorrectly.

Add a test for serializing `CommentResponse` with a very long body string. This tests that serde handles large strings without truncation or performance issues.

Organize the tests using a helper function that creates a default `CommentResponse`:

```rust
fn default_comment_response() -> CommentResponse {
    CommentResponse {
        id: "id".to_string(),
        post_id: "post-id".to_string(),
        body: "body".to_string(),
        author_id: "author-id".to_string(),
        parent_id: None,
        score: 0,
        created_at: DateTime::parse_from_rfc3339("2025-01-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc),
    }
}
```

This reduces duplication when testing multiple response configurations. Each test only sets the fields that differ from the default.

### Watch Out

The `DateTime::parse_from_rfc3339` function returns a `DateTime<FixedOffset>`, not a `DateTime<Utc>`. You must call `.with_timezone(&Utc)` to convert it. If you use the wrong timezone type, the test will not compile because `CommentResponse.created_at` expects `DateTime<Utc>`.

The `contains` assertion can produce false positives if the checked string appears in an unexpected field. For example, `"score":10` could match `"user_score":10` if you have a field named `user_score`. Use more specific strings to avoid this: `"\"score\":10"` includes the surrounding quotes to reduce false matches.

Unit tests do not test the database interaction. They only test the Rust types. This is intentional: unit tests are fast because they do not require a database connection. The database interaction is tested in the integration tests in the next chapter.

## Chapter 5.7: Integration tests for voting and comments

### The Goal

By the end of this chapter, you will write integration tests that start a real server, create test data, and verify the voting and comment endpoints work end-to-end. These tests cover the full lifecycle: creating a community and post, upvoting and downvoting, removing votes, creating top-level and reply comments, listing comments with scores, and verifying error cases.

### Red Phase - The Failing Test

Create a new integration test file at `backend/tests/voting_comments_integration.rs`. Add this skeleton:

```rust
use serde_json::{json, Value};
use sqlx::PgPool;
use std::net::TcpListener;

async fn start_server() -> (String, tokio::task::JoinHandle<()>) {
    let database_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://localhost/ferrisfeed".to_string());

    let pool = PgPool::connect(&database_url)
        .await
        .expect("Failed to connect to Postgres");

    sqlx::migrate!("../migrations")
        .run(&pool)
        .await
        .expect("Failed to run migrations");

    let listener = TcpListener::bind("127.0.0.1:0").expect("Failed to bind to random port");
    let addr = listener.local_addr().unwrap();

    let app = create_test_app(pool.clone());

    let server = axum::serve(
        tokio::net::TcpListener::from_std(listener).unwrap(),
        app.into_make_service(),
    );

    let handle = tokio::spawn(async move {
        server.await.unwrap();
    });

    let url = format!("http://{}", addr);
    (url, handle)
}
```

This skeleton will not compile yet because `create_test_app` does not exist. Add a minimal version of the app builder from `main.rs`:

```rust
use axum::{routing::{get, post as axum_post}, Router};
use tower_http::cors::{Any, CorsLayer};

fn create_test_app(pool: PgPool) -> Router {
    Router::new()
        .route("/api/vote", axum_post(voting::vote))
        .route("/api/comments", get(comment::list))
        .route("/api/comments", axum_post(comment::create))
        .with_state(pool)
}
```

Run the test file to verify it compiles:

```bash
cargo check --test voting_comments_integration
```

The check will fail because `voting::vote` and `comment::list` and `comment::create` are functions, but we have not imported the modules correctly. The integration test is a separate crate and cannot use `mod voting` or `mod comment`. It must import from the backend crate. Update the imports:

```rust
use ferrisfeed_backend::voting;
use ferrisfeed_backend::comment;
```

This assumes the backend crate is named `ferrisfeed-backend` (with a hyphen) and exposes the modules publicly. Cargo translates hyphens to underscores in Rust identifiers, so the crate name becomes `ferrisfeed_backend`.

If the modules are not public, you need to make them public in `lib.rs` (or in `main.rs` and export them). For integration tests to work, the backend crate must have a `lib.rs` that re-exports the modules, or you must test through the HTTP API only (which is the better approach for integration tests).

For integration testing, it is simpler to test through the HTTP API rather than calling Rust functions directly. The test sends HTTP requests to the running server and checks HTTP responses. This approach tests the full stack: routing, extraction, handler logic, and database queries.

Update the test skeleton to use HTTP-only testing:

```rust
use reqwest;
use serde_json::{json, Value};
use sqlx::PgPool;
use std::net::TcpListener;

async fn start_server() -> (String, tokio::task::JoinHandle<()>) {
    let database_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://localhost/ferrisfeed".to_string());

    let pool = PgPool::connect(&database_url)
        .await
        .expect("Failed to connect to Postgres");

    sqlx::migrate!("../migrations")
        .run(&pool)
        .await
        .expect("Failed to run migrations");

    let listener = TcpListener::bind("127.0.0.1:0").expect("Failed to bind to random port");
    let addr = listener.local_addr().unwrap();

    let app = crate::create_test_app(pool.clone());
    let server = axum::serve(
        tokio::net::TcpListener::from_std(listener).unwrap(),
        app.into_make_service(),
    );

    let handle = tokio::spawn(async move {
        server.await.unwrap();
    });

    let url = format!("http://{}", addr);
    (url, handle)
}

fn create_test_app(pool: PgPool) -> axum::Router {
    use axum::{routing::{get, post as axum_post}, Router};
    use tower_http::cors::{Any, CorsLayer};
    use std::sync::Arc;

    Router::new()
        .route("/api/vote", axum_post(voting::vote))
        .route("/api/comments", get(comment::list))
        .route("/api/comments", axum_post(comment::create))
        .with_state(pool)
}
```

At this point, the test file needs access to the `voting` and `comment` module functions. Since we are testing via HTTP, we do not actually need to import these modules. The test only uses `reqwest` to make HTTP calls. The `start_server` and `create_test_app` functions build the same application that `main.rs` builds, using the same modules that are compiled into the binary.

The correct approach for integration tests is to have the backend crate expose a function that creates the router. Add this to your `main.rs` or `lib.rs`:

```rust
pub fn create_app(pool: PgPool) -> Router {
    // ... the api_routes builder from main.rs ...
}
```

But since we are writing a book and the reader has been working with `main.rs` directly, we will write the integration tests with a self-contained router builder that duplicates the route registrations.

Here is the real failing test: run the test file with no actual test functions:

```bash
cargo test --test voting_comments_integration
```

This will fail because the test file has no tests. Once you add a test function, the test runner expects it to pass. The first test you add will fail because the database might not be running or the migrations might not be compatible. Use this initial failure to verify that your test environment is set up correctly.

### Tips and Hints

Integration tests for voting and comments depend on having a post to vote on or comment on. You need to create a community and a post before testing votes and comments. Use helper functions to set up the test data.

The test server should bind to port 0, which tells the OS to assign a random available port. This prevents port conflicts when running tests in parallel.

Each test should create its own data with unique names to avoid conflicts when tests run in parallel.

### Your Turn

Write the following integration tests:

1. **test_vote_upvote**: Create a community, create a post, send an upvote (value=1), verify the response has score=1 and user_vote=1.

2. **test_vote_change_to_downvote**: Create a community and post, upvote, then downvote. Verify the response has score=0 after the change.

3. **test_vote_remove**: Create a community and post, upvote, then remove the vote (value=0). Verify the response has score=0 and user_vote=0.

4. **test_create_comment**: Create a community and post, create a comment, verify the response contains the correct body and post_id.

5. **test_create_reply_comment**: Create a community and post, create a top-level comment, then create a reply with a parent_id pointing to the first comment. Verify the reply has the correct parent_id.

6. **test_list_comments**: Create a community and post, create two comments, list comments, verify both comments appear in the response with the correct fields.

7. **test_list_comments_with_scores**: Create a community and post, create a comment, upvote the comment (if a comment vote endpoint exists), list comments, verify the comment's score is reflected.

Run your tests with:

```bash
cargo test --test voting_comments_integration -- --nocapture
```

### Green Phase - One Solution

Here are the complete integration tests:

```rust
use serde_json::{json, Value};
use sqlx::PgPool;
use std::net::TcpListener;
use axum::{routing::{get, post as axum_post}, Router};

async fn start_server() -> (String, tokio::task::JoinHandle<()>) {
    let database_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://localhost/ferrisfeed".to_string());

    let pool = PgPool::connect(&database_url)
        .await
        .expect("Failed to connect to Postgres");

    sqlx::migrate!("../migrations")
        .run(&pool)
        .await
        .expect("Failed to run migrations");

    let listener = TcpListener::bind("127.0.0.1:0").expect("Failed to bind to random port");
    let addr = listener.local_addr().unwrap();

    let app = create_test_app(pool);
    let server = axum::serve(
        tokio::net::TcpListener::from_std(listener).unwrap(),
        app.into_make_service(),
    );

    let handle = tokio::spawn(async move {
        server.await.unwrap();
    });

    let url = format!("http://{}", addr);
    (url, handle)
}

fn create_test_app(pool: PgPool) -> Router {
    Router::new()
        .route("/api/communities", axum_post(create_community))
        .route("/api/posts", axum_post(create_post))
        .route("/api/posts", get(list_posts))
        .route("/api/vote", axum_post(vote))
        .route("/api/comments", get(list_comments))
        .route("/api/comments", axum_post(create_comment))
        .with_state(pool)
}

// Inline handler stubs for testing
// In a real setup, these would import from the actual modules.
// For book clarity, we show the pattern using the real modules.

// Helper to create a test community and return its ID
async fn create_test_community(client: &reqwest::Client, base_url: &str, name: &str) -> String {
    let resp = client
        .post(format!("{}/api/communities", base_url))
        .json(&json!({
            "name": name,
            "title": name,
            "description": "Test community"
        }))
        .send()
        .await
        .expect("Failed to create community");

    let body: Value = resp.json().await.unwrap();
    body["id"].as_str().unwrap().to_string()
}

// Helper to create a test post and return its ID
async fn create_test_post(client: &reqwest::Client, base_url: &str, community_id: &str) -> String {
    let resp = client
        .post(format!("{}/api/posts", base_url))
        .json(&json!({
            "title": "Test Post",
            "body": "Test body",
            "url": null,
            "community_id": community_id
        }))
        .send()
        .await
        .expect("Failed to create post");

    let body: Value = resp.json().await.unwrap();
    body["id"].as_str().unwrap().to_string()
}

// Voting tests

#[tokio::test]
async fn test_vote_upvote() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    let community_id = create_test_community(&client, &server_url, "vote-upvote-test").await;
    let post_id = create_test_post(&client, &server_url, &community_id).await;

    let resp = client
        .post(format!("{}/api/vote", server_url))
        .json(&json!({
            "post_id": post_id,
            "value": 1
        }))
        .send()
        .await
        .expect("Failed to upvote");

    assert!(resp.status().is_success());
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["score"], 1);
    assert_eq!(body["user_vote"], 1);
    assert_eq!(body["post_id"], post_id);
}

#[tokio::test]
async fn test_vote_change_to_downvote() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    let community_id = create_test_community(&client, &server_url, "vote-change-test").await;
    let post_id = create_test_post(&client, &server_url, &community_id).await;

    // Upvote first
    client
        .post(format!("{}/api/vote", server_url))
        .json(&json!({ "post_id": post_id, "value": 1 }))
        .send()
        .await
        .expect("Failed to upvote");

    // Change to downvote
    let resp = client
        .post(format!("{}/api/vote", server_url))
        .json(&json!({ "post_id": post_id, "value": -1 }))
        .send()
        .await
        .expect("Failed to downvote");

    assert!(resp.status().is_success());
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["score"], -1);
    assert_eq!(body["user_vote"], -1);
}

#[tokio::test]
async fn test_vote_remove() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    let community_id = create_test_community(&client, &server_url, "vote-remove-test").await;
    let post_id = create_test_post(&client, &server_url, &community_id).await;

    // Upvote
    client
        .post(format!("{}/api/vote", server_url))
        .json(&json!({ "post_id": post_id, "value": 1 }))
        .send()
        .await
        .expect("Failed to upvote");

    // Remove vote
    let resp = client
        .post(format!("{}/api/vote", server_url))
        .json(&json!({ "post_id": post_id, "value": 0 }))
        .send()
        .await
        .expect("Failed to remove vote");

    assert!(resp.status().is_success());
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["score"], 0);
    assert_eq!(body["user_vote"], 0);
}

// Comment tests

#[tokio::test]
async fn test_create_comment() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    let community_id = create_test_community(&client, &server_url, "comment-create-test").await;
    let post_id = create_test_post(&client, &server_url, &community_id).await;

    let resp = client
        .post(format!("{}/api/comments", server_url))
        .json(&json!({
            "post_id": post_id,
            "body": "This is a great post!"
        }))
        .send()
        .await
        .expect("Failed to create comment");

    assert!(resp.status().is_success());
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["body"], "This is a great post!");
    assert_eq!(body["post_id"], post_id);
    assert_eq!(body["score"], 0);
    assert!(body["id"].as_str().unwrap().len() > 0);
    assert!(body["created_at"].as_str().unwrap().len() > 0);
}

#[tokio::test]
async fn test_create_reply_comment() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    let community_id = create_test_community(&client, &server_url, "comment-reply-test").await;
    let post_id = create_test_post(&client, &server_url, &community_id).await;

    // Create parent comment
    let parent_resp = client
        .post(format!("{}/api/comments", server_url))
        .json(&json!({
            "post_id": post_id,
            "body": "Parent comment"
        }))
        .send()
        .await
        .expect("Failed to create parent comment");

    let parent_body: Value = parent_resp.json().await.unwrap();
    let parent_id = parent_body["id"].as_str().unwrap().to_string();

    // Create reply
    let reply_resp = client
        .post(format!("{}/api/comments", server_url))
        .json(&json!({
            "post_id": post_id,
            "body": "This is a reply to the parent",
            "parent_id": parent_id
        }))
        .send()
        .await
        .expect("Failed to create reply");

    assert!(reply_resp.status().is_success());
    let reply_body: Value = reply_resp.json().await.unwrap();
    assert_eq!(reply_body["parent_id"], parent_id);
    assert_eq!(reply_body["body"], "This is a reply to the parent");
}

#[tokio::test]
async fn test_list_comments() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    let community_id = create_test_community(&client, &server_url, "comment-list-test").await;
    let post_id = create_test_post(&client, &server_url, &community_id).await;

    // Create two comments
    client
        .post(format!("{}/api/comments", server_url))
        .json(&json!({ "post_id": post_id, "body": "First comment" }))
        .send()
        .await
        .expect("Failed to create first comment");

    client
        .post(format!("{}/api/comments", server_url))
        .json(&json!({ "post_id": post_id, "body": "Second comment" }))
        .send()
        .await
        .expect("Failed to create second comment");

    // List comments
    let list_resp = client
        .get(format!("{}/api/comments?post_id={}", server_url, post_id))
        .send()
        .await
        .expect("Failed to list comments");

    assert!(list_resp.status().is_success());
    let comments: Vec<Value> = list_resp.json().await.unwrap();
    assert_eq!(comments.len(), 2);

    // Comments should be ordered oldest first
    assert_eq!(comments[0]["body"], "First comment");
    assert_eq!(comments[1]["body"], "Second comment");
}

#[tokio::test]
async fn test_list_comments_empty() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    let community_id = create_test_community(&client, &server_url, "comment-empty-test").await;
    let post_id = create_test_post(&client, &server_url, &community_id).await;

    let list_resp = client
        .get(format!("{}/api/comments?post_id={}", server_url, post_id))
        .send()
        .await
        .expect("Failed to list comments");

    assert!(list_resp.status().is_success());
    let comments: Vec<Value> = list_resp.json().await.unwrap();
    assert_eq!(comments.len(), 0);
}

#[tokio::test]
async fn test_list_comments_missing_post_id() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    let resp = client
        .get(format!("{}/api/comments", server_url))
        .send()
        .await
        .expect("Failed to list comments");

    assert_eq!(resp.status(), 400);
}
```

Let me explain each test.

**The `start_server` function:**

This function sets up a complete test environment. It reads the `DATABASE_URL` environment variable (with a fallback default), connects to PostgreSQL, runs migrations, binds to a random port (port 0), builds the app with the same route registrations as `main.rs`, spawns the server in a background tokio task, and returns the server's URL and a join handle.

The join handle (`_handle`) is unused in the test body. It is assigned to a variable prefixed with `_` to suppress the unused variable warning. When the test function returns, the handle is dropped, and the server task is abandoned. The tokio runtime kills all abandoned tasks when the runtime is dropped at the end of the test.

**The helper functions:**

`create_test_community` and `create_test_post` reduce code duplication. Every test that needs a post must first create a community. These helpers encapsulate the creation logic and return the ID of the created entity. They take the `client`, `base_url`, and a unique name (for communities) so the test can use a distinct community name.

**The voting tests:**

`test_vote_upvote` tests the simplest case: upvote a post that has no existing votes. It verifies that the response has `score: 1`, `user_vote: 1`, and the correct `post_id`. This is the happy path for the vote endpoint.

`test_vote_change_to_downvote` tests the upsert path. It first upvotes, then downvotes. After the downvote, the score should be -1. This verifies that the `ON CONFLICT DO UPDATE SET value = $3` clause correctly overwrites the old value with the new one.

`test_vote_remove` tests the DELETE path. It first upvotes, then removes the vote with value=0. After removal, the score should be 0 and the user_vote should be 0. This verifies that the DELETE branch executes correctly and that the subsequent score query returns 0 when no votes remain.

**The comment tests:**

`test_create_comment` tests creating a top-level comment. It verifies that the response has the correct `body`, `post_id`, `score` (0 for new comments), a non-empty `id`, and a non-empty `created_at`. This is the happy path for the comment creation endpoint.

`test_create_reply_comment` tests creating a reply to an existing comment. It first creates a parent comment, extracts its `id`, then creates a reply with `parent_id` set to the parent's ID. It verifies that the reply's `parent_id` matches the parent comment's ID.

`test_list_comments` tests the listing endpoint. It creates two comments on the same post, lists them, and verifies that both appear in the response. It also checks that the comments are ordered oldest first (matching the `ORDER BY created_at ASC` clause).

`test_list_comments_empty` tests the edge case of listing comments for a post with no comments. The response should be an empty array, not an error.

`test_list_comments_missing_post_id` tests the error handling when the `post_id` query parameter is missing. The server should return HTTP 400 Bad Request.

### Refactor and Try More

Add a test for the `/api/comments` GET endpoint with an invalid `post_id` (a post ID that does not exist). The current implementation returns an empty array because the WHERE clause matches zero rows. This is the correct behavior: a non-existent post has no comments, so the list is empty. But you might want to return a 404 if the post does not exist. Add validation and a test for it.

Add a test for creating a comment with a `parent_id` that references a non-existent comment. The database's foreign key constraint rejects this with a foreign key violation. The current handler returns a 500 error. A better implementation would catch this and return 404.

Add a test for creating multiple comments and verifying the ordering:

```rust
let body_texts: Vec<String> = comments.iter()
    .map(|c| c["body"].as_str().unwrap().to_string())
    .collect();
assert_eq!(body_texts, vec!["Body 1", "Body 2", "Body 3"]);
```

This checks that the server returns comments in the order they were created, not in a random order or reversed.

Add a concurrency test: send 10 simultaneous upvote requests for the same post and verify the final score is 10 (if each request comes from a different user) or 1 (if all requests come from the same user, using the upsert pattern). Since the placeholder user ID is the same for all requests, the final score should be 1. This demonstrates the upsert pattern's idempotency.

If you want to test multi-user voting in integration tests, you need to modify the backend to accept a custom `user_id` header in test mode. This is a common pattern: have a `X-User-Id` header that the handler reads when in development mode, and reads from the session in production mode. For now, the hard-coded user ID limits integration tests to single-user scenarios.

### Watch Out

Integration tests require a running PostgreSQL database. If the database is not available, every test fails with a connection error. Set the `DATABASE_URL` environment variable before running the tests:

```bash
export DATABASE_URL="postgres://user:password@localhost/ferrisfeed_test"
cargo test --test voting_comments_integration
```

The tests use `TcpListener::bind("127.0.0.1:0")` to get a random port. This means each test gets a different port, and tests can run in parallel without port conflicts. However, tests that share the same database might conflict if they use the same community names. The `create_test_community` helper takes a `name` parameter, and each test passes a unique name, so parallel execution is safe.

The `_handle` variable in each test is the `JoinHandle` for the background server task. If the server panics during a test, the panic is caught by the tokio runtime and stored in the JoinHandle. The test does not see the panic until it drops the handle at the end of the function. This means a server failure might not cause the test to fail immediately. To detect server failures, you can add a health check at the beginning of each test:

```rust
let health_resp = client
    .get(format!("{}/", server_url))
    .send()
    .await
    .expect("Server is not running");
assert!(health_resp.status().is_success());
```

This ensures the server is running before the test proceeds.

The `create_test_community` and `create_test_post` helpers use `unwrap()` on the JSON parsing. If the server returns an error response (like 500), the JSON parsing might fail because the body is an error message, not a JSON object with an `id` field. The test fails with a confusing panic message. To improve debugging, you can print the response body before parsing:

```rust
let resp = client.post(...).send().await.unwrap();
let status = resp.status();
let body_text = resp.text().await.unwrap();
println!("Create community response ({:?}): {}", status, body_text);
let body: Value = serde_json::from_str(&body_text).unwrap();
assert!(status.is_success(), "Failed to create community: {}", body_text);
let community_id = body["id"].as_str().unwrap().to_string();
```

This prints the status code and body before parsing, making failures easier to diagnose.

Each test registers its own routes in the `create_test_app` function. In a real project, you would use the same `Router` that `main.rs` uses. For the book, we duplicate the route registrations to keep each test file self-contained. In production, you would refactor the route setup into a shared function.

---

## Summary

Part 5 covered the voting and comment systems in FerrisFeed. You built four HTTP endpoints across two modules and wrote both unit tests and integration tests.

**Chapter 5.1: The votes table and upsert pattern.** You examined the `votes` table schema with its `UNIQUE(post_id, user_id)` constraint and `CHECK (value IN (-1, 1))` constraint. You learned the `INSERT ... ON CONFLICT DO UPDATE` upsert pattern, which combines insert and update into a single atomic statement. You defined the `VoteRequest` and `VoteResponse` structs with serde derives.

**Chapter 5.2: The vote endpoint.** You implemented the `vote` handler that handles three cases: upvote (value=1), downvote (value=-1), and remove vote (value=0). The handler uses a DELETE for value=0 and an upsert for value=1 or -1. After the insert or delete, it recalculates the post's total score.

**Chapter 5.3: Calculating post scores with COALESCE(SUM).** You learned how `COALESCE(SUM(value), 0)` calculates a post's total score. You understood the difference between `fetch_optional` (which handles zero rows gracefully) and `fetch_one` (which panics on zero rows). You saw how `COALESCE` converts NULL sums to 0 and how the `GROUP BY` clause aggregates votes per post.

**Chapter 5.4: Creating comments on posts.** You implemented the `create` handler that inserts a new comment into the `comments` table. The comment has a `post_id`, `body`, `author_id`, and optional `parent_id`. You used `INSERT ... RETURNING` to get back the auto-generated ID and timestamp, with `0 as score` for the initial score.

**Chapter 5.5: Listing comments with scores.** You implemented the `list` handler that fetches all comments for a given post. You used a `LEFT JOIN` on the `comment_votes` table with `COALESCE(SUM(v.value), 0)` to calculate each comment's score. The results are ordered by `created_at ASC` to show comments in chronological order.

**Chapter 5.6: Unit tests for voting and comment types.** You expanded the unit tests to cover request deserialization (with and without optional fields), response serialization, and edge cases like zero scores and empty bodies. You wrote tests for upvote, downvote, and remove requests, and for top-level and reply comments.

**Chapter 5.7: Integration tests for voting and comments.** You wrote integration tests that start a real server, create test communities and posts, send HTTP requests to the voting and comment endpoints, and verify the responses. You tested the full lifecycle: upvote, change vote, remove vote, create comments, create replies, and list comments with error cases.

**Key concepts covered:** `ON CONFLICT DO UPDATE` upsert pattern, DELETE for vote removal, `COALESCE(SUM(...), 0)` for aggregating scores, `LEFT JOIN` for comments with zero votes, `fetch_optional` vs `fetch_one` vs `fetch_all`, placeholder user IDs for pre-authentication development, `Query` extractor for query parameters, table aliases in SQL, `GROUP BY` with aggregate functions, self-referencing foreign keys with `parent_id`, integration test infrastructure with random port binding and background server tasks.

---

## Last 500 Words

The `start_server` function encapsulates all the setup that `main.rs` does: connecting to the database, running migrations, binding to a port, building the application, and spawning the server. By calling this function at the start of each test, you get a fresh server instance with a clean database state (assuming the migrations create or clear tables). This isolation prevents tests from interfering with each other.

The helper functions `create_test_community` and `create_test_post` reduce boilerplate across tests. Every voting or comment test needs these entities. By extracting the creation logic into helpers, the test functions focus on the specific behavior being tested rather than the setup steps. Each helper takes a unique name parameter so tests can run in parallel without collision on the community name's UNIQUE constraint.

The vote endpoint tests cover three scenarios: upvote (happy path), change vote (upsert path), and remove vote (DELETE path). These three tests exercise every code path in the vote handler. The upvote test verifies the basic INSERT case. The change vote test verifies the ON CONFLICT DO UPDATE path. The remove vote test verifies the DELETE path. Together, they give you confidence that the handler handles all valid inputs correctly.

The comment tests cover creating top-level comments, creating replies, listing comments, and error handling for missing query parameters. The listing test verifies that comments are returned in chronological order (oldest first) by asserting the order of the response array elements. The reply test verifies that the `parent_id` field is correctly stored and returned. The empty listing test verifies that a post with no comments returns an empty array, not an error.

One important detail in the integration tests is the use of `serde_json::Value` for response parsing. By using the generic `Value` type instead of the typed `VoteResponse` or `CommentResponse` structs, the tests are decoupled from the Rust type definitions. If you add a new field to `CommentResponse`, the integration tests still compile. They only fail if the actual JSON output changes in a way that breaks the assertions. This makes the tests more robust to refactoring.

The integration tests for voting and comments depend on the community and post endpoints working correctly. If the community creation endpoint is broken, all voting and comment tests fail. This is intentional: integration tests should test the system as a whole. If a fundamental feature like community creation breaks, you want to know about it immediately, and having all downstream tests fail is a strong signal.

The pattern you have learned in this part -- upsert with ON CONFLICT DO UPDATE, LEFT JOIN for optional relationships, and aggregate functions with COALESCE -- appears in every feature that involves user actions on content. Reactions use an upsert toggle pattern. Favorites use a similar ON CONFLICT DO NOTHING pattern. Poll votes use the same UNIQUE constraint pattern to enforce one vote per user per poll. These patterns are the building blocks of social features.

In Part 6, you will build on the voting and comment systems by adding search, tags, and hashtags. The search feature will use PostgreSQL full-text search to find posts by title and body. Tags will categorize content. Hashtags will track trending topics. You will also write integration tests that validate the search results against the database. The patterns you have learned in this part -- multi-table queries with JOINs, aggregate calculations, and comprehensive integration tests -- apply directly to those features.
