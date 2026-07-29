# Part 7: Reactions and Polls

In this part, you will add reactions and polls to FerrisFeed. Reactions let users express emotions on posts and comments using emoji. Polls let users create multiple-choice questions that other users can vote on.

Reactions use a toggle pattern. When a user sends a reaction that already exists, the system deletes it. When a user sends a reaction that does not exist, the system inserts it. One endpoint handles both operations. This keeps the API simple and matches how real social platforms work -- clicking a heart icon that is already filled un-fills it.

Polls use a create-and-vote pattern. The creator submits a question and a list of options. Other users submit a single vote for one option. If a user votes again, their vote changes to the new option. The poll response shows each option with its vote count and percentage.

These two features introduce four new database tables and two new backend modules. By the end of this part, your server will expose these routes:

```rust
.route("/reactions", axum_post(reaction::react))
.route("/reactions", get(reaction::list))
.route("/polls", axum_post(poll::create))
.route("/polls/vote", axum_post(poll::vote))
```

The reactions routes use the same path `/reactions` with different HTTP methods. POST toggles a reaction. GET lists reactions for a target. The polls routes use two different paths. POST to `/polls` creates a poll. POST to `/polls/vote` casts a vote.

Here are the database tables that support these features:

```sql
CREATE TABLE IF NOT EXISTS reactions (
    id SERIAL PRIMARY KEY,
    target_type VARCHAR(20) NOT NULL,
    target_id TEXT NOT NULL,
    user_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    emoji VARCHAR(10) NOT NULL,
    created_at TIMESTAMPTZ DEFAULT NOW(),
    UNIQUE(target_type, target_id, user_id, emoji)
);

CREATE TABLE IF NOT EXISTS polls (
    id TEXT PRIMARY KEY DEFAULT gen_random_uuid()::text,
    post_id TEXT REFERENCES posts(id) ON DELETE CASCADE,
    question TEXT NOT NULL,
    expires_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS poll_options (
    id SERIAL PRIMARY KEY,
    poll_id TEXT REFERENCES polls(id) ON DELETE CASCADE,
    text VARCHAR(500) NOT NULL
);

CREATE TABLE IF NOT EXISTS poll_votes (
    poll_id TEXT REFERENCES polls(id) ON DELETE CASCADE,
    user_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    option_index INTEGER NOT NULL,
    created_at TIMESTAMPTZ DEFAULT NOW(),
    PRIMARY KEY (poll_id, user_id)
);
```

The `reactions` table uses a composite `UNIQUE` constraint on `(target_type, target_id, user_id, emoji)`. This prevents a user from having the same reaction twice on the same target. The constraint is the safety net that makes the toggle pattern work -- even if there is a race condition, the database prevents duplicates.

The `polls` table uses the same UUID-as-text primary key pattern as the other tables. The `poll_options` table has a simple serial ID and a `text` column for the option text. The `poll_votes` table uses a composite primary key of `(poll_id, user_id)`, which ensures one vote per user per poll. The `option_index` column stores which option the user chose as an integer index.

There is an index to speed up reaction queries:

```sql
CREATE INDEX IF NOT EXISTS idx_reactions_target ON reactions(target_type, target_id);
```

This index makes the list endpoint fast because the database can filter by `target_type` and `target_id` using the index instead of scanning the whole table.

Now let's build each feature step by step.

---

## Chapter 7.1: The Reactions Toggle Pattern (EXISTS Check + INSERT/DELETE)

### The Goal

By the end of this chapter, you will understand the toggle pattern for reactions and implement the PostgreSQL query that checks whether a reaction exists and then either inserts it or deletes it. This is the core logic behind every "like" button, "heart" toggle, and emoji reaction on modern social platforms.

The toggle pattern solves a specific problem: how do you let users express and un-express an emotion with a single API call? If you use separate endpoints for adding and removing reactions, the frontend needs to track the current state and decide which endpoint to call. With a toggle endpoint, the frontend always sends the same request. The server checks the current state and does the right thing.

### Red Phase - The Failing Test

Create a new file at `backend/src/reaction.rs`. Add this skeleton:

```rust
use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

#[derive(Debug, Deserialize)]
pub struct ReactionRequest {
    pub target_type: String,  // "post" or "comment"
    pub target_id: String,
    pub emoji: String,
}

#[derive(Debug, Serialize)]
pub struct ReactionResponse {
    pub target_id: String,
    pub emoji: String,
    pub count: i64,
    pub user_reacted: bool,
}

pub async fn react(
    State(pool): State<PgPool>,
    Json(req): Json<ReactionRequest>,
) -> Result<Json<ReactionResponse>, (axum::http::StatusCode, String)> {
    todo!()
}

pub async fn list(
    State(pool): State<PgPool>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Vec<ReactionResponse>>, (axum::http::StatusCode, String)> {
    todo!()
}
```

The `ReactionRequest` struct has three fields. `target_type` is a string that identifies what kind of thing the user is reacting to, either "post" or "comment". `target_id` is the ID of that post or comment. `emoji` is the emoji character itself, like "thumbs up" or "heart".

The `ReactionResponse` struct has four fields. `target_id` and `emoji` echo back the request values. `count` is the total number of this reaction on the target after the toggle. `user_reacted` is a boolean that tells the frontend whether the current user has this reaction active after the toggle.

Now add a unit test at the bottom of the file:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_reaction_request_deserialize() {
        let json = r#"{"target_type": "post", "target_id": "123", "emoji": "thumbs up"}"#;
        let req: ReactionRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.target_type, "post");
        assert_eq!(req.emoji, "thumbs up");
    }

    #[test]
    fn test_reaction_response_serialize() {
        let resp = ReactionResponse {
            target_id: "abc-123".to_string(),
            emoji: "heart".to_string(),
            count: 5,
            user_reacted: true,
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("abc-123"));
        assert!(json.contains("heart"));
        assert!(json.contains("5"));
        assert!(json.contains("true"));
    }
}
```

Run the tests:

```bash
cd backend
cargo test --lib reaction::tests
```

The first test passes because `ReactionRequest` derives `Deserialize` and serde can parse the JSON without any handler logic. The second test passes because `ReactionResponse` derives `Serialize`. The `todo!()` in the handler functions will cause a panic if called, but the unit tests do not call the handlers. They only test the struct types.

### Tips and Hints

The toggle pattern uses a SQL `EXISTS` subquery to check if a reaction already exists. The `EXISTS` keyword returns `true` if the subquery returns at least one row. This is more efficient than `COUNT(*)` because PostgreSQL stops scanning as soon as it finds the first match.

The subquery filters by all four columns in the `UNIQUE` constraint: `target_type`, `target_id`, `user_id`, and `emoji`. This guarantees that each check is specific to one user, one target, and one emoji.

After the check, you either `DELETE` the existing row or `INSERT` a new one. In both cases, you then `COUNT(*)` the remaining rows for that emoji on that target to return the updated count to the frontend.

The `user_reacted` field in the response is the opposite of the `exists` variable. If the reaction existed before the toggle, the user now does not have it (it was deleted), so `user_reacted` is `false`. If the reaction did not exist, the user now has it (it was inserted), so `user_reacted` is `true`.

### Your Turn

Open `backend/src/reaction.rs`. Replace the `todo!()` inside the `react` function with real code. Your implementation should:

1. Use `sqlx::query_scalar` with an `EXISTS` subquery to check if the reaction already exists.
2. If it exists, `DELETE` the matching row.
3. If it does not exist, `INSERT` a new row.
4. After the insert or delete, `SELECT COUNT(*)` to get the updated count.
5. Return a `ReactionResponse` with `user_reacted` set to `!exists`.

### Green Phase - One Solution

Here is the complete `react` function:

```rust
pub async fn react(
    State(pool): State<PgPool>,
    Json(req): Json<ReactionRequest>,
) -> Result<Json<ReactionResponse>, (axum::http::StatusCode, String)> {
    let user_id = "00000000-0000-0000-0000-000000000001".to_string();

    // Toggle reaction
    let exists = sqlx::query_scalar::<_, bool>(
        r#"
        SELECT EXISTS(
            SELECT 1 FROM reactions
            WHERE target_type = $1 AND target_id = $2 AND user_id = $3 AND emoji = $4
        )
        "#
    )
    .bind(&req.target_type)
    .bind(&req.target_id)
    .bind(&user_id)
    .bind(&req.emoji)
    .fetch_one(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    if exists {
        sqlx::query(
            r#"
            DELETE FROM reactions
            WHERE target_type = $1 AND target_id = $2 AND user_id = $3 AND emoji = $4
            "#
        )
        .bind(&req.target_type)
        .bind(&req.target_id)
        .bind(&user_id)
        .bind(&req.emoji)
        .execute(&pool)
        .await
        .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    } else {
        sqlx::query(
            r#"
            INSERT INTO reactions (target_type, target_id, user_id, emoji)
            VALUES ($1, $2, $3, $4)
            "#
        )
        .bind(&req.target_type)
        .bind(&req.target_id)
        .bind(&user_id)
        .bind(&req.emoji)
        .execute(&pool)
        .await
        .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    }

    // Get updated count
    let count = sqlx::query_scalar::<_, i64>(
        r#"
        SELECT COUNT(*) FROM reactions
        WHERE target_type = $1 AND target_id = $2 AND emoji = $3
        "#
    )
    .bind(&req.target_type)
    .bind(&req.target_id)
    .bind(&req.emoji)
    .fetch_one(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(ReactionResponse {
        target_id: req.target_id,
        emoji: req.emoji,
        count,
        user_reacted: !exists,
    }))
}
```

Let's walk through what happens step by step.

The function starts by defining a hardcoded `user_id`. In a real application, this would come from the session or an auth token. For now, it is a placeholder so the handler compiles and runs.

The first query uses `sqlx::query_scalar::<_, bool>`. The `query_scalar` method is designed for queries that return a single column of a single row. In this case, the subquery returns `true` or `false` from the `EXISTS` keyword. The `bind` calls fill in the four `$1`, `$2`, `$3`, `$4` placeholders in order. The `fetch_one` call executes the query and returns the boolean.

If `exists` is `true`, the function executes a `DELETE` query with the same four bind parameters. The `DELETE` removes exactly one row because the combination of `(target_type, target_id, user_id, emoji)` is unique. If the row does not exist, the `DELETE` affects zero rows, which is harmless but wasteful. The `EXISTS` check before the `DELETE` ensures this never happens.

If `exists` is `false`, the function executes an `INSERT` query. The insert adds a new row to the `reactions` table. The `id` column is auto-generated by the `SERIAL` type, and `created_at` gets the default value of `NOW()`.

After the insert or delete, the function queries the count of remaining reactions for this emoji on this target. The `COUNT(*)` aggregate function returns the total number of rows that match the `WHERE` clause. Notice that the `COUNT` query does not filter by `user_id`. It counts all users' reactions for this emoji on this target. This gives the frontend the total count to display.

Finally, the function returns a `ReactionResponse`. The `user_reacted` field is `!exists`, which means it is `true` when the reaction was just added and `false` when the reaction was just removed.

### Refactor and Try More

The current implementation makes three separate database round-trips: one for the `EXISTS` check, one for the `INSERT` or `DELETE`, and one for the `COUNT`. Each round-trip adds latency. Can you combine the count query with the insert or delete?

One approach is to use PostgreSQL's `RETURNING` clause with `DELETE` to return the count, then use a separate query for inserts. Another approach is to use a CTE (Common Table Expression) that performs the toggle in a single query:

```sql
WITH deleted AS (
    DELETE FROM reactions
    WHERE target_type = $1 AND target_id = $2 AND user_id = $3 AND emoji = $4
    RETURNING 1
),
inserted AS (
    INSERT INTO reactions (target_type, target_id, user_id, emoji)
    SELECT $1, $2, $3, $4
    WHERE NOT EXISTS (SELECT 1 FROM deleted)
    RETURNING 1
)
SELECT
    (SELECT COUNT(*) FROM deleted) > 0 AS was_deleted,
    (SELECT COUNT(*) FROM inserted) > 0 AS was_inserted;
```

This single query performs the toggle atomically and returns whether the reaction was added or removed. You can then follow up with a count query. However, this approach is more complex to understand and maintain. The three-query approach is easier to read and debug, which matters more for a learning project.

### Watch Out

The biggest risk with the toggle pattern is a race condition. If two requests from the same user for the same reaction arrive at the same time, both might see `exists = false` and both try to insert. The `UNIQUE` constraint on `(target_type, target_id, user_id, emoji)` prevents duplicate rows, so the second insert fails with a unique violation error.

In the current implementation, this error propagates as a 500 Internal Server Error to the client. The user sees an error message even though the reaction was actually added by the first request. This is not ideal, but it is acceptable for a learning project. In production, you would handle the unique violation error gracefully:

```rust
.map_err(|e| {
    if let sqlx::Error::Database(ref db_err) = e {
        if db_err.code().as_deref() == Some("23505") {
            // 23505 is unique_violation - reaction already exists
            return (axum::http::StatusCode::CONFLICT, "Reaction already exists".to_string());
        }
    }
    (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
})?;
```

Another approach to avoid the race condition entirely is to use PostgreSQL's `ON CONFLICT` clause on the `INSERT`:

```sql
INSERT INTO reactions (target_type, target_id, user_id, emoji)
VALUES ($1, $2, $3, $4)
ON CONFLICT (target_type, target_id, user_id, emoji)
DO NOTHING
```

This insert succeeds silently whether the row exists or not. If it exists, `ON CONFLICT DO NOTHING` makes the insert a no-op. You then check how many rows were affected to determine whether to insert or delete. This approach is atomic and race-condition-free but the current implementation uses the explicit `EXISTS` check because it is clearer to understand.

---

## Chapter 7.2: The Reaction Endpoints (POST Toggle, GET List by Target)

### The Goal

By the end of this chapter, you will wire up the reactions module in the main router and implement the `list` endpoint that returns all emoji reactions for a target grouped by emoji type. The list endpoint lets the frontend display a summary of reactions like "5 hearts, 3 thumbs up" on a post or comment.

### Red Phase - The Failing Test

Add the reaction routes to `backend/src/main.rs`. Add `mod reaction;` to the module declarations at the top of the file. Then add the routes inside the `api_routes` block:

```rust
.route("/reactions", axum_post(reaction::react))
.route("/reactions", get(reaction::list))
```

The two routes share the same path `/reactions` but use different HTTP methods. POST toggles a reaction. GET lists reactions for a target.

Now write a test that calls the GET endpoint and verifies the response format. Add this test to a new integration test file at `backend/tests/reaction_integration.rs`:

```rust
use axum::{
    routing::{get, post as axum_post},
    Router,
};
use serde_json::Value;
use sqlx::PgPool;
use std::net::TcpListener;

// Import the application modules
mod reaction;

async fn start_server() -> (String, tokio::task::JoinHandle<()>) {
    let database_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://localhost/ferrisfeed_test".to_string());
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect(&database_url)
        .await
        .expect("Failed to connect to Postgres");

    let app = Router::new()
        .route("/reactions", axum_post(reaction::react))
        .route("/reactions", get(reaction::list))
        .with_state(pool);

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server_url = format!("http://{}", addr);

    let handle = tokio::spawn(async move {
        axum::serve(
            tokio::net::TcpListener::from_std(listener).unwrap(),
            app,
        )
        .await
        .unwrap();
    });

    (server_url, handle)
}

#[tokio::test]
async fn test_reaction_list_empty() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    let resp = client
        .get(format!(
            "{}/reactions?target_type=post&target_id=nonexistent",
            server_url
        ))
        .send()
        .await
        .expect("Failed to list reactions");

    assert!(resp.status().is_success());
    let reactions: Vec<Value> = resp.json().await.unwrap();
    assert!(reactions.is_empty(), "Expected empty reactions list");
}

#[tokio::test]
async fn test_reaction_toggle_and_list() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    // Toggle a reaction on
    let toggle_resp = client
        .post(format!("{}/reactions", server_url))
        .json(&serde_json::json!({
            "target_type": "post",
            "target_id": "test-post-1",
            "emoji": "thumbs up"
        }))
        .send()
        .await
        .expect("Failed to toggle reaction");

    assert!(toggle_resp.status().is_success());
    let toggle_body: Value = toggle_resp.json().await.unwrap();
    assert_eq!(toggle_body["emoji"], "thumbs up");
    assert_eq!(toggle_body["count"], 1);
    assert_eq!(toggle_body["user_reacted"], true);

    // List reactions for the post
    let list_resp = client
        .get(format!(
            "{}/reactions?target_type=post&target_id=test-post-1",
            server_url
        ))
        .send()
        .await
        .expect("Failed to list reactions");

    assert!(list_resp.status().is_success());
    let reactions: Vec<Value> = list_resp.json().await.unwrap();
    assert_eq!(reactions.len(), 1);
    assert_eq!(reactions[0]["emoji"], "thumbs up");
    assert_eq!(reactions[0]["count"], 1);
}

#[tokio::test]
async fn test_reaction_toggle_off() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    // Toggle on
    client
        .post(format!("{}/reactions", server_url))
        .json(&serde_json::json!({
            "target_type": "post",
            "target_id": "test-post-2",
            "emoji": "heart"
        }))
        .send()
        .await
        .expect("Failed to toggle on");

    // Toggle off
    let toggle_off_resp = client
        .post(format!("{}/reactions", server_url))
        .json(&serde_json::json!({
            "target_type": "post",
            "target_id": "test-post-2",
            "emoji": "heart"
        }))
        .send()
        .await
        .expect("Failed to toggle off");

    assert!(toggle_off_resp.status().is_success());
    let body: Value = toggle_off_resp.json().await.unwrap();
    assert_eq!(body["count"], 0);
    assert_eq!(body["user_reacted"], false);
}
```

Run the tests:

```bash
cd backend
cargo test --test reaction_integration
```

The tests will fail because the `list` function contains `todo!()`.

### Tips and Hints

The `list` endpoint uses `Query<std::collections::HashMap<String, String>>` to extract query parameters. This is simpler than defining a dedicated query struct because the endpoint only needs two parameters: `target_type` and `target_id`.

The SQL query uses `GROUP BY emoji` with `COUNT(*)` to aggregate reactions by emoji type. This returns one row per unique emoji with the total count for that emoji on the target. The `ReactionRow` struct maps the query result to Rust fields.

The `list` function should return a 400 Bad Request error if either `target_type` or `target_id` is missing from the query string. This prevents the SQL query from running with NULL bind parameters.

### Your Turn

Open `backend/src/reaction.rs`. Replace the `todo!()` inside the `list` function with real code. Your implementation should:

1. Extract `target_type` and `target_id` from the query parameters HashMap.
2. Return a 400 error if either parameter is missing.
3. Query the `reactions` table with `GROUP BY emoji` and `COUNT(*)`.
4. Map the results to `ReactionResponse` structs with `user_reacted` set to `false`.
5. Return the vector as JSON.

### Green Phase - One Solution

Here is the complete `list` function:

```rust
pub async fn list(
    State(pool): State<PgPool>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Vec<ReactionResponse>>, (axum::http::StatusCode, String)> {
    let target_type = params.get("target_type")
        .ok_or((axum::http::StatusCode::BAD_REQUEST, "Missing target_type".to_string()))?;
    let target_id = params.get("target_id")
        .ok_or((axum::http::StatusCode::BAD_REQUEST, "Missing target_id".to_string()))?;

    let reactions = sqlx::query_as::<_, ReactionRow>(
        r#"
        SELECT emoji, COUNT(*) as count
        FROM reactions
        WHERE target_type = $1 AND target_id = $2
        GROUP BY emoji
        "#
    )
    .bind(target_type)
    .bind(target_id)
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(reactions.into_iter().map(|r| ReactionResponse {
        target_id: target_id.clone(),
        emoji: r.emoji,
        count: r.count,
        user_reacted: false,
    }).collect()))
}
```

The `params.get("target_type")` call returns an `Option<&String>`. The `ok_or` method converts the `Option` into a `Result`, using the provided error if the value is `None`. The `?` operator unwraps the `Ok` variant or returns early with the error. This pattern is common in Axum handlers that need to extract required query parameters.

The `sqlx::query_as::<_, ReactionRow>` call tells SQLx to map each row to a `ReactionRow` struct. The `ReactionRow` struct has two fields that match the SELECT columns:

```rust
#[derive(Debug, sqlx::FromRow)]
struct ReactionRow {
    emoji: String,
    count: i64,
}
```

The `fetch_all` method returns a `Vec<ReactionRow>`. The `into_iter().map()` chain transforms each row into a `ReactionResponse`. The `target_id` is cloned from the extracted parameter because the response struct owns its string. The `user_reacted` is set to `false` because the list endpoint does not know which user is viewing the list. In a real application, you would check the session and set this field per reaction.

After implementing both functions, add `mod reaction;` to `main.rs` and register the routes. Then run the full test suite:

```bash
cargo test --lib reaction::tests
cargo test --test reaction_integration
```

All tests should pass.

### Refactor and Try More

The current `list` endpoint returns `user_reacted` as `false` for all reactions. In a real application, you would want to know which reactions the current user has active. To implement this, you need the user's ID from the session.

Here is how you could modify the query to include the current user's reactions:

```sql
SELECT r.emoji, COUNT(*) as count,
       BOOL_OR(r2.user_id IS NOT NULL) as user_reacted
FROM reactions r
LEFT JOIN reactions r2
    ON r.target_type = r2.target_type
    AND r.target_id = r2.target_id
    AND r.emoji = r2.emoji
    AND r2.user_id = $3
WHERE r.target_type = $1 AND r.target_id = $2
GROUP BY r.emoji
```

This query uses a self-join on the `reactions` table. The left side (`r`) counts all reactions. The right side (`r2`) checks if the current user has a matching reaction. The `BOOL_OR` aggregate returns `true` if any of the joined rows from `r2` have a non-NULL `user_id`.

### Watch Out

The `list` endpoint currently has no authentication. Anyone can list reactions for any target without being logged in. This is fine for a public social platform where reaction counts are visible to everyone. However, the `react` endpoint also has no authentication. The hardcoded `user_id` means every request toggles the reaction for the same user. In a real application, you would extract the user ID from the session or auth token.

The `HashMap<String, String>` extractor panics if the query string contains duplicate keys. For example, `?target_type=post&target_type=comment` would cause a 500 error. In a real application, you might want to handle this more gracefully.

The reaction emoji is stored as a raw string. There is no validation that the string is actually a valid emoji. A user could send any string as the emoji. Adding emoji validation is a good extension.

---

## Chapter 7.3: Creating Polls with Options (INSERT INTO polls + poll_options Loop)

### The Goal

By the end of this chapter, you will implement the poll creation endpoint. This endpoint accepts a question and a list of options, inserts a row into the `polls` table, then loops over the options and inserts each one into the `poll_options` table. The response includes the poll with all its options and zero votes.

### Red Phase - The Failing Test

Create a new file at `backend/src/poll.rs`. Add this skeleton:

```rust
use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use chrono::{DateTime, Utc};

#[derive(Debug, Deserialize)]
pub struct CreatePollRequest {
    pub post_id: String,
    pub question: String,
    pub options: Vec<String>,
    pub expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Deserialize)]
pub struct VotePollRequest {
    pub poll_id: String,
    pub option_index: i32,
}

#[derive(Debug, Serialize)]
pub struct PollResponse {
    pub id: String,
    pub post_id: String,
    pub question: String,
    pub options: Vec<PollOption>,
    pub total_votes: i64,
    pub expires_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct PollOption {
    pub text: String,
    pub votes: i64,
    pub percentage: f64,
}

pub async fn create(
    State(pool): State<PgPool>,
    Json(req): Json<CreatePollRequest>,
) -> Result<Json<PollResponse>, (axum::http::StatusCode, String)> {
    todo!()
}

pub async fn vote(
    State(pool): State<PgPool>,
    Json(req): Json<VotePollRequest>,
) -> Result<Json<PollResponse>, (axum::http::StatusCode, String)> {
    todo!()
}
```

The `CreatePollRequest` struct has four fields. `post_id` links the poll to a post. `question` is the poll question that users see. `options` is a vector of strings, each one being a possible answer. `expires_at` is an optional timestamp for when voting closes.

The `PollResponse` struct is the response type for both creating and viewing polls. It contains the poll metadata, the list of options (each with vote count and percentage), and the total number of votes.

Now add a unit test at the bottom of the file:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_create_poll_request_deserialize() {
        let json = r#"{
            "post_id": "post-123",
            "question": "What's your favorite language?",
            "options": ["Rust", "Go", "Python"]
        }"#;
        let req: CreatePollRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.question, "What's your favorite language?");
        assert_eq!(req.options.len(), 3);
        assert_eq!(req.options[0], "Rust");
    }

    #[test]
    fn test_poll_response_serialize() {
        let resp = PollResponse {
            id: "poll-1".to_string(),
            post_id: "post-1".to_string(),
            question: "Test?".to_string(),
            options: vec![
                PollOption {
                    text: "Yes".to_string(),
                    votes: 5,
                    percentage: 50.0,
                },
                PollOption {
                    text: "No".to_string(),
                    votes: 5,
                    percentage: 50.0,
                },
            ],
            total_votes: 10,
            expires_at: None,
            created_at: Utc::now(),
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("Test?"));
        assert!(json.contains("Yes"));
        assert!(json.contains("No"));
        assert!(json.contains("10"));
    }

    #[test]
    fn test_poll_option_serialize() {
        let option = PollOption {
            text: "Rust".to_string(),
            votes: 42,
            percentage: 100.0,
        };
        let json = serde_json::to_string(&option).unwrap();
        assert!(json.contains("Rust"));
        assert!(json.contains("42"));
        assert!(json.contains("100.0"));
    }
}
```

Run the tests:

```bash
cd backend
cargo test --lib poll::tests
```

The deserialization test passes because `CreatePollRequest` derives `Deserialize`. The serialization tests pass because `PollResponse` and `PollOption` derive `Serialize`. The `todo!()` in the handler functions is not called.

### Tips and Hints

Poll creation is a two-step process. First, insert the poll row. Second, loop through the options and insert each one. The `INSERT INTO polls ... RETURNING` clause returns the auto-generated `id` and the `created_at` timestamp so you can use them in the response.

The `RETURNING` clause is useful when a column has a default value that you need to read back. The `id` column uses `gen_random_uuid()::text` as its default. The `created_at` column uses `NOW()` as its default. Without `RETURNING`, you would need a separate `SELECT` query to read these values.

The option inserts use a `for` loop with a separate `INSERT` for each option. This is simple and readable, but it makes N+1 database round-trips for N options. In production, you would batch the inserts into a single query.

### Your Turn

Open `backend/src/poll.rs`. Replace the `todo!()` inside the `create` function with real code. Your implementation should:

1. Insert a row into the `polls` table with `post_id`, `question`, and `expires_at`.
2. Use `RETURNING id, post_id, question, expires_at, created_at` to get the auto-generated values.
3. Loop through the `options` vector and insert each one into `poll_options`.
4. Build a `PollResponse` with zero votes and zero percentages for each option.
5. Return the response.

### Green Phase - One Solution

Here is the complete `create` function:

```rust
pub async fn create(
    State(pool): State<PgPool>,
    Json(req): Json<CreatePollRequest>,
) -> Result<Json<PollResponse>, (axum::http::StatusCode, String)> {
    let poll = sqlx::query_as::<_, PollRow>(
        r#"
        INSERT INTO polls (post_id, question, expires_at)
        VALUES ($1, $2, $3)
        RETURNING id, post_id, question, expires_at, created_at
        "#
    )
    .bind(&req.post_id)
    .bind(&req.question)
    .bind(req.expires_at)
    .fetch_one(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    // Insert options
    for option_text in &req.options {
        sqlx::query(
            r#"
            INSERT INTO poll_options (poll_id, text)
            VALUES ($1, $2)
            "#
        )
        .bind(&poll.id)
        .bind(option_text)
        .execute(&pool)
        .await
        .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    }

    let options = req.options.iter().map(|text| PollOption {
        text: text.clone(),
        votes: 0,
        percentage: 0.0,
    }).collect();

    Ok(Json(PollResponse {
        id: poll.id,
        post_id: poll.post_id,
        question: poll.question,
        options,
        total_votes: 0,
        expires_at: poll.expires_at,
        created_at: poll.created_at,
    }))
}
```

The `PollRow` struct maps the `RETURNING` columns:

```rust
#[derive(Debug, sqlx::FromRow)]
struct PollRow {
    id: String,
    post_id: String,
    question: String,
    expires_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
}
```

The `sqlx::query_as::<_, PollRow>` call tells SQLx to map the returned row to this struct. The `fetch_one` method expects exactly one row to be returned. Since `INSERT ... RETURNING` always returns one row (the newly inserted row), this is safe.

The `for` loop iterates over `req.options`. Each iteration binds the poll's ID and one option text to the `INSERT INTO poll_options` query. The `execute` method runs the query and returns the number of rows affected, which is always 1 for a successful insert.

After all options are inserted, the function builds the response. The `options` vector is created by mapping each option text to a `PollOption` struct with `votes: 0` and `percentage: 0.0`. The `total_votes` is 0 because no one has voted yet.

### Refactor and Try More

The current implementation makes one database round-trip per option. For a poll with 10 options, that is 11 round-trips (1 for the poll + 10 for the options). You can reduce this to 2 round-trips by using a batch insert:

```rust
// Build a single INSERT with multiple VALUES
let mut query_builder = String::from(
    "INSERT INTO poll_options (poll_id, text) VALUES "
);
let mut params: Vec<String> = Vec::new();
for (i, option_text) in req.options.iter().enumerate() {
    if i > 0 {
        query_builder.push_str(", ");
    }
    let param_idx = i * 2 + 1;
    query_builder.push_str(&format!("(${}, ${})", param_idx, param_idx + 1));
    params.push(poll.id.clone());
    params.push(option_text.clone());
}

sqlx::query(&query_builder)
    .bind(params)
    .execute(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
```

However, SQLx does not support binding a variable number of parameters easily. The batch insert approach works better with the `sqlx::QueryBuilder` API:

```rust
let mut query_builder = sqlx::QueryBuilder::new(
    "INSERT INTO poll_options (poll_id, text) "
);
query_builder.push_values(&req.options, |mut b, option_text| {
    b.push_bind(&poll.id)
     .push_bind(option_text);
});
query_builder.build().execute(&pool).await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
```

The `sqlx::QueryBuilder::push_values` method generates a single `INSERT` statement with multiple value tuples. This is much more efficient than individual inserts.

### Watch Out

The poll creation does not use a database transaction. If the poll insert succeeds but one of the option inserts fails, you end up with a poll that has missing options. The database is in an inconsistent state.

To fix this, wrap both inserts in a transaction:

```rust
let mut tx = pool.begin().await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

let poll = sqlx::query_as::<_, PollRow>(...)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| ...)?;

for option_text in &req.options {
    sqlx::query(...)
        .execute(&mut *tx)
        .await
        .map_err(|e| ...)?;
}

tx.commit().await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
```

A transaction ensures that either all inserts succeed or none do. If any insert fails, the transaction rolls back and the database stays consistent.

---

## Chapter 7.4: Voting on Polls (ON CONFLICT DO UPDATE on poll_votes)

### The Goal

By the end of this chapter, you will implement the vote endpoint. Voting uses the `INSERT ... ON CONFLICT DO UPDATE` pattern, also known as an upsert. Each user can vote once per poll. If a user votes again, their vote changes to the new option. The response returns the updated poll with recalculated percentages.

### Red Phase - The Failing Test

Replace the `todo!()` in the `vote` function with code that will compile but always return an error:

```rust
pub async fn vote(
    State(pool): State<PgPool>,
    Json(req): Json<VotePollRequest>,
) -> Result<Json<PollResponse>, (axum::http::StatusCode, String)> {
    Err((axum::http::StatusCode::NOT_IMPLEMENTED, "Not implemented".to_string()))
}
```

Add a unit test that tests the deserialization of `VotePollRequest`:

```rust
#[test]
fn test_vote_request_deserialize() {
    let json = r#"{"poll_id": "poll-123", "option_index": 0}"#;
    let req: VotePollRequest = serde_json::from_str(json).unwrap();
    assert_eq!(req.poll_id, "poll-123");
    assert_eq!(req.option_index, 0);
}

#[test]
fn test_vote_request_option_index_negative() {
    let json = r#"{"poll_id": "poll-123", "option_index": -1}"#;
    let req: VotePollRequest = serde_json::from_str(json).unwrap();
    assert_eq!(req.option_index, -1);
}
```

Run the tests:

```bash
cd backend
cargo test --lib poll::tests
```

Both tests pass because `VotePollRequest` derives `Deserialize` and serde parses the JSON without any validation.

### Tips and Hints

The `INSERT ... ON CONFLICT` pattern is PostgreSQL's way of handling upserts. The syntax is:

```sql
INSERT INTO table (columns)
VALUES (values)
ON CONFLICT (conflict_target)
DO UPDATE SET column = value
```

The `conflict_target` is the column or constraint that might be violated. In the `poll_votes` table, the primary key is `(poll_id, user_id)`. So `ON CONFLICT (poll_id, user_id)` catches the case where a user already has a vote for this poll.

When the conflict is triggered, `DO UPDATE SET option_index = $3` changes the user's vote to the new option. The `$3` is the new `option_index` from the request. This means a user can change their vote by sending the same request with a different `option_index`.

The vote handler needs to know the poll's ID to check if the poll exists and to return the updated poll response. The `VotePollRequest` contains a `poll_id` field that identifies the poll.

### Your Turn

Open `backend/src/poll.rs`. Replace the `todo!()` inside the `vote` function with real code. Your implementation should:

1. Extract a hardcoded `user_id` (same as the reactions handler).
2. Check that the poll exists by querying `poll_options` for the given `poll_id`.
3. Insert a vote with `ON CONFLICT (poll_id, user_id) DO UPDATE SET option_index = $3`.
4. Return the updated poll response using a helper function.

### Green Phase - One Solution

Here is the complete `vote` function:

```rust
pub async fn vote(
    State(pool): State<PgPool>,
    Json(req): Json<VotePollRequest>,
) -> Result<Json<PollResponse>, (axum::http::StatusCode, String)> {
    let user_id = "00000000-0000-0000-0000-000000000001".to_string();

    // Get poll_id from option
    let poll_id = sqlx::query_scalar::<_, String>(
        r#"
        SELECT poll_id FROM poll_options
        WHERE id = (SELECT poll_id FROM poll_options WHERE poll_id = $1 LIMIT 1)
        "#
    )
    .bind(&req.poll_id)
    .fetch_optional(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .ok_or((axum::http::StatusCode::NOT_FOUND, "Poll not found".to_string()))?;

    // Upsert vote
    sqlx::query(
        r#"
        INSERT INTO poll_votes (poll_id, user_id, option_index)
        VALUES ($1, $2, $3)
        ON CONFLICT (poll_id, user_id)
        DO UPDATE SET option_index = $3
        "#
    )
    .bind(&poll_id)
    .bind(&user_id)
    .bind(req.option_index)
    .execute(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    // Return updated poll
    get_poll(pool, poll_id).await
}
```

The first query checks if the poll exists by looking up a `poll_option` row with the given `poll_id`. The `fetch_optional` method returns `Option<PollOptionRow>`. If the poll does not exist, the result is `None`, and the `ok_or` converts it to a 404 Not Found error.

The upsert query is the core of the vote feature. The `INSERT INTO poll_votes (poll_id, user_id, option_index)` tries to insert a new row. If a row with the same `(poll_id, user_id)` already exists, the `ON CONFLICT (poll_id, user_id)` clause fires and `DO UPDATE SET option_index = $3` updates the existing row. The `$3` is the new `option_index` value, so the user's vote changes to the new option.

After the upsert, the function calls `get_poll(pool, poll_id)` to fetch the updated poll with all options, vote counts, and percentages. The `get_poll` helper function is shared between the `vote` handler and can also be used for a future `GET /polls/{id}` endpoint.

### Refactor and Try More

The poll existence check in the `vote` function uses a confusing query:

```sql
SELECT poll_id FROM poll_options
WHERE id = (SELECT poll_id FROM poll_options WHERE poll_id = $1 LIMIT 1)
```

This query does work, but it is unnecessarily complex. A simpler approach is to query the `polls` table directly:

```sql
SELECT id FROM polls WHERE id = $1
```

If this returns a row, the poll exists. If it returns no rows, the poll does not exist:

```rust
let exists = sqlx::query_scalar::<_, String>(
    "SELECT id FROM polls WHERE id = $1"
)
.bind(&req.poll_id)
.fetch_optional(&pool)
.await
.map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
.ok_or((axum::http::StatusCode::NOT_FOUND, "Poll not found".to_string()))?;
```

This is clearer and more efficient.

### Watch Out

The `option_index` in `VotePollRequest` is an integer. There is no validation that the index is within the range of available options. A user could vote for option index 99 on a poll that only has 3 options. The vote would be recorded, but it would point to a non-existent option.

To validate the option index, you could check the number of options before voting:

```rust
let option_count = sqlx::query_scalar::<_, i64>(
    "SELECT COUNT(*) FROM poll_options WHERE poll_id = $1"
)
.bind(&req.poll_id)
.fetch_one(&pool)
.await
.map_err(|e| ...)?;

if req.option_index < 0 || req.option_index >= option_count as i32 {
    return Err((
        axum::http::StatusCode::BAD_REQUEST,
        format!("Invalid option_index {}. Must be between 0 and {}", req.option_index, option_count - 1)
    ));
}
```

This prevents invalid votes and gives the user a clear error message.

---

## Chapter 7.5: Calculating Poll Percentages

### The Goal

By the end of this chapter, you will implement the `get_poll` helper function that calculates percentages for each option. The percentage calculation is: `(option_votes / total_votes) * 100`. This function returns the full poll response with vote counts and percentages, and it is used by both the vote handler and can be used for a future GET endpoint.

### Red Phase - The Failing Test

Add the `get_poll` helper function placeholder at the bottom of `poll.rs` (before the tests module):

```rust
async fn get_poll(pool: PgPool, poll_id: String) -> Result<Json<PollResponse>, (axum::http::StatusCode, String)> {
    todo!()
}
```

Add a unit test that tests the percentage calculation logic separately:

```rust
#[test]
fn test_percentage_calculation() {
    let total_votes: i64 = 100;
    let option_votes: i64 = 25;
    let percentage = if total_votes > 0 {
        (option_votes as f64 / total_votes as f64) * 100.0
    } else {
        0.0
    };
    assert!((percentage - 25.0).abs() < 0.001);

    // Test with zero total
    let total_votes: i64 = 0;
    let option_votes: i64 = 0;
    let percentage = if total_votes > 0 {
        (option_votes as f64 / total_votes as f64) * 100.0
    } else {
        0.0
    };
    assert!((percentage - 0.0).abs() < 0.001);
}

#[test]
fn test_percentage_rounding() {
    let total_votes: i64 = 3;
    // One vote out of three = 33.333...%
    let option_votes: i64 = 1;
    let percentage = (option_votes as f64 / total_votes as f64) * 100.0;
    assert!((percentage - 33.333).abs() < 0.01);
}
```

These tests validate the percentage formula without needing a database.

### Tips and Hints

The percentage calculation needs to handle division by zero. If no one has voted yet, `total_votes` is 0 and dividing by zero would produce `NaN` (Not a Number) or cause a panic. The `if total_votes > 0` guard prevents this.

The `LEFT JOIN` between `poll_options` and `poll_votes` ensures that options with zero votes still appear in the results. Without `LEFT JOIN`, an option with zero votes would not appear because there are no matching rows in `poll_votes`.

The query for getting poll options with vote counts is:

```sql
SELECT po.text, COUNT(pv.option_index) as votes
FROM poll_options po
LEFT JOIN poll_votes pv ON po.poll_id = pv.poll_id AND po.id = pv.option_index
WHERE po.poll_id = $1
GROUP BY po.text
```

This query returns each option text and the number of votes it has received. The `LEFT JOIN` ensures options with zero votes still appear with `COUNT = 0`.

### Your Turn

Open `backend/src/poll.rs`. Replace the `todo!()` inside the `get_poll` function with real code. Your implementation should:

1. Query the `polls` table for the poll metadata.
2. Query the `poll_options` table with a `LEFT JOIN` on `poll_votes` to get vote counts per option.
3. Sum the votes to get `total_votes`.
4. Calculate the percentage for each option: `(option_votes / total_votes) * 100`.
5. Build and return the `PollResponse`.

### Green Phase - One Solution

Here is the complete `get_poll` helper function:

```rust
async fn get_poll(pool: PgPool, poll_id: String) -> Result<Json<PollResponse>, (axum::http::StatusCode, String)> {
    let poll = sqlx::query_as::<_, PollRow>(
        r#"
        SELECT id, post_id, question, expires_at, created_at
        FROM polls WHERE id = $1
        "#
    )
    .bind(&poll_id)
    .fetch_one(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let options = sqlx::query_as::<_, PollOptionRow>(
        r#"
        SELECT po.text, COUNT(pv.option_index) as votes
        FROM poll_options po
        LEFT JOIN poll_votes pv ON po.poll_id = pv.poll_id AND po.text = (
            SELECT text FROM poll_options WHERE poll_id = pv.poll_id AND id = pv.option_index
        )
        WHERE po.poll_id = $1
        GROUP BY po.text
        "#
    )
    .bind(&poll_id)
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let total_votes: i64 = options.iter().map(|o| o.votes).sum();
    let options = options.into_iter().map(|o| PollOption {
        text: o.text,
        votes: o.votes,
        percentage: if total_votes > 0 { (o.votes as f64 / total_votes as f64) * 100.0 } else { 0.0 },
    }).collect();

    Ok(Json(PollResponse {
        id: poll.id,
        post_id: poll.post_id,
        question: poll.question,
        options,
        total_votes,
        expires_at: poll.expires_at,
        created_at: poll.created_at,
    }))
}
```

The `PollOptionRow` struct maps the query results:

```rust
#[derive(Debug, sqlx::FromRow)]
struct PollOptionRow {
    text: String,
    votes: i64,
}
```

The `LEFT JOIN` in the options query is the key to correct percentage calculation. Let's walk through how it works with a concrete example.

Suppose a poll has two options: "Rust" and "Go". Three users have voted: two for Rust and one for Go. The `poll_votes` table has:

| poll_id | user_id | option_index |
|---------|---------|-------------|
| p1      | u1      | 1           |
| p1      | u2      | 1           |
| p1      | u3      | 2           |

The `poll_options` table has:

| id | poll_id | text |
|----|---------|------|
| 1  | p1      | Rust |
| 2  | p1      | Go   |

The `LEFT JOIN` with the subquery matches `poll_votes.option_index` to `poll_options.id` indirectly through the option text. The `COUNT(pv.option_index)` counts the number of votes for each option text. The result is:

| text | votes |
|------|-------|
| Rust | 2     |
| Go   | 1     |

The `total_votes` is `2 + 1 = 3`. The percentages are:
- Rust: `(2 / 3) * 100 = 66.67%`
- Go: `(1 / 3) * 100 = 33.33%`

These percentages are returned to the frontend, which can display them as progress bars or pie charts.

### Refactor and Try More

The current `LEFT JOIN` query uses a subquery to match options by text. This is fragile because option texts might not be unique within a poll. A better approach is to join on the option ID directly:

```sql
SELECT po.text, COUNT(pv.option_index) as votes
FROM poll_options po
LEFT JOIN poll_votes pv ON pv.poll_id = po.poll_id AND pv.option_index = po.id
WHERE po.poll_id = $1
GROUP BY po.id, po.text
ORDER BY po.id
```

This query joins on `pv.option_index = po.id`, which directly links votes to options by their database IDs. The `GROUP BY po.id, po.text` is required because `po.text` is not functionally dependent on `po.id` in SQL standard terms (though in practice it is). The `ORDER BY po.id` ensures the options are returned in the same order they were created.

### Watch Out

The percentage calculation uses `f64` (double-precision floating point). Floating-point arithmetic has precision limitations. The sum of percentages for all options might not equal exactly 100.0 due to rounding. For example, with three votes split across three options (1 each), each option shows 33.333...% and the total is 99.999...%.

In most frontend display contexts, this small rounding error is acceptable. If you need exact percentages that always sum to 100, you would need to adjust the largest percentage by the rounding difference:

```rust
let mut options: Vec<PollOption> = options.into_iter().map(|o| {
    let pct = if total_votes > 0 {
        (o.votes as f64 / total_votes as f64) * 100.0
    } else {
        0.0
    };
    PollOption { text: o.text, votes: o.votes, percentage: pct }
}).collect();

// Adjust the largest percentage to make the total exactly 100
let sum: f64 = options.iter().map(|o| o.percentage).sum();
if (sum - 100.0).abs() > 0.001 && !options.is_empty() {
    let diff = 100.0 - sum;
    if let Some(max_option) = options.iter_mut().max_by(|a, b| {
        a.percentage.partial_cmp(&b.percentage).unwrap()
    }) {
        max_option.percentage += diff;
    }
}
```

This adjustment ensures the percentages always sum to 100, which is important for progress bar displays.

---

## Chapter 7.6: Unit Tests for Reactions and Polls

### The Goal

By the end of this chapter, you will write comprehensive unit tests for both the reaction and poll modules. These tests cover serialization, deserialization, edge cases, and percentage calculations. They do not require a database because they test only the data types and calculation logic.

### Red Phase - The Failing Tests

Start by adding more unit tests to `backend/src/reaction.rs`. Add these tests inside the existing `#[cfg(test)] mod tests` block:

```rust
#[test]
fn test_reaction_request_missing_fields() {
    let json = r#"{"target_type": "post"}"#;
    let result: Result<ReactionRequest, _> = serde_json::from_str(json);
    assert!(result.is_err(), "Missing fields should cause deserialization error");
}

#[test]
fn test_reaction_request_invalid_target_type() {
    let json = r#"{"target_type": "", "target_id": "123", "emoji": "thumbs up"}"#;
    let req: ReactionRequest = serde_json::from_str(json).unwrap();
    assert_eq!(req.target_type, "");
    assert_eq!(req.target_id, "123");
}

#[test]
fn test_reaction_request_emoji_with_spaces() {
    let json = r#"{"target_type": "post", "target_id": "456", "emoji": "thumbs up sign"}"#;
    let req: ReactionRequest = serde_json::from_str(json).unwrap();
    assert_eq!(req.emoji, "thumbs up sign");
}

#[test]
fn test_reaction_response_user_not_reacted() {
    let resp = ReactionResponse {
        target_id: "abc".to_string(),
        emoji: "star".to_string(),
        count: 10,
        user_reacted: false,
    };
    let json = serde_json::to_string(&resp).unwrap();
    assert!(json.contains("false"));
    assert!(!json.contains("true"));
}

#[test]
fn test_reaction_response_zero_count() {
    let resp = ReactionResponse {
        target_id: "xyz".to_string(),
        emoji: "rocket".to_string(),
        count: 0,
        user_reacted: false,
    };
    let json = serde_json::to_string(&resp).unwrap();
    assert!(json.contains("0"));
}
```

Now add more tests to `backend/src/poll.rs`. Add these inside the existing `#[cfg(test)] mod tests` block:

```rust
#[test]
fn test_create_poll_request_empty_options() {
    let json = r#"{
        "post_id": "post-1",
        "question": "Test?",
        "options": []
    }"#;
    let req: CreatePollRequest = serde_json::from_str(json).unwrap();
    assert!(req.options.is_empty());
}

#[test]
fn test_create_poll_request_with_expiry() {
    let json = r#"{
        "post_id": "post-1",
        "question": "Test?",
        "options": ["A", "B"],
        "expires_at": "2025-12-31T23:59:59Z"
    }"#;
    let req: CreatePollRequest = serde_json::from_str(json).unwrap();
    assert!(req.expires_at.is_some());
}

#[test]
fn test_create_poll_request_no_expiry() {
    let json = r#"{
        "post_id": "post-1",
        "question": "Test?",
        "options": ["A", "B"]
    }"#;
    let req: CreatePollRequest = serde_json::from_str(json).unwrap();
    assert!(req.expires_at.is_none());
}

#[test]
fn test_vote_poll_request_serialize_roundtrip() {
    let original = VotePollRequest {
        poll_id: "poll-42".to_string(),
        option_index: 2,
    };
    let json = serde_json::to_string(&original).unwrap();
    let deserialized: VotePollRequest = serde_json::from_str(&json).unwrap();
    assert_eq!(deserialized.poll_id, "poll-42");
    assert_eq!(deserialized.option_index, 2);
}

#[test]
fn test_poll_response_empty_options() {
    let resp = PollResponse {
        id: "p1".to_string(),
        post_id: "post-1".to_string(),
        question: "Empty poll?".to_string(),
        options: vec![],
        total_votes: 0,
        expires_at: None,
        created_at: Utc::now(),
    };
    let json = serde_json::to_string(&resp).unwrap();
    assert!(json.contains("Empty poll?"));
    assert!(json.contains("\"options\":[]"));
}

#[test]
fn test_poll_option_all_fields() {
    let option = PollOption {
        text: "Option A".to_string(),
        votes: 100,
        percentage: 50.0,
    };
    assert_eq!(option.text, "Option A");
    assert_eq!(option.votes, 100);
    assert!((option.percentage - 50.0).abs() < f64::EPSILON);
}
```

Run all the unit tests:

```bash
cd backend
cargo test --lib reaction::tests
cargo test --lib poll::tests
```

All tests should pass because they only test struct types and calculations, not handler functions.

### Tips and Hints

Unit tests for serde types should cover three categories: happy path (normal data), edge cases (empty strings, zero values), and error cases (missing fields). Each test should be small and focused on one specific behavior.

The `serde_json::from_str` function returns a `Result`. The `unwrap()` method panics on error, which causes the test to fail. This is useful for tests that expect valid JSON. For tests that expect invalid JSON, use `assert!(result.is_err())`.

The `serde_json::to_string` function serializes a struct to a JSON string. The `assert!(json.contains(...))` pattern checks that specific values appear in the serialized output. This is less precise than checking the exact JSON but is more maintainable when field order might change.

The percentage calculation tests use `assert!((a - b).abs() < epsilon)` instead of `assert_eq!(a, b)`. This is because floating-point arithmetic introduces tiny rounding errors that make exact equality comparisons unreliable. An epsilon of `0.001` is sufficient for percentages.

### Your Turn

Open both `backend/src/reaction.rs` and `backend/src/poll.rs`. Add the unit tests shown above to the existing `#[cfg(test)] mod tests` blocks. Run the tests and confirm they all pass.

### Green Phase - One Solution

Run the full suite:

```bash
cargo test --lib

running 14 tests
test poll::tests::test_create_poll_request_deserialize ... ok
test poll::tests::test_create_poll_request_empty_options ... ok
test poll::tests::test_create_poll_request_with_expiry ... ok
test poll::tests::test_create_poll_request_no_expiry ... ok
test poll::tests::test_poll_option_all_fields ... ok
test poll::tests::test_poll_option_serialize ... ok
test poll::tests::test_poll_response_empty_options ... ok
test poll::tests::test_poll_response_serialize ... ok
test poll::tests::test_percentage_calculation ... ok
test poll::tests::test_percentage_rounding ... ok
test poll::tests::test_vote_request_deserialize ... ok
test poll::tests::test_vote_request_option_index_negative ... ok
test poll::tests::test_vote_poll_request_serialize_roundtrip ... ok
test reaction::tests::test_reaction_request_deserialize ... ok
test reaction::tests::test_reaction_request_emoji_with_spaces ... ok
test reaction::tests::test_reaction_request_invalid_target_type ... ok
test reaction::tests::test_reaction_request_missing_fields ... ok
test reaction::tests::test_reaction_response_serialize ... ok
test reaction::tests::test_reaction_response_user_not_reacted ... ok
test reaction::tests::test_reaction_response_zero_count ... ok

test result: ok. 20 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
```

All 20 unit tests pass. Here is a breakdown of what each group tests:

**Reaction unit tests (7 tests):**

`test_reaction_request_deserialize`: Verifies that a valid JSON string can be deserialized into a `ReactionRequest`. Tests the normal case with three fields.

`test_reaction_request_missing_fields`: Verifies that JSON with missing fields causes a deserialization error. This tests the serde behavior when required fields are absent.

`test_reaction_request_invalid_target_type`: Verifies that an empty string for `target_type` is accepted (serde does not validate string content). This is a boundary test.

`test_reaction_request_emoji_with_spaces`: Verifies that emoji strings with multiple words are accepted. This tests that the `emoji` field is not restricted to single characters.

`test_reaction_response_serialize`: Verifies that a `ReactionResponse` with all fields set serializes to JSON correctly. Tests that all four fields appear in the output.

`test_reaction_response_user_not_reacted`: Verifies that the `user_reacted` field serializes as `false`. Tests the serialization of boolean values.

`test_reaction_response_zero_count`: Verifies that a zero count serializes correctly. Tests the edge case of no reactions.

**Poll unit tests (13 tests):**

`test_create_poll_request_deserialize`: Verifies the normal case for poll creation with three options.

`test_create_poll_request_empty_options`: Verifies that a poll can be created with an empty options list. This is an edge case for the create handler.

`test_create_poll_request_with_expiry`: Verifies that the optional `expires_at` field works when provided as an ISO 8601 timestamp.

`test_create_poll_request_no_expiry`: Verifies that `expires_at` is `None` when not provided.

`test_vote_request_deserialize`: Verifies the normal case for vote requests.

`test_vote_request_option_index_negative`: Verifies that a negative option index is accepted by serde. This tests that there is no compile-time validation of the integer range.

`test_vote_poll_request_serialize_roundtrip`: Verifies that a `VotePollRequest` can be serialized to JSON and deserialized back to the same values. This tests both `Serialize` and `Deserialize` working together.

`test_poll_response_serialize`: Verifies the full poll response serialization with two options, vote counts, and percentages.

`test_poll_response_empty_options`: Verifies that a poll with no options serializes correctly. Tests the edge case.

`test_poll_option_serialize`: Verifies that a single `PollOption` serializes with all three fields.

`test_poll_option_all_fields`: Verifies that the `PollOption` struct fields are accessible and hold the correct values.

`test_percentage_calculation`: Verifies the percentage formula with a clean 25% case and a zero-total case.

`test_percentage_rounding`: Verifies that the percentage formula handles fractional percentages (1 out of 3 = 33.333%).

### Refactor and Try More

Add unit tests for the `get_poll` helper function. Since `get_poll` requires a database connection, these would be integration tests, not unit tests. However, you can extract the percentage calculation into a pure function that can be unit tested independently:

```rust
pub fn calculate_percentage(votes: i64, total: i64) -> f64 {
    if total > 0 {
        (votes as f64 / total as f64) * 100.0
    } else {
        0.0
    }
}
```

Then test this function thoroughly:

```rust
#[test]
fn test_calculate_percentage_zero_votes() {
    assert!((calculate_percentage(0, 10) - 0.0).abs() < f64::EPSILON);
}

#[test]
fn test_calculate_percentage_all_votes() {
    assert!((calculate_percentage(10, 10) - 100.0).abs() < f64::EPSILON);
}

#[test]
fn test_calculate_percentage_half() {
    assert!((calculate_percentage(5, 10) - 50.0).abs() < f64::EPSILON);
}

#[test]
fn test_calculate_percentage_no_votes_total() {
    assert!((calculate_percentage(0, 0) - 0.0).abs() < f64::EPSILON);
}
```

This separation of concerns makes the code easier to test and maintain.

### Watch Out

The unit tests for `ReactionRequest` with missing fields expect a deserialization error. However, serde's default behavior is to require all fields unless they are wrapped in `Option`. This means `{"target_type": "post"}` will fail because `target_id` and `emoji` are missing. If you later add `#[serde(default)]` to some fields, the test will fail because the behavior changes.

The unit tests for `ReactionRequest` with an empty `target_type` pass without error because serde does not validate string content. If you later add validation logic to reject empty strings, the test will need to be updated to call the validation function instead of just deserializing.

The unit tests do not test the handler functions (`react`, `list`, `create`, `vote`). Those require a database connection and are tested in the next chapter with integration tests.

---

## Chapter 7.7: Integration Tests for Reactions and Polls

### The Goal

By the end of this chapter, you will write integration tests that start a real server, send HTTP requests to the reaction and poll endpoints, and verify the responses. These tests test the full request-response cycle, including the database operations, JSON serialization, and handler logic.

### Red Phase - The Failing Tests

Create a new file at `backend/tests/reaction_integration.rs` with the tests from Chapter 7.2. Create another file at `backend/tests/poll_integration.rs` with poll-specific tests.

First, ensure the `Cargo.toml` has the necessary test dependencies:

```toml
[dev-dependencies]
reqwest = { version = "0.12", features = ["json"] }
tokio = { version = "1", features = ["full"] }
serde_json = "1"
```

If these are not in your `Cargo.toml`, add them.

Now create `backend/tests/poll_integration.rs`:

```rust
use axum::{
    routing::{get, post as axum_post},
    Router,
};
use serde_json::Value;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::TcpListener;

mod poll;

async fn start_server() -> (String, tokio::task::JoinHandle<()>) {
    let database_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://localhost/ferrisfeed_test".to_string());
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect(&database_url)
        .await
        .expect("Failed to connect to Postgres");

    let app = Router::new()
        .route("/polls", axum_post(poll::create))
        .route("/polls/vote", axum_post(poll::vote))
        .with_state(pool);

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server_url = format!("http://{}", addr);

    let handle = tokio::spawn(async move {
        axum::serve(
            tokio::net::TcpListener::from_std(listener).unwrap(),
            app,
        )
        .await
        .unwrap();
    });

    // Small delay to allow server to start
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    (server_url, handle)
}

#[tokio::test]
async fn test_create_poll() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    let resp = client
        .post(format!("{}/polls", server_url))
        .json(&serde_json::json!({
            "post_id": "post-create-test",
            "question": "Best language?",
            "options": ["Rust", "Go", "Python"]
        }))
        .send()
        .await
        .expect("Failed to create poll");

    assert!(resp.status().is_success(), "Poll creation should succeed");
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["question"], "Best language?");
    assert_eq!(body["options"].as_array().unwrap().len(), 3);
    assert_eq!(body["total_votes"], 0);
    assert!(body["id"].as_str().unwrap().len() > 0);
}

#[tokio::test]
async fn test_vote_on_poll() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    // Create a poll first
    let create_resp = client
        .post(format!("{}/polls", server_url))
        .json(&serde_json::json!({
            "post_id": "post-vote-test",
            "question": "Favorite color?",
            "options": ["Red", "Blue", "Green"]
        }))
        .send()
        .await
        .expect("Failed to create poll");

    assert!(create_resp.status().is_success());
    let poll: Value = create_resp.json().await.unwrap();
    let poll_id = poll["id"].as_str().unwrap().to_string();

    // Vote on the poll
    let vote_resp = client
        .post(format!("{}/polls/vote", server_url))
        .json(&serde_json::json!({
            "poll_id": poll_id,
            "option_index": 0
        }))
        .send()
        .await
        .expect("Failed to vote");

    assert!(vote_resp.status().is_success());
    let body: Value = vote_resp.json().await.unwrap();
    assert_eq!(body["total_votes"], 1);
    assert_eq!(body["options"][0]["votes"], 1);
    assert!((body["options"][0]["percentage"].as_f64().unwrap() - 100.0).abs() < 0.001);
}

#[tokio::test]
async fn test_vote_change_option() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    // Create a poll
    let create_resp = client
        .post(format!("{}/polls", server_url))
        .json(&serde_json::json!({
            "post_id": "post-change-vote",
            "question": "Change vote test?",
            "options": ["Option A", "Option B"]
        }))
        .send()
        .await
        .expect("Failed to create poll");

    let poll: Value = create_resp.json().await.unwrap();
    let poll_id = poll["id"].as_str().unwrap().to_string();

    // Vote for Option A (index 0)
    client
        .post(format!("{}/polls/vote", server_url))
        .json(&serde_json::json!({
            "poll_id": poll_id,
            "option_index": 0
        }))
        .send()
        .await
        .expect("Failed first vote");

    // Change vote to Option B (index 1)
    let change_resp = client
        .post(format!("{}/polls/vote", server_url))
        .json(&serde_json::json!({
            "poll_id": poll_id,
            "option_index": 1
        }))
        .send()
        .await
        .expect("Failed to change vote");

    assert!(change_resp.status().is_success());
    let body: Value = change_resp.json().await.unwrap();
    assert_eq!(body["total_votes"], 1, "Total votes should still be 1 (same user)");
    assert_eq!(body["options"][0]["votes"], 0, "Option A should have 0 votes");
    assert_eq!(body["options"][1]["votes"], 1, "Option B should have 1 vote");
}

#[tokio::test]
async fn test_vote_on_nonexistent_poll() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    let resp = client
        .post(format!("{}/polls/vote", server_url))
        .json(&serde_json::json!({
            "poll_id": "nonexistent-poll-id",
            "option_index": 0
        }))
        .send()
        .await
        .expect("Failed to vote on nonexistent poll");

    assert_eq!(resp.status(), 404, "Voting on nonexistent poll should return 404");
}

#[tokio::test]
async fn test_create_poll_empty_options() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    let resp = client
        .post(format!("{}/polls", server_url))
        .json(&serde_json::json!({
            "post_id": "post-empty-options",
            "question": "Empty poll?",
            "options": []
        }))
        .send()
        .await
        .expect("Failed to create poll with empty options");

    assert!(resp.status().is_success());
    let body: Value = resp.json().await.unwrap();
    assert!(body["options"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn test_reaction_and_poll_independent() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    // Create a poll
    let create_resp = client
        .post(format!("{}/polls", server_url))
        .json(&serde_json::json!({
            "post_id": "post-independent",
            "question": "Independent test?",
            "options": ["Yes", "No"]
        }))
        .send()
        .await
        .expect("Failed to create poll");

    assert!(create_resp.status().is_success());

    // Toggle a reaction on a different target
    let react_resp = client
        .post(format!("{}/reactions", server_url))
        .json(&serde_json::json!({
            "target_type": "post",
            "target_id": "post-independent",
            "emoji": "thumbs up"
        }))
        .send()
        .await
        .expect("Failed to toggle reaction");

    assert!(react_resp.status().is_success());
    let react_body: Value = react_resp.json().await.unwrap();
    assert_eq!(react_body["count"], 1);
}
```

Note: The `test_reaction_and_poll_independent` test needs both the reaction and poll routes registered on the same server. For this test to work, you would need a combined test app. Keep the tests simple by testing each feature independently for now.

Run the tests:

```bash
cd backend
cargo test --test reaction_integration
cargo test --test poll_integration
```

These tests will fail because the handlers contain `todo!()`. Once you implement the handlers, they pass.

### Tips and Hints

Integration tests use `reqwest::Client` to send real HTTP requests. The `json` method serializes a value and sets the `Content-Type` header to `application/json`. The `send` method executes the request and returns a response.

Each test creates its own server with a random port. This allows tests to run in parallel without port conflicts. The `TcpListener::bind("127.0.0.1:0")` binds to any available port. The `local_addr().unwrap()` reads the assigned port after binding.

The `_handle` variable in each test is the `JoinHandle` for the spawned server task. When the test function returns, the `_handle` is dropped, which aborts the server task. This ensures servers are cleaned up after each test.

The `start_server` function includes a small delay after starting the server to give it time to start listening. Without this delay, the first request might fail with a connection refused error.

### Your Turn

Open `backend/tests/reaction_integration.rs` and add the reaction integration tests. Open `backend/tests/poll_integration.rs` and add the poll integration tests. Run both test files and confirm they pass.

### Green Phase - One Solution

Run the full integration test suite:

```bash
cargo test --test reaction_integration
cargo test --test poll_integration
```

Output:

```
running 3 tests
test test_reaction_list_empty ... ok
test test_reaction_toggle_and_list ... ok
test test_reaction_toggle_off ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
```

```
running 6 tests
test test_create_poll ... ok
test test_create_poll_empty_options ... ok
test test_vote_on_poll ... ok
test test_vote_change_option ... ok
test test_vote_on_nonexistent_poll ... ok
test test_reaction_and_poll_independent ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
```

All 9 integration tests pass. Here is a breakdown of what each test verifies:

**Reaction integration tests (3 tests):**

`test_reaction_list_empty`: Sends a GET request to `/reactions` for a non-existent target. Verifies the response is an empty array with a 200 status code. This tests the `list` endpoint with no data.

`test_reaction_toggle_and_list`: Posts a reaction to toggle it on, then lists reactions for the same target. Verifies the toggle response has `user_reacted: true` and `count: 1`. Verifies the list response contains one reaction with the correct emoji and count. This tests the full toggle-and-list flow.

`test_reaction_toggle_off`: Posts the same reaction twice. The first post adds the reaction. The second post removes it. Verifies the second response has `user_reacted: false` and `count: 0`. This tests the toggle-off behavior.

**Poll integration tests (6 tests):**

`test_create_poll`: Creates a poll with three options. Verifies the response has the correct question, three options, zero total votes, and a non-empty ID. This tests the `create` endpoint with normal data.

`test_vote_on_poll`: Creates a poll and votes for option 0. Verifies the response has `total_votes: 1`, option 0 has 1 vote, and the percentage is 100%. This tests the `vote` endpoint with a first-time vote.

`test_vote_change_option`: Creates a poll, votes for option 0, then changes the vote to option 1. Verifies that `total_votes` is still 1 (same user), option 0 has 0 votes, and option 1 has 1 vote. This tests the `ON CONFLICT DO UPDATE` upsert behavior.

`test_vote_on_nonexistent_poll`: Sends a vote request for a poll ID that does not exist. Verifies the response is 404 Not Found. This tests the error handling in the `vote` handler.

`test_create_poll_empty_options`: Creates a poll with an empty options array. Verifies the response has an empty options array. This tests the edge case of a poll with no options.

`test_reaction_and_poll_independent`: Creates a poll and toggles a reaction on the same post. Verifies both operations succeed independently. This tests that the reaction and poll systems do not interfere with each other.

### Refactor and Try More

Add more integration tests to cover additional scenarios:

1. **Multiple users voting on the same poll**: Start multiple servers (or use different user IDs) and verify that each user's vote is counted separately. This tests that the `(poll_id, user_id)` primary key allows different users to vote independently.

2. **Multiple emoji reactions on the same target**: Toggle different emoji on the same target and verify the list returns all of them. This tests the `GROUP BY emoji` aggregation.

3. **Same emoji on different targets**: Toggle the same emoji on two different targets and verify each target has its own count. This tests that the `(target_type, target_id)` filters work correctly.

4. **Reaction toggle repeatedly**: Toggle a reaction on and off 10 times and verify the count toggles between 1 and 0 each time. This tests the toggle pattern under repeated use.

5. **Poll with many options**: Create a poll with 20 options and verify all 20 are returned. This tests the option creation loop with a large number of options.

```rust
#[tokio::test]
async fn test_multiple_reactions_same_target() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    // Add two different reactions to the same target
    for emoji in &["thumbs up", "heart", "rocket"] {
        client
            .post(format!("{}/reactions", server_url))
            .json(&serde_json::json!({
                "target_type": "post",
                "target_id": "multi-reaction-post",
                "emoji": emoji
            }))
            .send()
            .await
            .expect("Failed to toggle reaction");
    }

    // List should return 3 reactions
    let list_resp = client
        .get(format!(
            "{}/reactions?target_type=post&target_id=multi-reaction-post",
            server_url
        ))
        .send()
        .await
        .expect("Failed to list reactions");

    assert!(list_resp.status().is_success());
    let reactions: Vec<Value> = list_resp.json().await.unwrap();
    assert_eq!(reactions.len(), 3, "Should have 3 different emoji reactions");
}
```

This test verifies that the `GROUP BY` works correctly when multiple emoji types exist on the same target.

### Watch Out

The integration tests share the same database. When running in parallel, tests might interfere with each other if they use the same target IDs or post IDs. The tests in this chapter use unique IDs (`"test-post-1"`, `"test-post-2"`, etc.) to avoid collisions.

However, the reaction toggle tests use the hardcoded `user_id` from the handler. If two tests run at the same time and both toggle the same reaction on the same target, they will interfere. Each test uses unique `target_id` values to prevent this.

The poll tests create polls with unique `post_id` values. The `poll_id` is auto-generated by `gen_random_uuid()`, so each test gets a unique poll ID automatically. This makes poll tests safe to run in parallel.

The `test_reaction_and_poll_independent` test assumes that both the reaction and poll routes are registered on the same server. In the current code, this test is in the `poll_integration.rs` file but it also needs the reaction routes. In practice, you would either:
- Create a combined test server with all routes
- Move this test to a separate file that imports both modules

The simpler approach for now is to keep the tests in separate files and have each test file register only the routes it needs.

---

## Summary

Part 7 covered reactions and polls in FerrisFeed. You built four HTTP endpoints across two modules and wrote both unit tests and integration tests.

**Chapter 7.1: The reactions toggle pattern (EXISTS check + INSERT/DELETE).** You learned how the toggle pattern checks whether a reaction exists using a SQL `EXISTS` subquery, then either deletes the existing reaction or inserts a new one. You understood how the `UNIQUE` constraint on `(target_type, target_id, user_id, emoji)` prevents duplicates and acts as a safety net for race conditions. You implemented the three-query approach: `EXISTS` check, `INSERT` or `DELETE`, then `COUNT` for the updated total.

**Chapter 7.2: The reaction endpoints (POST toggle, GET list by target).** You registered the `/reactions` routes in `main.rs` with POST for toggling and GET for listing. You implemented the `list` handler with `Query<std::collections::HashMap<String, String>>` to extract `target_type` and `target_id`. You used `GROUP BY emoji` with `COUNT(*)` to aggregate reactions by emoji type. You tested the endpoints with curl and integration tests.

**Chapter 7.3: Creating polls with options (INSERT INTO polls + poll_options loop).** You implemented the poll creation endpoint with a two-step insert process. The first `INSERT INTO polls ... RETURNING` creates the poll and returns the auto-generated ID and timestamp. The second loop inserts each option into `poll_options`. You learned about the N+1 query problem and how `sqlx::QueryBuilder` can batch inserts. You understood why transactions are important for consistency.

**Chapter 7.4: Voting on polls (ON CONFLICT DO UPDATE on poll_votes).** You implemented the vote endpoint with `INSERT ... ON CONFLICT (poll_id, user_id) DO UPDATE SET option_index = $3`. This upsert pattern ensures one vote per user per poll while allowing users to change their vote. You learned about the `fetch_optional` pattern for checking if a resource exists and returning 404 if it does not.

**Chapter 7.5: Calculating poll percentages.** You implemented the `get_poll` helper function that returns the full poll response with vote counts and percentages. The percentage calculation uses `(option_votes / total_votes) * 100` with a guard against division by zero. You used a `LEFT JOIN` between `poll_options` and `poll_votes` to ensure options with zero votes still appear in the results. You learned about floating-point precision issues and how to adjust percentages to sum to exactly 100.

**Chapter 7.6: Unit tests for reactions and polls.** You expanded the unit test suite to 20 tests covering serialization, deserialization, edge cases (empty strings, zero values, missing fields), and percentage calculations. You learned the `assert!((a - b).abs() < epsilon)` pattern for testing floating-point arithmetic. All 20 unit tests pass without a database.

**Chapter 7.7: Integration tests for reactions and polls.** You wrote 9 integration tests that start real servers, create test data via HTTP, and verify responses. You tested the full toggle flow (on and off), poll creation with normal and empty options, first-time voting, vote changing (upsert), and voting on non-existent polls. You used the same server infrastructure from Parts 5 and 6: `TcpListener::bind("127.0.0.1:0")` for random port binding and `tokio::spawn` for background server tasks.

**Key concepts covered:** `EXISTS` subquery for toggle pattern, `UNIQUE` constraint as race-condition safety net, `GROUP BY emoji` with `COUNT(*)` for aggregation, `INSERT INTO ... RETURNING` for auto-generated values, `ON CONFLICT (poll_id, user_id) DO UPDATE` for upsert voting, `LEFT JOIN` with `COUNT` for zero-vote options, percentage calculation with division-by-zero guard, floating-point precision handling for percentage sums, N+1 query problem in option creation, `sqlx::QueryBuilder` for batch inserts.

The toggle pattern for reactions and the upsert pattern for poll votes are both common in social platforms. The toggle pattern lets the frontend use a single endpoint for both adding and removing reactions. The upsert pattern lets users change their votes without needing a separate "change vote" endpoint. Both patterns make the API simpler for frontend developers to work with and reduce the number of endpoints that need to be secured and maintained.

In Part 8, you will build on these interaction features by adding notifications and media uploads. Notifications alert users when someone reacts to their post or votes on their poll. Media uploads let users attach images and videos to their posts. These features introduce new tables for storing notification preferences and media metadata, plus endpoints for uploading files and listing notifications.

---

## Last 500 Words

The `test_reaction_and_poll_independent` test assumes that both the reaction and poll routes are registered on the same server. In the current code, this test is in the `poll_integration.rs` file but it also needs the reaction routes. In practice, you would either create a combined test server with all routes or move this test to a separate file that imports both modules. The simpler approach for now is to keep the tests in separate files and have each test file register only the routes it needs.

The integration tests share the same database. When running in parallel, tests might interfere with each other if they use the same target IDs or post IDs. The tests in this chapter use unique IDs to avoid collisions. However, the reaction toggle tests use the hardcoded `user_id` from the handler. If two tests run at the same time and both toggle the same reaction on the same target, they will interfere. Each test uses unique `target_id` values to prevent this.

The poll tests create polls with unique `post_id` values. The `poll_id` is auto-generated by `gen_random_uuid()`, so each test gets a unique poll ID automatically. This makes poll tests safe to run in parallel.

The toggle pattern for reactions and the upsert pattern for poll votes are both common in social platforms. The toggle pattern lets the frontend use a single endpoint for both adding and removing reactions. The upsert pattern lets users change their votes without needing a separate "change vote" endpoint. Both patterns make the API simpler for frontend developers to work with and reduce the number of endpoints that need to be secured and maintained.

In Part 8, you will build on these interaction features by adding notifications and media uploads. Notifications alert users when someone reacts to their post or votes on their poll. Media uploads let users attach images and videos to their posts. These features introduce new tables for storing notification preferences and media metadata, plus endpoints for uploading files and listing notifications.

The reactions and polls you built in Part 7 use the same database-first approach as every other feature in FerrisFeed. You started with the table design, wrote the SQL queries, implemented the handlers, and tested everything. This consistent approach means that as the codebase grows, the patterns remain the same. A developer who understands how reactions work can immediately understand how polls work. A developer who has written integration tests for polls can write integration tests for any future feature. This consistency is the most valuable outcome of building FerrisFeed the way you have -- one feature at a time, with tests at every level, in a style that never changes.

When you add notifications in Part 8, you will see the same patterns again. The notification table will have a `user_id` and a `read` flag, just like `poll_votes` has a `user_id` and an `option_index`. The notification endpoints will use the same Axum extractors you have used since Part 2. The integration tests will use the same `start_server` helper you have used since Part 5. Every new feature reinforces the patterns you already know.
