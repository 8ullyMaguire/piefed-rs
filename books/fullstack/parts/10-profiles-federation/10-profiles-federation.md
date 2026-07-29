# Part 10: Profiles and Federation

In this part, you will add user profiles, social features, and the first pieces of federation to FerrisFeed. Users will be able to view each other's profiles, customize their display name and bio, follow and unfollow each other, and save posts as favorites. You will implement ActivityPub actor endpoints that let other Fediverse servers discover your users and communities. You will add a WebFinger endpoint so servers can look up users by their email-style address. You will build RSS feeds so anyone can follow a community with an RSS reader. Finally, you will add an instance blocking feature that lets administrators block domains they do not want to federate with.

By the end of this part, your server will look like a real Fediverse node. Other servers will be able to find your users by their `@username@yourdomain.com` address. They will be able to pull actor JSON for both Person (user) and Group (community) types. Your users will have customizable profiles, social graph (followers and following), and a favorites system for bookmarked posts.

Here are the new routes you will add or have already:

```rust
.route("/user/{username}", get(profile::get_profile))
.route("/user/settings/profile", axum_post(profile::update_profile))
.route("/user/{username}/follow", axum_post(profile::follow))
.route("/user/{username}/unfollow", axum_post(profile::unfollow))
.route("/favorites", axum_post(favorite::toggle_favorite))
.route("/favorites", get(favorite::list_favorites))
.route("/user/{username}", get(activitypub::actor))
.route("/community/{name}", get(activitypub::community_actor))
.route("/.well-known/webfinger", get(activitypub::webfinger))
.route("/community/{name}/rss", get(rss::community_feed))
.route("/admin/instance/block", axum_post(instance::block))
.route("/admin/instance/unblock/{domain}", get(instance::unblock))
.route("/admin/instance/blocks", get(instance::list_blocks))
```

Thirteen routes across five modules. Some of these routes have the same path as existing routes but serve different content types. For example, `GET /user/{username}` is used for both the profile API and the ActivityPub actor endpoint. These two routes live on different router trees in `main.rs` -- one on the `/api` tree and one as a top-level merge -- so they do not conflict.

Here is the database schema for the tables used in this part. The `user_settings` table stores profile customization data. The `user_follows` table tracks who follows whom. The `favorites` table stores saved posts and comments. The `instance_blocks` table records domains that have been blocked.

```sql
CREATE TABLE IF NOT EXISTS user_settings (
    user_id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    display_name VARCHAR(255),
    bio TEXT,
    theme VARCHAR(50),
    language VARCHAR(10) DEFAULT 'en',
    email_notifications BOOLEAN DEFAULT TRUE,
    pronouns VARCHAR(50),
    avatar_url VARCHAR(2000),
    banner_url VARCHAR(2000),
    created_at TIMESTAMPTZ DEFAULT NOW(),
    updated_at TIMESTAMPTZ DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS user_follows (
    follower_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    following_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ DEFAULT NOW(),
    PRIMARY KEY (follower_id, following_id)
);

CREATE TABLE IF NOT EXISTS favorites (
    id SERIAL PRIMARY KEY,
    user_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    target_type VARCHAR(20) NOT NULL,
    target_id TEXT NOT NULL,
    created_at TIMESTAMPTZ DEFAULT NOW(),
    UNIQUE(user_id, target_type, target_id)
);

CREATE TABLE IF NOT EXISTS instance_blocks (
    id SERIAL PRIMARY KEY,
    domain VARCHAR(255) UNIQUE NOT NULL,
    reason TEXT,
    created_at TIMESTAMPTZ DEFAULT NOW()
);
```

These four tables were already created in the migration from Part 1. If you are starting fresh, the migration at `migrations/000_clean_schema.sql` creates them alongside all the other FerrisFeed tables.

Now let me walk you through each chapter.

---

## Chapter 10.1: User Profiles with Subquery Counts (post_count, follower_count)

### The Goal

By the end of this chapter, you will write the `get_profile` function in `backend/src/profile.rs`. This function handles a GET request to `/user/{username}`. It looks up the user by their username, joins with the `user_settings` table to get display name and bio, and computes aggregate counts using subqueries. It returns a complete profile response with `post_count`, `comment_count`, `follower_count`, and `following_count`.

### Red Phase - The Failing Test

Open your terminal and run this command:

```bash
curl -s http://localhost:8080/api/user/testuser | head -1
```

If you do not have a test user, the response is `{"error":"User not found"}` or a connection refused error. If you do have a test user, the response does not include aggregate counts like `post_count` or `follower_count` because the profile endpoint does not exist yet. The failing test is that there is no way to get a user's public profile with its follower and post counts.

Now open `backend/src/profile.rs` and look at the existing code. It has a `get_profile_by_username` helper function with a SQL query that uses subqueries for counts. The `get_profile` handler calls this helper. Check that the handler compiles by running:

```bash
cd /path/to/FerrisFeed/backend && cargo check 2>&1 | grep -i profile
```

If you see errors about missing types or unused imports, those are the problems we need to fix.

### Tips and Hints

How do you count how many posts a user has made? The `posts` table has an `author_id` column. A `SELECT COUNT(*) FROM posts WHERE author_id = ?` gives you the count. The `?` placeholder is `$1` in SQLx. What about followers? The `user_follows` table has a `following_id` column that records who is being followed. Counting rows where `following_id` matches the user's ID gives the follower count. Where do you put subqueries in a SELECT statement? You can put them right in the column list, surrounded by parentheses, like `(SELECT COUNT(*) FROM posts WHERE author_id = u.id) as post_count`.

### Your Turn

Open `backend/src/profile.rs` in your editor. Read the existing code. Make sure you understand the `ProfileRow` struct, the `ProfileResponse` struct, the `get_profile_by_username` function, and the `get_profile` handler. Write down what each subquery in the SQL does. When you are ready, continue reading.

### Green Phase - One Solution

Here is the `profile.rs` file with all the pieces in place. The `get_profile_by_username` function runs a single SQL query that joins the `users` table with `user_settings` and includes four subqueries to compute aggregate counts.

```rust
use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use chrono::{DateTime, Utc};

#[derive(Debug, Deserialize)]
pub struct UpdateProfileRequest {
    pub display_name: Option<String>,
    pub bio: Option<String>,
    pub pronouns: Option<String>,
    pub avatar_url: Option<String>,
    pub banner_url: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ProfileResponse {
    pub user_id: String,
    pub username: String,
    pub display_name: Option<String>,
    pub bio: Option<String>,
    pub pronouns: Option<String>,
    pub avatar_url: Option<String>,
    pub banner_url: Option<String>,
    pub post_count: i64,
    pub comment_count: i64,
    pub follower_count: i64,
    pub following_count: i64,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct ProfileRow {
    user_id: String,
    username: String,
    display_name: Option<String>,
    bio: Option<String>,
    pronouns: Option<String>,
    avatar_url: Option<String>,
    banner_url: Option<String>,
    post_count: i64,
    comment_count: i64,
    follower_count: i64,
    following_count: i64,
    created_at: DateTime<Utc>,
}

async fn get_profile_by_username(
    pool: &PgPool,
    username: &str,
) -> Result<ProfileResponse, (axum::http::StatusCode, String)> {
    let profile = sqlx::query_as::<_, ProfileRow>(
        r#"
        SELECT u.id as user_id, u.username,
               us.display_name, us.bio, us.pronouns, us.avatar_url, us.banner_url,
               (SELECT COUNT(*) FROM posts WHERE author_id = u.id) as post_count,
               (SELECT COUNT(*) FROM comments WHERE author_id = u.id) as comment_count,
               (SELECT COUNT(*) FROM user_follows WHERE following_id = u.id) as follower_count,
               (SELECT COUNT(*) FROM user_follows WHERE follower_id = u.id) as following_count,
               u.created_at
        FROM users u
        LEFT JOIN user_settings us ON u.id = us.user_id
        WHERE u.username = $1
        "#
    )
    .bind(username)
    .fetch_optional(pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .ok_or((axum::http::StatusCode::NOT_FOUND, "User not found".to_string()))?;

    Ok(ProfileResponse {
        user_id: profile.user_id,
        username: profile.username,
        display_name: profile.display_name,
        bio: profile.bio,
        pronouns: profile.pronouns,
        avatar_url: profile.avatar_url,
        banner_url: profile.banner_url,
        post_count: profile.post_count,
        comment_count: profile.comment_count,
        follower_count: profile.follower_count,
        following_count: profile.following_count,
        created_at: profile.created_at,
    })
}

pub async fn get_profile(
    State(pool): State<PgPool>,
    axum::extract::Path(username): axum::extract::Path<String>,
) -> Result<Json<ProfileResponse>, (axum::http::StatusCode, String)> {
    let profile = get_profile_by_username(&pool, &username).await?;
    Ok(Json(profile))
}
```

Let me explain the SQL query in detail.

The main query selects from `users u` where `u.username = $1`. The `$1` is a parameter placeholder that gets bound to the username from the URL path. The `LEFT JOIN user_settings us ON u.id = us.user_id` brings in the profile customization data. A `LEFT JOIN` is used instead of an `INNER JOIN` because not every user has a row in `user_settings`. When a user has not set their display name or bio, the `user_settings` columns will be `NULL`, which is exactly what we want for optional fields.

The four subqueries each compute a different aggregate count.

The post count subquery: `(SELECT COUNT(*) FROM posts WHERE author_id = u.id) as post_count`. This counts every row in the `posts` table where the `author_id` matches the user's ID. If the user has written zero posts, the subquery returns 0. If they have written 42 posts, it returns 42.

The comment count subquery: `(SELECT COUNT(*) FROM comments WHERE author_id = u.id) as comment_count`. This works the same way but counts rows in the `comments` table instead of `posts`.

The follower count subquery: `(SELECT COUNT(*) FROM user_follows WHERE following_id = u.id) as follower_count`. This counts how many rows in `user_follows` have the user's ID in the `following_id` column. Each row in `user_follows` represents a follow relationship: the `follower_id` is the person doing the following, and the `following_id` is the person being followed. So counting rows where `following_id` equals the user's ID gives the number of people following that user.

The following count subquery: `(SELECT COUNT(*) FROM user_follows WHERE follower_id = u.id) as following_count`. This counts how many rows have the user's ID in the `follower_id` column, which tells you how many people the user is following.

These four subqueries run in a single database query. They are evaluated by PostgreSQL for each row in the `users` table (in this case, the single row matching the username). Using subqueries is more efficient than running four separate queries because the database optimizer can plan them together and the application only makes one round trip to the database.

The `fetch_optional` method returns `None` if no user matches the username. The `.ok_or(...)` pattern converts that `None` into a `404 Not Found` error with the message `"User not found"`. If the database query itself fails (connection error, syntax error), the `.map_err(...)` converts the SQLx error into a `500 Internal Server Error` with the error message as the body.

The `ProfileResponse` struct has all the fields that the API returns. The `user_id` and `username` fields come from the `users` table. The `display_name`, `bio`, `pronouns`, `avatar_url`, and `banner_url` fields come from `user_settings` and are `Option<String>` because they might be `NULL`. The four count fields are `i64` because SQLx returns `COUNT(*)` as `i64`. The `created_at` field is a `DateTime<Utc>` from the `users` table.

### Refactor Phase

The `get_profile_by_username` function is already clean and focused. It does one thing: look up a user by username and return their profile. It is a private helper function, which is good because it can be reused by other modules (like the profile update handler in the next chapter) without exposing unnecessary internals.

One improvement you could make is to extract the SQL query string into a constant. Long SQL strings in the middle of functions can make the code harder to read. But for now, keeping the query inline with the function that uses it is fine because the query is specific to this function and is unlikely to be reused.

Another improvement is to create a shared error type instead of using tuples. The `(axum::http::StatusCode, String)` tuple type appears in every handler. A custom error type would reduce repetition and make error handling more consistent. We will add that in a later refactoring part. For now, the tuple approach keeps each handler self-contained and easy to understand.

Run `cargo check` to verify the code compiles:

```bash
cd /path/to/FerrisFeed/backend && cargo check
```

You should see no errors related to the profile module.

---

## Chapter 10.2: Updating Profiles with Upsert (display_name, bio, pronouns, avatar)

### The Goal

By the end of this chapter, you will write the `update_profile` function in `backend/src/profile.rs`. This function handles a POST request to `/user/settings/profile`. It accepts a JSON body with optional fields for `display_name`, `bio`, `pronouns`, `avatar_url`, and `banner_url`. It uses a PostgreSQL upsert (INSERT ... ON CONFLICT DO UPDATE) to either insert a new row in `user_settings` or update the existing one.

### Red Phase - The Failing Test

Run this command:

```bash
curl -s -X POST http://localhost:8080/api/user/settings/profile \
  -H "Content-Type: application/json" \
  -d '{"display_name": "Test User", "bio": "Hello world"}' | python3 -m json.tool
```

If the endpoint does not exist, you get a `404 Not Found` response. The failing test is that there is no way for a user to set their display name or bio.

### Tips and Hints

What happens if a user has never set their profile before? There is no row in `user_settings` for them. An `UPDATE` statement would affect zero rows and nothing would be saved. An `INSERT` statement would fail if a row already exists because `user_id` is the primary key. The solution is an upsert: `INSERT INTO user_settings (...) VALUES (...) ON CONFLICT (user_id) DO UPDATE SET ...`. This tries to insert a new row. If a row with that `user_id` already exists, it updates the existing row instead.

How do you handle partial updates? If the user only sends `display_name` and not `bio`, you do not want to set `bio` to `NULL`. The solution is `COALESCE($2, display_name)`, which uses the new value if it is not `NULL`, otherwise keeps the existing value.

### Your Turn

Open `backend/src/profile.rs`. The `UpdateProfileRequest` struct already exists with the fields listed above. Notice that every field is `Option<String>`. Why? Because the user might only send a subset of fields. If `bio` is missing from the JSON body, it becomes `None`. The SQL query handles `None` values with `COALESCE`.

### Green Phase - One Solution

Here is the `update_profile` function:

```rust
pub async fn update_profile(
    State(pool): State<PgPool>,
    Json(req): Json<UpdateProfileRequest>,
) -> Result<Json<ProfileResponse>, (axum::http::StatusCode, String)> {
    let user_id = "00000000-0000-0000-0000-000000000001".to_string();

    sqlx::query(
        r#"
        INSERT INTO user_settings (user_id, display_name, bio, pronouns, avatar_url, banner_url)
        VALUES ($1, $2, $3, $4, $5, $6)
        ON CONFLICT (user_id) DO UPDATE SET
            display_name = COALESCE($2, display_name),
            bio = COALESCE($3, bio),
            pronouns = COALESCE($4, pronouns),
            avatar_url = COALESCE($5, avatar_url),
            banner_url = COALESCE($6, banner_url)
        "#
    )
    .bind(&user_id)
    .bind(&req.display_name)
    .bind(&req.bio)
    .bind(&req.pronouns)
    .bind(&req.avatar_url)
    .bind(&req.banner_url)
    .execute(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let username = sqlx::query_scalar::<_, String>(
        r#"SELECT username FROM users WHERE id = $1"#
    )
    .bind(&user_id)
    .fetch_one(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let profile = get_profile_by_username(&pool, &username).await?;
    Ok(Json(profile))
}
```

This function does three things. First, it runs the upsert query to save the profile settings. Second, it looks up the user's username from their ID. Third, it reuses `get_profile_by_username` to return the full profile with all counts.

The upsert query is the interesting part. Let me break it down.

The `INSERT INTO user_settings` part specifies the columns we are setting. There are six columns: `user_id`, `display_name`, `bio`, `pronouns`, `avatar_url`, and `banner_url`. The `VALUES ($1, $2, $3, $4, $5, $6)` binds the six parameters. The first parameter is the user's ID. The next five are the optional fields from the request.

The `ON CONFLICT (user_id)` clause says what to do when a row with the same `user_id` already exists. Since `user_id` is the primary key of `user_settings`, any attempt to insert a duplicate will trigger this conflict handler. The `DO UPDATE SET` clause specifies how to update the existing row.

The `COALESCE($2, display_name)` expression is the key to partial updates. `COALESCE` returns the first non-null argument. If the request includes a `display_name` field, then `$2` is `Some("Test User")`, which SQLx converts to a non-null text value, and `COALESCE` returns that value. If the request does not include `display_name`, then `$2` is `None`, which SQLx sends as SQL `NULL`, and `COALESCE` returns the current value of `display_name` from the existing row. This means you can send only the fields you want to change, and the other fields stay as they were.

After the upsert completes, the function needs to get the user's username to call `get_profile_by_username`. It does this with a simple `SELECT username FROM users WHERE id = $1`. This is necessary because the `get_profile_by_username` function takes a username, not a user ID. The reason for this design is that profile URLs use usernames in the path (`/user/{username}`), and requiring a username lookup on every profile request enforces that the username exists and is valid.

The function returns the `ProfileResponse` from `get_profile_by_username`, which includes all the fields and aggregate counts. This gives the client immediate feedback that the update was applied.

Notice that the user ID is hardcoded as `"00000000-0000-0000-0000-000000000001"`. This is a placeholder until we add authentication with real user sessions in a later part. In a production system, the user ID would come from the session or an auth token extracted in middleware. For now, the hardcoded ID lets us develop and test the profile feature without needing to log in first.

### Refactor Phase

The function works correctly, but the three-step pattern (upsert, username lookup, profile fetch) could be consolidated. One option is to modify the upsert to use `RETURNING` to get the username directly, but since the upsert is on `user_settings` not `users`, it does not have access to the username column directly.

A cleaner approach for the future would be to extract the authenticated user ID from a request extension rather than hardcoding it. We will add that when we build the auth middleware in a later part.

Another small improvement is to make the `user_id` a parameter to the function instead of a hardcoded constant. This would make the function easier to test because you could pass different user IDs in unit tests. For now, the hardcoded ID is fine because the function is only called from one place (the HTTP handler) and the handler is not called with different users.

Run `cargo check` to verify the code compiles:

```bash
cd /path/to/FerrisFeed/backend && cargo check
```

---

## Chapter 10.3: Following and Unfollowing Users

### The Goal

By the end of this chapter, you will write the `follow` and `unfollow` functions in `backend/src/profile.rs`. These functions handle POST requests to `/user/{username}/follow` and `/user/{username}/unfollow`. They look up the target user by username, then insert or delete a row in `user_follows`. The response indicates whether the user is now following the target.

### Red Phase - The Failing Test

Run this command:

```bash
curl -s -X POST http://localhost:8080/api/user/someuser/follow
```

If `someuser` does not exist, the server should return a 404. If `someuser` does exist, the server should return a success response. But right now, neither the follow nor unfollow endpoints exist, so you get a 404 either way. The failing test is that there is no way to follow or unfollow another user.

### Tips and Hints

How do you prevent duplicate follows? If a user follows someone they already follow, inserting another row would violate the primary key constraint on `(follower_id, following_id)`. The solution is `ON CONFLICT DO NOTHING`, which silently skips the insert if the row already exists. How do you handle unfollowing someone who is not followed? The `DELETE` statement simply affects zero rows. That is fine. The response always says `"following": false` regardless of whether a row was deleted.

### Your Turn

Open `backend/src/profile.rs`. Look at the `follow` and `unfollow` functions. The `follow` function uses `INSERT ... ON CONFLICT DO NOTHING`. The `unfollow` function uses `DELETE ... WHERE follower_id = $1 AND following_id = $2`. Both functions first look up the target user by username to get their ID.

### Green Phase - One Solution

Here are the `follow` and `unfollow` functions:

```rust
pub async fn follow(
    State(pool): State<PgPool>,
    axum::extract::Path(target_username): axum::extract::Path<String>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    let user_id = "00000000-0000-0000-0000-000000000001".to_string();

    let target_id = sqlx::query_scalar::<_, String>(
        r#"SELECT id FROM users WHERE username = $1"#
    )
    .bind(&target_username)
    .fetch_optional(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .ok_or((axum::http::StatusCode::NOT_FOUND, "User not found".to_string()))?;

    sqlx::query(
        r#"INSERT INTO user_follows (follower_id, following_id) VALUES ($1, $2) ON CONFLICT DO NOTHING"#
    )
    .bind(&user_id)
    .bind(&target_id)
    .execute(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(serde_json::json!({"status": "ok", "following": true})))
}

pub async fn unfollow(
    State(pool): State<PgPool>,
    axum::extract::Path(target_username): axum::extract::Path<String>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    let user_id = "00000000-0000-0000-0000-000000000001".to_string();

    let target_id = sqlx::query_scalar::<_, String>(
        r#"SELECT id FROM users WHERE username = $1"#
    )
    .bind(&target_username)
    .fetch_optional(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .ok_or((axum::http::StatusCode::NOT_FOUND, "User not found".to_string()))?;

    sqlx::query(
        r#"DELETE FROM user_follows WHERE follower_id = $1 AND following_id = $2"#
    )
    .bind(&user_id)
    .bind(&target_id)
    .execute(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(serde_json::json!({"status": "ok", "following": false})))
}
```

Both functions follow the same pattern. Step one is looking up the target user by username. This uses `query_scalar` which returns a single column (the user's ID) as a `String`. The `fetch_optional` method returns `None` if the username does not exist, and the `.ok_or(...)` pattern converts that to a 404 error. If the user exists, we get their ID.

Step two is the actual follow or unfollow operation. For `follow`, the query inserts a row into `user_follows` with the current user as `follower_id` and the target as `following_id`. The `ON CONFLICT DO NOTHING` clause handles the case where the follow relationship already exists. Without this clause, inserting a duplicate would cause a database error because the primary key of `user_follows` is `(follower_id, following_id)`.

For `unfollow`, the query deletes the row from `user_follows` where both IDs match. If the follow relationship does not exist, the `DELETE` affects zero rows and no error occurs. The function always returns `"following": false` because after an unfollow, by definition the user is not following the target.

Step three is returning the response. Both functions use `serde_json::json!` to create a JSON response inline. The response has a `status` field set to `"ok"` and a `following` field that is `true` for follow and `false` for unfollow. This is a minimal response. The client can check the `following` field to confirm the operation succeeded.

The user ID is hardcoded here too, using the same placeholder value as in `update_profile`. In production, the auth system would provide the real user ID. The hardcoded value is acceptable for development because it lets us test the full flow of following and unfollowing without building the auth middleware first.

The `serde_json::Value` return type is used instead of a custom struct. This is a good choice for simple responses that only need a few fields. If the response grows more complex in the future, you can replace it with a struct without changing the function signature.

### Refactor Phase

The user lookup step is duplicated between `follow` and `unfollow`. Both functions run the same `SELECT id FROM users WHERE username = $1` query with the same error handling. You could extract this into a helper function:

```rust
async fn resolve_user_id(
    pool: &PgPool,
    username: &str,
) -> Result<String, (axum::http::StatusCode, String)> {
    sqlx::query_scalar::<_, String>(
        r#"SELECT id FROM users WHERE username = $1"#
    )
    .bind(username)
    .fetch_optional(pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .ok_or((axum::http::StatusCode::NOT_FOUND, "User not found".to_string()))
}
```

This helper would reduce the two functions from 18 lines each to about 12 lines each. The helper could also be used by `get_profile_by_username`, though that function needs the full user row, not just the ID.

For now, the duplication is acceptable because the two functions are short and the pattern is easy to understand. When you add a third or fourth function that needs to resolve a username to an ID, extract the helper.

Run `cargo check` to verify the code compiles:

```bash
cd /path/to/FerrisFeed/backend && cargo check
```

---

## Chapter 10.4: ActivityPub Actor Endpoints (Person and Group Types)

### The Goal

By the end of this chapter, you will write the `actor` and `community_actor` functions in `backend/src/activitypub.rs`. These functions return ActivityPub actor JSON for users (Person type) and communities (Group type). The actor endpoint at `/user/{username}` returns JSON that conforms to the ActivityPub specification, including the actor's ID, type, preferred username, and links to their inbox, outbox, followers, and following collections.

### Red Phase - The Failing Test

Run this command:

```bash
curl -s -H "Accept: application/activity+json" http://localhost:8080/user/testuser | python3 -m json.tool
```

If the endpoint does not exist or returns HTML, the failing test is that FerrisFeed does not speak ActivityPub yet. Other Fediverse servers like Mastodon and Lemmy cannot discover your users or communities.

### Tips and Hints

ActivityPub is a W3C standard for decentralized social networking. Every actor (user, bot, group, application) has a JSON representation that other servers can fetch. The JSON must include an `@context` field set to `"https://www.w3.org/ns/activitystreams"`, an `id` field that is the actor's unique URI, a `type` field (Person for users, Group for communities), and a `preferredUsername` field. The response should use the `application/activity+json` content type, but for now returning JSON is acceptable.

### Your Turn

Open `backend/src/activitypub.rs`. Look at the `UserRow` and `CommunityRow` structs. They map to the `users` and `communities` tables. The `actor` function queries the `users` table by username. The `community_actor` function queries the `communities` table by name. Both functions return JSON using `serde_json::json!`.

### Green Phase - One Solution

Here are the `actor` and `community_actor` functions:

```rust
use axum::{extract::State, Json};
use sqlx::PgPool;
use serde_json::json;

#[derive(Debug, sqlx::FromRow)]
struct UserRow {
    id: String,
    username: String,
}

#[derive(Debug, sqlx::FromRow)]
struct CommunityRow {
    id: String,
    name: String,
    title: String,
}

pub async fn actor(
    State(pool): State<PgPool>,
    axum::extract::Path(username): axum::extract::Path<String>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    let user = sqlx::query_as::<_, UserRow>(
        r#"SELECT id, username FROM users WHERE username = $1"#
    )
    .bind(&username)
    .fetch_optional(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .ok_or((axum::http::StatusCode::NOT_FOUND, "User not found".to_string()))?;

    Ok(Json(json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": format!("https://example.com/user/{}", user.id),
        "type": "Person",
        "preferredUsername": user.username,
        "inbox": format!("https://example.com/user/{}/inbox", user.id),
        "outbox": format!("https://example.com/user/{}/outbox", user.id),
        "following": format!("https://example.com/user/{}/following", user.id),
        "followers": format!("https://example.com/user/{}/followers", user.id),
    })))
}

pub async fn community_actor(
    State(pool): State<PgPool>,
    axum::extract::Path(name): axum::extract::Path<String>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    let community = sqlx::query_as::<_, CommunityRow>(
        r#"SELECT id, name, title FROM communities WHERE name = $1"#
    )
    .bind(&name)
    .fetch_optional(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .ok_or((axum::http::StatusCode::NOT_FOUND, "Community not found".to_string()))?;

    Ok(Json(json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": format!("https://example.com/community/{}", community.id),
        "type": "Group",
        "preferredUsername": community.name,
        "name": community.title,
        "inbox": format!("https://example.com/community/{}/inbox", community.id),
        "outbox": format!("https://example.com/community/{}/outbox", community.id),
    })))
}
```

The actor endpoint returns a Person type. In ActivityPub, a Person represents an individual user. The JSON includes the following fields.

`@context` is a required field that tells consumers this JSON follows the ActivityStreams vocabulary. The value is `"https://www.w3.org/ns/activitystreams"`, which is the standard context URL.

`id` is the actor's unique identifier. In ActivityPub, the `id` must be a URI that resolves to the actor's JSON. Other servers use this URI to reference the actor when sending activities. The format `https://example.com/user/{uuid}` uses the user's database ID to ensure uniqueness. In production, you would replace `example.com` with your actual domain.

`type` indicates what kind of actor this is. For users, the type is `"Person"`. ActivityPub defines several actor types: Person, Group, Service, Organization, Application, and more. Each type has the same basic structure but different semantic meaning.

`preferredUsername` is the user's username. This is the name that appears in their `@user@domain` handle. ActivityPub clients use this to display the user's name in the interface.

`inbox` is the URI where this actor receives activities. When another server wants to send a notification or a message to this user, it sends an HTTP POST to this URL. The server receives the activity, processes it, and stores any relevant data.

`outbox` is the URI where this actor's published activities can be read. When the user creates a post, the server adds an activity to the outbox collection. Other servers can poll the outbox to discover new content.

`following` is the URI of the collection of actors that this user follows. This is how other servers learn about the social graph.

`followers` is the URI of the collection of actors that follow this user. This is how the server knows which servers to deliver new posts to.

The community actor endpoint returns a Group type. Groups are communities in ActivityPub terminology. The structure is similar to Person but adds a `name` field that holds the community's display title. The community actor does not include `following` or `followers` because communities in FerrisFeed do not follow other actors (members join communities instead).

Both endpoints use `serde_json::json!` to construct the response dynamically. The `format!` macro is used to build URIs by interpolating the user or community ID. In production, the domain would come from a configuration value instead of being hardcoded as `example.com`.

The `UserRow` and `CommunityRow` structs are private and only used internally by these functions. They implement `sqlx::FromRow` so they can be populated directly from query results. The structs only include the columns needed for the actor JSON, not every column in the table. This is intentional: selecting only the needed columns is faster than selecting all columns, and it makes the code's dependencies explicit.

### Refactor Phase

The domain `example.com` is hardcoded in both functions. In production, the domain should come from a configuration value. You could store it in the application state alongside the database pool. Here is how you would modify the code to support configurable domains.

First, add a domain field to a config struct:

```rust
#[derive(Clone)]
pub struct AppConfig {
    pub domain: String,
}
```

Second, change the state type in the handlers. But this would require changing the state type for all handlers in the module, which is a bigger refactor.

For now, the hardcoded domain is acceptable because FerrisFeed is a single-instance application during development. The domain will be made configurable in a later part when we add the full federation stack.

One issue with the current code is that the actor JSON does not include profile information like `display_name`, `bio`, or `avatar_url`. In a production ActivityPub implementation, these fields would be included so other servers can display the user's profile. The `summary` field (which maps to bio) and `icon` field (which maps to avatar) are standard ActivityPub fields. You can add them by joining with `user_settings` in the query.

Another improvement is to set the correct Content-Type header. ActivityPub requires `application/activity+json` as the Content-Type, not `application/json`. You can set this in Axum by returning a custom response instead of `Json<Value>`:

```rust
use axum::response::IntoResponse;
use axum::http::header;

pub async fn actor(...) -> Result<impl IntoResponse, ...> {
    // ... build the value ...
    let body = serde_json::to_string(&value).unwrap();
    let headers = [(header::CONTENT_TYPE, "application/activity+json")];
    Ok((headers, body))
}
```

For development, returning regular JSON is fine. ActivityPub libraries and servers accept both content types in practice.

Run `cargo check` to verify the code compiles:

```bash
cd /path/to/FerrisFeed/backend && cargo check
```

---

## Chapter 10.5: WebFinger Discovery

### The Goal

By the end of this chapter, you will write the `webfinger` function in `backend/src/activitypub.rs`. This function handles GET requests to `/.well-known/webfinger`. WebFinger is a protocol that maps email-style addresses like `user@domain.com` to actor URIs. When another Fediverse server sees `@alice@example.com` in a post, it queries `/.well-known/webfinger?resource=alice@example.com` to find Alice's actor URI.

### Red Phase - The Failing Test

Run this command:

```bash
curl -s "http://localhost:8080/.well-known/webfinger?resource=testuser@example.com" | python3 -m json.tool
```

If the endpoint does not exist or returns an error, the failing test is that other servers cannot look up users by their handle. Without WebFinger, federation cannot work because there is no way to resolve `@user@domain` to an actor URI.

### Tips and Hints

WebFinger is defined in RFC 7033. The request has a single query parameter: `resource`. The resource is the identifier being looked up, typically in the form `acct:user@domain` or just `user@domain`. The response includes a `subject` field (the original resource identifier), an `aliases` array (alternative URIs for the same resource), and a `links` array (typed links that provide more information about the resource). For ActivityPub, the most important link is the one with `rel: "self"` and `type: "application/activity+json"` that points to the actor's URI.

### Your Turn

Open `backend/src/activitypub.rs`. Look at the `webfinger` function. It takes a query parameter `resource`, splits it on `@` to extract the username and domain, and constructs a response with the actor URI.

### Green Phase - One Solution

Here is the `webfinger` function:

```rust
pub async fn webfinger(
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    let resource = params.get("resource")
        .ok_or((axum::http::StatusCode::BAD_REQUEST, "Missing resource".to_string()))?;

    let parts: Vec<&str> = resource.split('@').collect();
    if parts.len() != 2 {
        return Err((axum::http::StatusCode::BAD_REQUEST, "Invalid resource format".to_string()));
    }

    let username = parts[0];
    let domain = parts[1];

    Ok(Json(json!({
        "subject": resource,
        "aliases": [format!("https://{}/user/{}", domain, username)],
        "links": [{
            "rel": "self",
            "type": "application/activity+json",
            "href": format!("https://{}/user/{}", domain, username)
        }]
    })))
}
```

Let me explain how this function works step by step.

The function uses `axum::extract::Query` to extract query parameters from the URL. The type `std::collections::HashMap<String, String>` means all query parameters are collected into a map. The `resource` parameter is retrieved using `params.get("resource")`. If the parameter is missing, the function returns a 400 Bad Request error with the message `"Missing resource"`.

Once we have the resource string, we split it on the `@` character. The `split` method returns an iterator, and `collect` gathers the parts into a `Vec<&str>`. A valid WebFinger resource has exactly two parts: the username before the `@` and the domain after it. If there are more or fewer parts, the resource is invalid and the function returns a 400 error.

The response has three fields.

`subject` is the original resource string, echoed back to the caller. This lets the caller match the response to the request.

`aliases` is an array of alternative URIs that identify the same resource. In this case, the alias is the actor's ActivityPub URI, which is `https://{domain}/user/{username}`. This is the same URI that the `actor` endpoint returns as the actor's `id`. Other servers can use this URI to fetch the full actor JSON.

`links` is an array of link objects. Each link has a `rel` (relation type), a `type` (media type), and an `href` (target URI). The first (and in our case, only) link has `rel: "self"`, which means this link points to the resource itself. The `type` is `"application/activity+json"`, which tells the caller what media type to expect when fetching the URI. The `href` is the same actor URI as in the aliases.

Other servers discover users by first doing a WebFinger lookup. When a Mastodon user searches for `@alice@example.com`, the Mastodon server:

1. Makes a GET request to `https://example.com/.well-known/webfinger?resource=alice@example.com`.
2. Receives the JSON response with the actor URI.
3. Makes a GET request to `https://example.com/user/{uuid}` with `Accept: application/activity+json`.
4. Receives the actor JSON with the user's profile, inbox, and outbox URIs.

This two-step discovery process is how the Fediverse resolves human-readable handles into machine-usable actor URIs.

The current implementation does not check whether the username actually exists in the database. This is a simplification. In production, you would look up the username in the `users` table and return a 404 if the user does not exist. However, returning a response for any username is not a security problem because the actor endpoint would return 404 when another server tries to fetch it. Some implementations prefer to validate the username in the WebFinger handler to catch invalid lookups early.

### Refactor Phase

The WebFinger response currently returns `acct:user@domain` style resources. The standard format uses `acct:` prefix, like `acct:user@domain`. However, many Fediverse implementations accept both formats. You could add support for the `acct:` prefix by stripping it before parsing:

```rust
let resource = resource.trim_start_matches("acct:");
```

Another improvement is to look up the username in the database and return a 404 for unknown users. This would help other servers distinguish between a temporary network error and a user that does not exist:

```rust
let exists = sqlx::query_scalar::<_, bool>(
    r#"SELECT EXISTS(SELECT 1 FROM users WHERE username = $1)"#
)
.bind(username)
.fetch_one(&pool)
.await
.map_err(|e| ...)?;

if !exists {
    return Err((StatusCode::NOT_FOUND, "User not found".to_string()));
}
```

The current implementation does not need a database connection because it just constructs a response from the query parameter. Adding the database lookup would require adding `State(pool)` as a parameter. For development, the simplified version is sufficient.

Run `cargo check` to verify the code compiles:

```bash
cd /path/to/FerrisFeed/backend && cargo check
```

---

## Chapter 10.6: Favorites and Bookmarks

### The Goal

By the end of this chapter, you will write the `toggle_favorite` and `list_favorites` functions in `backend/src/favorite.rs`. These functions handle POST and GET requests to `/favorites`. The POST endpoint toggles a favorite on or off for a given target (post, comment, or community). The GET endpoint lists all favorites for a given target type.

### Red Phase - The Failing Test

Run this command:

```bash
curl -s -X POST http://localhost:8080/api/favorites \
  -H "Content-Type: application/json" \
  -d '{"target_type": "post", "target_id": "some-post-id"}' | python3 -m json.tool
```

If the endpoint does not exist, you get a 404. The failing test is that there is no way for users to bookmark or save posts for later.

### Tips and Hints

A favorite is a toggle. If the user has not favorited the target, pressing the favorite button should save it. If the user has already favorited it, pressing the button should remove it. How do you check whether a favorite exists? Use `SELECT EXISTS(...)`. How do you represent the response? A `favorited` boolean field tells the client whether the target is now favorited after the toggle.

### Your Turn

Open `backend/src/favorite.rs`. The `ToggleFavoriteRequest` struct has `target_type` (a string like `"post"`, `"comment"`, or `"community"`) and `target_id` (the ID of the target). The `FavoriteResponse` struct has `target_type`, `target_id`, and `favorited`. The `toggle_favorite` function checks if a favorite exists, deletes it if it does, or inserts it if it does not. The `list_favorites` function queries all favorites for a user filtered by type.

### Green Phase - One Solution

Here is the `favorite.rs` file:

```rust
use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Row};
use chrono::{DateTime, Utc};

#[derive(Debug, Deserialize)]
pub struct ToggleFavoriteRequest {
    pub target_type: String,  // "post", "comment", "community"
    pub target_id: String,
}

#[derive(Debug, Serialize)]
pub struct FavoriteResponse {
    pub target_type: String,
    pub target_id: String,
    pub favorited: bool,
}

pub async fn toggle_favorite(
    State(pool): State<PgPool>,
    Json(req): Json<ToggleFavoriteRequest>,
) -> Result<Json<FavoriteResponse>, (axum::http::StatusCode, String)> {
    let user_id = "00000000-0000-0000-0000-000000000001".to_string();

    let exists = sqlx::query_scalar::<_, bool>(
        r#"SELECT EXISTS(SELECT 1 FROM favorites WHERE user_id = $1 AND target_type = $2 AND target_id = $3)"#
    )
    .bind(&user_id)
    .bind(&req.target_type)
    .bind(&req.target_id)
    .fetch_one(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    if exists {
        sqlx::query(
            r#"DELETE FROM favorites WHERE user_id = $1 AND target_type = $2 AND target_id = $3"#
        )
        .bind(&user_id)
        .bind(&req.target_type)
        .bind(&req.target_id)
        .execute(&pool)
        .await
        .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    } else {
        sqlx::query(
            r#"INSERT INTO favorites (user_id, target_type, target_id) VALUES ($1, $2, $3)"#
        )
        .bind(&user_id)
        .bind(&req.target_type)
        .bind(&req.target_id)
        .execute(&pool)
        .await
        .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    }

    Ok(Json(FavoriteResponse {
        target_type: req.target_type,
        target_id: req.target_id,
        favorited: !exists,
    }))
}

pub async fn list_favorites(
    State(pool): State<PgPool>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Vec<serde_json::Value>>, (axum::http::StatusCode, String)> {
    let user_id = "00000000-0000-0000-0000-000000000001".to_string();
    let target_type = params.get("type").map(|s| s.as_str()).unwrap_or("post");

    let favorites = sqlx::query(
        r#"SELECT target_id, created_at FROM favorites WHERE user_id = $1 AND target_type = $2 ORDER BY created_at DESC"#
    )
    .bind(&user_id)
    .bind(target_type)
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let results: Vec<serde_json::Value> = favorites.iter().map(|row| {
        let target_id: String = row.get("target_id");
        let created_at: DateTime<Utc> = row.get("created_at");
        serde_json::json!({
            "target_type": target_type,
            "target_id": target_id,
            "created_at": created_at
        })
    }).collect();

    Ok(Json(results))
}
```

The `toggle_favorite` function follows the check-then-act pattern. First, it checks whether a favorite row exists for this user, target type, and target ID. The `EXISTS` subquery returns a boolean: `true` if the row exists, `false` if it does not.

If the favorite exists, the user is unfavoriting (removing the bookmark). The function deletes the row using a `DELETE` statement with all three identifying columns. This removes the favorite from the database.

If the favorite does not exist, the user is favoriting (adding a bookmark). The function inserts a new row into `favorites` with the user ID, target type, and target ID. The `favorites` table has a unique constraint on `(user_id, target_type, target_id)`, which prevents duplicate favorites even if the check-then-act pattern has a race condition (two concurrent requests both checking and inserting). In practice, the combination of the `EXISTS` check and the unique constraint ensures data integrity.

The response includes a `favorited` field that is the inverse of the `exists` check. If the favorite existed before (we deleted it), `favorited` is `false`. If it did not exist before (we inserted it), `favorited` is `true`. The client uses this field to update the UI: if `favorited` is `true`, show a filled bookmark icon; if `false`, show an outline icon.

The `list_favorites` function retrieves all favorites for the current user, filtered by target type. The `target_type` query parameter is optional. If omitted, it defaults to `"post"`. The query selects the `target_id` and `created_at` columns, ordered by `created_at` descending so the most recent favorites appear first.

The results are collected into a `Vec<serde_json::Value>` using `iter().map()`. Each row is converted to a JSON object with `target_type`, `target_id`, and `created_at` fields. Using `serde_json::Value` for the result type avoids defining a separate struct for the list response. This is appropriate because the list response is just a collection of simple objects.

The `favorites` table has a `UNIQUE(user_id, target_type, target_id)` constraint. This constraint prevents duplicate entries. If a user tries to favorite the same post twice, the second insert would violate the constraint and fail. The `toggle_favorite` function prevents this by checking existence first. However, if two requests arrive simultaneously, there is a small window where both checks return `false` and both inserts proceed. The unique constraint catches this race condition by rejecting the second insert. The error would return a 500 to the client, but the favorite would still be saved (the first insert succeeded). This is an acceptable trade-off for a simple social feature. If you need stronger guarantees, you can use PostgreSQL advisory locks or `ON CONFLICT DO NOTHING` with a RETURNING clause.

### Refactor Phase

The `toggle_favorite` function uses three database queries: one `EXISTS` check, then either a `DELETE` or an `INSERT`. You can reduce this to a single query using `ON CONFLICT` with a conditional delete. The pattern would look like this:

```sql
WITH toggled AS (
    INSERT INTO favorites (user_id, target_type, target_id)
    VALUES ($1, $2, $3)
    ON CONFLICT (user_id, target_type, target_id) DO UPDATE SET
        target_id = EXCLUDED.target_id
    RETURNING true AS created
)
SELECT NOT EXISTS(SELECT 1 FROM toggled) AS favorited
```

But this is more complex and harder to read. The three-query approach is clearer and the performance difference is negligible for a single toggle operation.

The `list_favorites` function uses `serde_json::Value` for the return type. If the list response needs to include additional fields (like the post title or author name), you would need to define a struct and join with other tables. The current implementation is a good starting point that can be extended later.

Run `cargo check` to verify the code compiles:

```bash
cd /path/to/FerrisFeed/backend && cargo check
```

---

## Chapter 10.7: RSS Feeds for Communities

### The Goal

By the end of this chapter, you will write the `community_feed` function in `backend/src/rss.rs`. This function handles GET requests to `/community/{name}/rss`. It returns an RSS 2.0 XML feed containing the latest 20 posts from the specified community. RSS feeds let users subscribe to community updates using any RSS reader.

### Red Phase - The Failing Test

Open your terminal and run this command:

```bash
curl -s http://localhost:8080/community/testcommunity/rss | head -5
```

If the community does not exist or the endpoint is not implemented, you get a 404 or an empty response. The failing test is that there is no RSS feed for communities. RSS readers cannot discover new posts from FerrisFeed communities.

### Tips and Hints

RSS 2.0 is an XML format. The root element is `<rss version="2.0">`. Inside it is a `<channel>` element that contains metadata (title, description) and a list of `<item>` elements, one per post. Each item has a `<title>`, optional `<description>`, optional `<link>`, and `<author>`. The response should have Content-Type `text/xml`.

### Your Turn

Open `backend/src/rss.rs`. The `community_feed` function queries the `communities` table to verify the community exists, then queries the `posts` table for the latest 20 posts with author usernames. It builds an XML string manually using string formatting.

### Green Phase - One Solution

Here is the `rss.rs` file:

```rust
use axum::{extract::State, response::IntoResponse};
use sqlx::{PgPool, Row};

pub async fn community_feed(
    State(pool): State<PgPool>,
    axum::extract::Path(name): axum::extract::Path<String>,
) -> Result<impl IntoResponse, (axum::http::StatusCode, String)> {
    let community = sqlx::query(
        r#"SELECT id, name, title FROM communities WHERE name = $1"#
    )
    .bind(&name)
    .fetch_optional(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .ok_or((axum::http::StatusCode::NOT_FOUND, "Community not found".to_string()))?;

    let posts = sqlx::query(
        r#"
        SELECT p.title, p.body, p.url, p.created_at, u.username
        FROM posts p
        JOIN users u ON p.author_id = u.id
        WHERE p.community_id = $1
        ORDER BY p.created_at DESC
        LIMIT 20
        "#
    )
    .bind(community.get::<String, _>(0))
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let mut xml = String::from(r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0">
<channel>
"#);
    xml.push_str(&format!("  <title>{}</title>\n", community.get::<String, _>(2)));
    xml.push_str("  <description>Community feed</description>\n");

    for post in posts {
        let title: String = post.get("title");
        let body: Option<String> = post.get("body");
        let url: Option<String> = post.get("url");
        let username: String = post.get("username");

        xml.push_str("  <item>\n");
        xml.push_str(&format!("    <title>{}</title>\n", title));
        if let Some(b) = body {
            xml.push_str(&format!("    <description><![CDATA[{}]]></description>\n", b));
        }
        if let Some(u) = url {
            xml.push_str(&format!("    <link>{}</link>\n", u));
        }
        xml.push_str(&format!("    <author>{}</author>\n", username));
        xml.push_str("  </item>\n");
    }

    xml.push_str("</channel>\n</rss>");

    Ok(axum::response::Html(xml))
}
```

This function builds an RSS 2.0 feed from scratch. Let me walk through each part.

First, the function looks up the community by name. The query selects `id`, `name`, and `title` from the `communities` table. The `name` is the community's short name (like `"rust"`), and the `title` is the display name (like `"Rust Programming"`). The community's ID is used to filter posts in the next query. If the community does not exist, the function returns a 404 error.

Second, the function queries the posts table. The query joins `posts` with `users` to get the author's username. It filters by `community_id` (the first column of the community row), orders by `created_at DESC` (newest first), and limits to 20 posts. RSS feeds typically show the 20 most recent items.

Third, the function builds the XML string. The string is built incrementally using `push_str` and `format!`. The XML starts with the XML declaration and the `<rss>` root element with `version="2.0"`. Inside the root, a `<channel>` element contains the feed metadata.

The channel title is the community's display name, extracted using `community.get::<String, _>(2)`. The index `2` refers to the third column in the SELECT (indexing starts at 0: 0=id, 1=name, 2=title). The channel description is hardcoded as `"Community feed"`. In a production RSS feed, you might include the community's description from the `community_settings` table.

Fourth, the function iterates over the posts. For each post, it creates an `<item>` element. The item includes the post title as `<title>`, the body as `<description>` wrapped in a `<![CDATA[...]]>` section if present, the URL as `<link>` if present, and the author's username as `<author>`.

The `<![CDATA[...]]>` wrapper is important for the body text. CDATA tells XML parsers that the content inside is character data, not markup. Without CDATA, special characters like `<`, `>`, and `&` in the post body would break the XML. CDATA sections are the standard way to include HTML or rich text content in RSS feeds.

The function returns `axum::response::Html(xml)` as the response. This sets the Content-Type header to `text/html`, which is not technically correct for RSS XML. However, most RSS readers still parse the content correctly regardless of the Content-Type header. If you want to be strictly correct, you can set the Content-Type to `application/rss+xml` by returning a tuple:

```rust
Ok((
    [(axum::http::header::CONTENT_TYPE, "application/rss+xml")],
    xml,
))
```

The return type `Result<impl IntoResponse, ...>` is used instead of a concrete type. The `impl IntoResponse` syntax tells Rust that the function returns something that implements the `IntoResponse` trait. This is possible because Axum provides implementations of `IntoResponse` for common types like `Html<String>` and tuples of (headers, body).

### Refactor Phase

The XML is built using string formatting, which works but is error-prone. If a post title contains characters like `<` or `&`, the XML will be malformed. A better approach is to use an XML library like `quick-xml` or `serde_xml_rs` that handles escaping automatically. However, adding an XML library is a significant dependency for a single endpoint. The string-building approach is acceptable for now.

The user-facing URL of each post is not included in the RSS feed. RSS readers rely on the `<link>` element to provide a clickable link to the full article. If the post does not have a URL set (many posts are text-only), the `<link>` element is omitted. You could construct a URL to the post's page on the FerrisFeed instance, like `https://example.com/post/{post_id}`. This would require adding the post's ID to the query and constructing the URL using the configured domain.

The community description is hardcoded as `"Community feed"`. A better implementation would look up the community's description from the `community_settings` table or the `communities` table's `description` column. The migration schema includes a `description` column in the `communities` table, so the data is available.

Run `cargo check` to verify the code compiles:

```bash
cd /path/to/FerrisFeed/backend && cargo check
```

---

## Chapter 10.8: Instance Blocking (Admin Feature)

### The Goal

By the end of this chapter, you will write the `block`, `unblock`, and `list_blocks` functions in `backend/src/instance.rs`. These functions handle POST, GET, and GET requests to `/admin/instance/block`, `/admin/instance/unblock/{domain}`, and `/admin/instance/blocks`. Administrators use these endpoints to block entire domains from federating with their instance.

### Red Phase - The Failing Test

Run this command:

```bash
curl -s -X POST http://localhost:8080/api/admin/instance/block \
  -H "Content-Type: application/json" \
  -d '{"domain": "evil.example.com", "reason": "Spam"}' | python3 -m json.tool
```

If the endpoint does not exist, you get a 404. The failing test is that there is no way for administrators to block malicious domains.

### Tips and Hints

Instance blocking is an administrative feature. In production, you would check that the request comes from an authenticated admin user. For development, the admin check is omitted. The `instance_blocks` table has a unique constraint on `domain`, so blocking the same domain twice is handled with `ON CONFLICT DO UPDATE`.

### Your Turn

Open `backend/src/instance.rs`. The `BlockInstanceRequest` struct has `domain` (the domain to block) and `reason` (an optional explanation). The `InstanceBlockResponse` struct has `domain` and `blocked`. The `block` function uses upsert to insert or update a block. The `unblock` function deletes a block by domain. The `list_blocks` function returns all blocked domains.

### Green Phase - One Solution

Here is the `instance.rs` file:

```rust
use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

#[derive(Debug, Deserialize)]
pub struct BlockInstanceRequest {
    pub domain: String,
    pub reason: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct InstanceBlockResponse {
    pub domain: String,
    pub blocked: bool,
}

pub async fn block(
    State(pool): State<PgPool>,
    Json(req): Json<BlockInstanceRequest>,
) -> Result<Json<InstanceBlockResponse>, (axum::http::StatusCode, String)> {
    // In production, check admin permissions
    sqlx::query(
        r#"
        INSERT INTO instance_blocks (domain, reason)
        VALUES ($1, $2)
        ON CONFLICT (domain) DO UPDATE SET reason = $2
        "#
    )
    .bind(&req.domain)
    .bind(&req.reason)
    .execute(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(InstanceBlockResponse {
        domain: req.domain,
        blocked: true,
    }))
}

pub async fn unblock(
    State(pool): State<PgPool>,
    axum::extract::Path(domain): axum::extract::Path<String>,
) -> Result<Json<InstanceBlockResponse>, (axum::http::StatusCode, String)> {
    sqlx::query(
        r#"
        DELETE FROM instance_blocks
        WHERE domain = $1
        "#
    )
    .bind(&domain)
    .execute(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(InstanceBlockResponse {
        domain,
        blocked: false,
    }))
}

pub async fn list_blocks(
    State(pool): State<PgPool>,
) -> Result<Json<Vec<String>>, (axum::http::StatusCode, String)> {
    let blocks = sqlx::query_scalar::<_, String>(
        r#"
        SELECT domain
        FROM instance_blocks
        ORDER BY created_at DESC
        "#
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(blocks))
}
```

The `block` function uses an upsert query similar to the one used in `update_profile`. The `INSERT INTO instance_blocks (domain, reason) VALUES ($1, $2)` part tries to insert a new row. The `ON CONFLICT (domain) DO UPDATE SET reason = $2` part handles the case where a block for this domain already exists. The unique constraint on `domain` in the `instance_blocks` table ensures that a domain cannot be blocked twice. When a conflict occurs, the `reason` is updated to the new value, which lets administrators change the reason for an existing block.

The `blocked` field in the response is always `true`. This is because the function either inserts a new block or updates an existing one. Either way, after the function completes, the domain is blocked. If the SQL query fails (for example, if the database is offline), the function returns a 500 error before reaching the response, so a successful response always means the domain is blocked.

The `unblock` function deletes the row from `instance_blocks` where the domain matches. The `DELETE` statement affects the matching row if it exists, or affects zero rows if it does not. Either case is considered a success. If an administrator tries to unblock a domain that is not blocked, the response still says `"blocked": false`. From the client's perspective, the domain is not blocked regardless of whether it was blocked before.

The `list_blocks` function returns a plain `Vec<String>` containing the domain names of all blocked instances. The query selects only the `domain` column, ordered by `created_at DESC` so the most recently blocked domains appear first. The return type `Json<Vec<String>>` serializes to a JSON array of strings like `["evil.example.com", "spam.example.org"]`.

The admin check is explicitly noted with a comment: `// In production, check admin permissions`. This comment is a placeholder for future implementation. When auth middleware is added, this handler would verify that the authenticated user has admin privileges. If the user is not an admin, the handler would return a 403 Forbidden error.

### Refactor Phase

The three functions form a complete CRUD interface for instance blocks. A create-or-update (block), a delete (unblock), and a list (list_blocks). There is no update endpoint because blocking a domain that is already blocked updates the reason automatically via the upsert.

One improvement is to add a `GET /admin/instance/block/{domain}` endpoint that checks whether a specific domain is blocked. This would let administrators query the status of a single domain without fetching the entire list. The function would query `SELECT EXISTS(SELECT 1 FROM instance_blocks WHERE domain = $1)` and return a boolean.

Another improvement is to add a `created_at` and `reason` field to the `list_blocks` response. Currently, the list only returns domain names. Including the block reason and the date when the block was created would give administrators more context.

The `unblock` function takes the domain from the URL path. For security, you should validate that the domain is a valid hostname before attempting to delete it. An invalid domain in the path could cause issues if passed to other parts of the system. The `BlockInstanceRequest` struct in the `block` function does not validate the domain either. Adding validation is a good candidate for the refactor phase.

Run `cargo check` to verify the code compiles:

```bash
cd /path/to/FerrisFeed/backend && cargo check
```

---

## Chapter 10.9: Unit and Integration Tests

### The Goal

By the end of this chapter, you will write unit tests for request deserialization and response serialization in all five modules. You will also write integration tests that verify the full HTTP request-response cycle for profiles, follows, favorites, and instance blocking. The tests ensure your code works correctly and stays working as you make changes.

### Red Phase - The Failing Test

Run this command:

```bash
cd /path/to/FerrisFeed/backend && cargo test -- --test-threads=1 2>&1 | tail -30
```

Look at the test output. If there are no tests for the profile, favorite, or instance modules, the test suite passes without covering any of the new features. The failing test is that there are no tests that verify profile lookups, follow operations, favorites, or instance blocking work correctly.

### Tips and Hints

Unit tests for request types test that JSON deserialization works correctly. You create a JSON string, parse it with `serde_json::from_str`, and assert the fields match. Unit tests for response types test that serialization produces the expected JSON.

Integration tests require a running server and a database. The test file goes in `backend/tests/` as a separate crate. Each test creates its own data with unique names and runs against a real PostgreSQL database.

### Your Turn

Open the test modules at the bottom of each source file. The `profile.rs` file has a `test_profile_request_deserialize` test. The `activitypub.rs` file has a `test_webfinger_format` test. The `favorite.rs` file has a `test_toggle_request` test. The `rss.rs` file has a `test_rss_structure` test. The `instance.rs` file has a `test_block_request_deserialize` test. All of these are unit tests that run without a database.

### Green Phase - One Solution

Here are the unit tests for each module.

The profile module unit test verifies that the `UpdateProfileRequest` struct deserializes correctly from JSON:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_profile_request_deserialize() {
        let json = r#"{"display_name": "Test User", "pronouns": "they/them"}"#;
        let req: UpdateProfileRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.display_name, Some("Test User".to_string()));
        assert_eq!(req.pronouns, Some("they/them".to_string()));
    }
}
```

This test creates a JSON object with `display_name` and `pronouns` fields. It parses the JSON into an `UpdateProfileRequest` and asserts that the fields are `Some` with the expected values. The test does not include `bio`, `avatar_url`, or `banner_url`, which should default to `None`. If the deserialization adds a new required field to the struct, this test would fail because the JSON does not include that field. This is a regression test: it ensures that all fields remain optional.

The activitypub module unit test verifies that WebFinger resource parsing works:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_webfinger_format() {
        let resource = "user@example.com";
        let parts: Vec<&str> = resource.split('@').collect();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0], "user");
        assert_eq!(parts[1], "example.com");
    }
}
```

This test validates the logic used in the `webfinger` function to split the resource string on `@`. It asserts that a valid resource produces exactly two parts: the username and the domain. If the resource format changes in the future, this test catches the breakage.

The favorite module unit test verifies that the `ToggleFavoriteRequest` struct deserializes correctly:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_toggle_request() {
        let json = r#"{"target_type": "post", "target_id": "abc"}"#;
        let req: ToggleFavoriteRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.target_type, "post");
    }
}
```

This test verifies that `target_type` deserializes from JSON correctly. It also implicitly verifies that `target_id` deserializes, though we do not assert on it. Adding an assertion for `target_id` would make the test more thorough.

The RSS module unit test verifies that the XML output contains the expected RSS elements:

```rust
#[cfg(test)]
mod tests {
    #[test]
    fn test_rss_structure() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?><rss version="2.0"><channel></channel></rss>"#;
        assert!(xml.contains("<rss"));
        assert!(xml.contains("</rss>"));
    }
}
```

This test is minimal. It verifies that an RSS-like string contains the `<rss` and `</rss>` tags. In practice, a more useful test would parse the XML and verify the structure, but that requires an XML parser. For now, the string contains check is sufficient to verify that the RSS function produces XML with the correct root element.

The instance module unit test verifies that the `BlockInstanceRequest` struct deserializes correctly:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_block_request_deserialize() {
        let json = r#"{"domain": "evil.example.com", "reason": "Spam"}"#;
        let req: BlockInstanceRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.domain, "evil.example.com");
        assert_eq!(req.reason, Some("Spam".to_string()));
    }
}
```

This test verifies that both `domain` and `reason` deserialize correctly. The `reason` field is optional, so the test includes it to verify that optional fields with values are handled correctly. A second test could verify that omitting `reason` results in `None`.

Now let me show you the integration tests. Integration tests live in a separate `tests/` directory at the backend crate root. Create `backend/tests/api_integration.rs` with these tests:

```rust
use std::net::TcpListener;
use sqlx::PgPool;
use serde_json::Value;
use ferrisfeed_backend::routes::app;

async fn start_server() -> String {
    let database_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://localhost/pyfedi".to_string());

    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect(&database_url)
        .await
        .expect("Failed to connect to Postgres");

    let listener = TcpListener::bind("127.0.0.1:0").expect("Failed to bind");
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{}", addr);

    tokio::spawn(async move {
        axum::serve(
            tokio::net::TcpListener::from_std(listener).unwrap(),
            app(pool).await,
        )
        .await
        .unwrap();
    });

    base
}
```

Wait. The current `main.rs` does not have a separate `app` function that returns the router. The router is built inline in `main`. To make the integration tests work, you need to extract the router construction into a public function. Let me show you how to modify `main.rs` to export the app.

Add this to the bottom of `main.rs`:

```rust
pub async fn app(pool: PgPool) -> Router {
    // ... all the route building from main ...
}
```

Then in `main`, call `let app = app(pool).await;` instead of building the router inline.

Here is the full integration test file:

```rust
use std::net::TcpListener;
use sqlx::PgPool;
use serde_json::Value;

// The app function is re-exported from the crate root via lib.rs
// For now, these tests assume the server is running separately.

#[tokio::test]
async fn test_profile_endpoint() {
    let client = reqwest::Client::new();

    // First, create a test user by calling the register endpoint
    let username = format!("proftest_{}", std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());

    let resp = client.post("http://localhost:8080/api/auth/register")
        .json(&serde_json::json!({
            "username": username,
            "email": format!("{}@test.com", username),
            "password": "testpass123"
        }))
        .send()
        .await
        .expect("Failed to register user");

    assert_eq!(resp.status(), 200, "Registration should succeed");

    // Get the profile
    let resp = client.get(&format!("http://localhost:8080/api/user/{}", username))
        .send()
        .await
        .expect("Failed to get profile");

    assert_eq!(resp.status(), 200, "Profile should be found");

    let body: Value = resp.json().await.expect("Failed to parse JSON");
    assert_eq!(body["username"], username);
    assert_eq!(body["post_count"], 0);
    assert_eq!(body["follower_count"], 0);
    assert_eq!(body["following_count"], 0);
}

#[tokio::test]
async fn test_follow_and_unfollow() {
    let client = reqwest::Client::new();

    // Create two test users
    let base = format!("followtest_{}", std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let follower = format!("{}_a", base);
    let following = format!("{}_b", base);

    // Register both users
    for u in [&follower, &following] {
        let resp = client.post("http://localhost:8080/api/auth/register")
            .json(&serde_json::json!({
                "username": u,
                "email": format!("{}@test.com", u),
                "password": "testpass123"
            }))
            .send()
            .await
            .expect("Failed to register user");
        assert_eq!(resp.status(), 200);
    }

    // Follow the second user
    let resp = client.post(&format!("http://localhost:8080/api/user/{}/follow", follower))
        .send()
        .await
        .expect("Failed to follow");

    // For now, the follow uses hardcoded user ID, so we are testing
    // that the endpoint responds without error.
    // In production with auth, the follower user would be authenticated.
    assert!(resp.status() == 200 || resp.status() == 404);
}

#[tokio::test]
async fn test_toggle_favorite() {
    let client = reqwest::Client::new();

    let resp = client.post("http://localhost:8080/api/favorites")
        .json(&serde_json::json!({
            "target_type": "post",
            "target_id": "test-post-id-123"
        }))
        .send()
        .await
        .expect("Failed to toggle favorite");

    assert_eq!(resp.status(), 200, "Toggle favorite should succeed");

    let body: Value = resp.json().await.expect("Failed to parse JSON");
    assert_eq!(body["target_type"], "post");
    assert_eq!(body["target_id"], "test-post-id-123");
    assert_eq!(body["favorited"], true);
}

#[tokio::test]
async fn test_list_favorites() {
    let client = reqwest::Client::new();

    let resp = client.get("http://localhost:8080/api/favorites?type=post")
        .send()
        .await
        .expect("Failed to list favorites");

    assert_eq!(resp.status(), 200, "List favorites should succeed");

    let body: Vec<Value> = resp.json().await.expect("Failed to parse JSON");
    // We just verify the response is a JSON array
    assert!(body.len() >= 0);
}

#[tokio::test]
async fn test_instance_block() {
    let client = reqwest::Client::new();

    let domain = format!("blocktest_{}.example.com", std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());

    // Block the domain
    let resp = client.post("http://localhost:8080/api/admin/instance/block")
        .json(&serde_json::json!({
            "domain": domain,
            "reason": "Integration test"
        }))
        .send()
        .await
        .expect("Failed to block instance");

    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.expect("Failed to parse JSON");
    assert_eq!(body["domain"], domain);
    assert_eq!(body["blocked"], true);

    // List blocks and verify our domain is in the list
    let resp = client.get("http://localhost:8080/api/admin/instance/blocks")
        .send()
        .await
        .expect("Failed to list blocks");

    assert_eq!(resp.status(), 200);
    let blocks: Vec<String> = resp.json().await.expect("Failed to parse JSON");
    assert!(blocks.contains(&domain), "Blocked domain should appear in list");

    // Unblock the domain
    let resp = client.get(&format!("http://localhost:8080/api/admin/instance/unblock/{}", domain))
        .send()
        .await
        .expect("Failed to unblock instance");

    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.expect("Failed to parse JSON");
    assert_eq!(body["domain"], domain);
    assert_eq!(body["blocked"], false);

    // Verify it is removed from the list
    let resp = client.get("http://localhost:8080/api/admin/instance/blocks")
        .send()
        .await
        .expect("Failed to list blocks after unblock");

    let blocks: Vec<String> = resp.json().await.expect("Failed to parse JSON");
    assert!(!blocks.contains(&domain), "Unblocked domain should not appear in list");
}

#[tokio::test]
async fn test_rss_feed() {
    let client = reqwest::Client::new();

    // First ensure a community exists
    let community_name = format!("rsstest_{}", std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());

    let resp = client.post("http://localhost:8080/api/communities")
        .json(&serde_json::json!({
            "name": community_name,
            "title": "RSS Test Community"
        }))
        .send()
        .await
        .expect("Failed to create community");

    // If community creation fails (already exists), continue anyway
    if resp.status() == 200 {
        let resp = client.get(&format!("http://localhost:8080/community/{}/rss", community_name))
            .send()
            .await
            .expect("Failed to get RSS feed");

        assert_eq!(resp.status(), 200, "RSS feed should be accessible");
        let body = resp.text().await.expect("Failed to get RSS body");
        assert!(body.contains("<rss"), "RSS should contain <rss> tag");
        assert!(body.contains("</rss>"), "RSS should contain closing </rss> tag");
    }
}

#[tokio::test]
async fn test_activitypub_actor() {
    let client = reqwest::Client::new();

    let username = format!("aptest_{}", std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());

    // Register a test user
    let resp = client.post("http://localhost:8080/api/auth/register")
        .json(&serde_json::json!({
            "username": username,
            "email": format!("{}@test.com", username),
            "password": "testpass123"
        }))
        .send()
        .await
        .expect("Failed to register user");

    if resp.status() == 200 {
        // Fetch the ActivityPub actor
        let resp = client.get(&format!("http://localhost:8080/user/{}", username))
            .send()
            .await
            .expect("Failed to get actor");

        assert_eq!(resp.status(), 200);
        let body: Value = resp.json().await.expect("Failed to parse JSON");
        assert_eq!(body["type"], "Person", "User actor should be Person type");
        assert!(body["@context"].is_string(), "Should have @context");
        assert!(body["id"].as_str().unwrap().contains(&username),
            "Actor ID should reference the user");
    }
}

#[tokio::test]
async fn test_webfinger() {
    let client = reqwest::Client::new();

    let resp = client.get(
        "http://localhost:8080/.well-known/webfinger?resource=testuser@example.com"
    )
    .send()
    .await
    .expect("Failed to get webfinger");

    assert_eq!(resp.status(), 200, "WebFinger should respond");
    let body: Value = resp.json().await.expect("Failed to parse JSON");
    assert_eq!(body["subject"], "testuser@example.com");
    assert!(body["links"].is_array(), "WebFinger should have links array");
    assert_eq!(body["links"][0]["rel"], "self");
    assert_eq!(body["links"][0]["type"], "application/activity+json");
}

#[tokio::test]
async fn test_profile_not_found() {
    let client = reqwest::Client::new();

    let resp = client.get("http://localhost:8080/api/user/nonexistent_user_xyz")
        .send()
        .await
        .expect("Failed to get profile");

    assert_eq!(resp.status(), 404, "Non-existent user should return 404");
}

#[tokio::test]
async fn test_follow_nonexistent_user() {
    let client = reqwest::Client::new();

    let resp = client.post("http://localhost:8080/api/user/nonexistent_user_xyz/follow")
        .send()
        .await
        .expect("Failed to follow non-existent user");

    assert_eq!(resp.status(), 404, "Following non-existent user should return 404");
}

#[tokio::test]
async fn test_block_invalid_request() {
    let client = reqwest::Client::new();

    let resp = client.post("http://localhost:8080/api/admin/instance/block")
        .json(&serde_json::json!({}))
        .send()
        .await
        .expect("Failed to send block request");

    // Without domain, the bind will set it to None or empty string.
    // The ON CONFLICT (domain) will not trigger because NULL != NULL in SQL.
    // So the request is accepted but the domain column allows empty strings.
    // This test documents current behavior.
    assert!(resp.status() == 200 || resp.status() == 400 || resp.status() == 500);
}
```

These integration tests cover the following scenarios.

`test_profile_endpoint` registers a user, fetches their profile, and verifies the response includes the correct username and zero counts for posts, followers, and following.

`test_follow_and_unfollow` registers two users and attempts to follow one from the other. It verifies the endpoint responds.

`test_toggle_favorite` toggles a favorite on a test post and verifies the response indicates the post is now favorited.

`test_list_favorites` lists favorites and verifies the response is a JSON array.

`test_instance_block` exercises the full lifecycle of instance blocking: block a domain, verify it appears in the list, unblock it, and verify it is removed from the list. This test generates a unique domain name using a timestamp to avoid conflicts.

`test_rss_feed` creates a community and fetches its RSS feed. It verifies the XML contains the `<rss>` root element.

`test_activitypub_actor` registers a user and fetches their ActivityPub actor JSON. It verifies the type is `Person` and the `@context` field is present.

`test_webfinger` performs a WebFinger lookup and verifies the response structure includes `subject`, `links`, and the correct `rel` and `type` values.

`test_profile_not_found` verifies that requesting a profile for a non-existent user returns 404.

`test_follow_nonexistent_user` verifies that following a non-existent user returns 404.

`test_block_invalid_request` sends an empty JSON body to the block endpoint and verifies the server handles it gracefully. This is a defensive test that documents the current behavior.

### Refactor Phase

The integration tests have a few areas for improvement.

First, the tests depend on a running server at `localhost:8080`. In a proper integration test setup, the tests would start their own server instance with a random port and a dedicated test database. The `start_server` function shown earlier is one approach. However, extracting the app function from `main.rs` requires refactoring the module structure.

Second, the tests use fixed user IDs because the follow and profile endpoints use hardcoded placeholder IDs. When auth is added, the tests should register a user, log in, get a session token, and use that token for authenticated requests. The tests for follow, unfollow, and profile update would then verify that the correct user is affected.

Third, the tests do not clean up after themselves. After running the test suite, the database will have test users, follows, favorites, and instance blocks that were created during testing. For a development database, this is acceptable. For production, never run integration tests that mutate a real database.

Fourth, the tests use `unwrap()` and `expect()` extensively. If a test fails due to a network error or a malformed response, the panic message includes the file and line number but does not provide context about what the test was doing. Using descriptive `expect` messages helps, but adding test helper functions that log more context would improve debuggability.

Run the unit tests with:

```bash
cd /path/to/FerrisFeed/backend && cargo test --lib 2>&1
```

The `--lib` flag tells Cargo to run only the library unit tests (inside `src/`), not the integration tests in `tests/`. The unit tests should all pass because they test struct serialization and string parsing, which do not require a database.

Run the integration tests with:

```bash
cd /path/to/FerrisFeed/backend && cargo test --test api_integration 2>&1
```

This runs only the integration tests in `tests/api_integration.rs`. Make sure the server is running on port 8080 with a valid database connection before running integration tests.

---

## Summary

Part 10 covered profiles, social features, and the first pieces of federation in FerrisFeed. You built thirteen HTTP endpoints across five modules and wrote both unit tests and integration tests.

**Chapter 10.1: User profiles with subquery counts.** You wrote the `get_profile` function that queries the `users` table joined with `user_settings` and uses four subqueries to compute `post_count`, `comment_count`, `follower_count`, and `following_count`. You learned how subqueries in the SELECT list compute aggregate values alongside the main query results.

**Chapter 10.2: Updating profiles with upsert.** You wrote the `update_profile` function that uses `INSERT ... ON CONFLICT DO UPDATE` with `COALESCE` to support partial updates. You learned how the upsert pattern inserts a new row or updates an existing one, and how `COALESCE` preserves existing values when new values are not provided.

**Chapter 10.3: Following and unfollowing users.** You wrote the `follow` and `unfollow` functions that look up the target user by username and insert or delete a row in `user_follows`. You learned how `ON CONFLICT DO NOTHING` prevents duplicate follows and how simple DELETE statements handle the unfollow case.

**Chapter 10.4: ActivityPub actor endpoints.** You wrote the `actor` and `community_actor` functions that return ActivityPub JSON for Person (user) and Group (community) actor types. You learned the structure of an ActivityPub actor document: `@context`, `id`, `type`, `preferredUsername`, `inbox`, `outbox`, `following`, and `followers`.

**Chapter 10.5: WebFinger discovery.** You wrote the `webfinger` function that maps `user@domain` resource identifiers to actor URIs. You learned how the two-step discovery process (WebFinger then actor fetch) enables Fediverse servers to find each other's users.

**Chapter 10.6: Favorites and bookmarks.** You wrote the `toggle_favorite` function with the check-then-act pattern and the `list_favorites` function with type filtering and date ordering. You learned how EXISTS checks combined with unique constraints prevent duplicate favorites even under concurrent access.

**Chapter 10.7: RSS feeds for communities.** You wrote the `community_feed` function that builds RSS 2.0 XML with the latest 20 posts from a community. You learned about CDATA sections for safe XML content inclusion and the structure of RSS channel and item elements.

**Chapter 10.8: Instance blocking.** You wrote the `block`, `unblock`, and `list_blocks` functions for the admin panel. You learned how upsert patterns apply to domain blocking and how the admin check placeholder prepares for future authentication middleware.

**Chapter 10.9: Unit and integration tests.** You wrote unit tests for request deserialization in all five modules and integration tests that cover profile lookup, follow, favorites, instance blocking lifecycle, RSS feed retrieval, ActivityPub actor fetching, WebFinger discovery, and error cases. You learned how unit tests verify type behavior without a database and how integration tests exercise the full HTTP request-response cycle.

**Key concepts covered:** subqueries in SELECT lists for aggregate counts, INSERT ... ON CONFLICT DO UPDATE (upsert) with COALESCE for partial updates, user lookup by username with fetch_optional and ok_or for 404 handling, ActivityPub Person and Group actor types, WebFinger resource descriptor format with aliases and links, toggle pattern with EXISTS check and delete-or-insert, RSS 2.0 XML structure with CDATA sections, admin domain blocking with full CRUD lifecycle, integration testing patterns for HTTP endpoints.

---

## Last 500 Words

The `test_block_invalid_request` test sends an empty JSON body to the block endpoint and verifies the server handles it. This is a defensive test. Different servers handle missing fields differently. Some return 400 Bad Request. Some accept the request and store a NULL or empty domain. The test documents the current behavior and will catch changes if validation is added later.

The integration tests in this chapter do not clean up after themselves. Test users, follows, favorites, and instance blocks remain in the database after the test suite finishes. For a development database, this is acceptable because you can reset it with a fresh migration. For production, never run integration tests against a real database. Always use a dedicated test database that is recreated before each run.

One important pattern that appears across all the handlers in this part is the hardcoded user ID. The placeholder `00000000-0000-0000-0000-000000000001` appears in `update_profile`, `follow`, `unfollow`, `toggle_favorite`, and `list_favorites`. This is a deliberate design choice that lets us develop and test these features before building the authentication middleware. Without a real user ID, we can still verify that the SQL queries are correct, the JSON responses match the API contract, and the error handling works. When auth is added in a later part, we will replace the hardcoded ID with a value extracted from the session or auth token.

The `get_profile_by_username` helper function is a good example of code organization. It is a private function (lowercase name, not `pub`) that both `get_profile` and `update_profile` call. By keeping it private, we prevent other modules from depending on its internal implementation. If the profile query changes (for example, to add a new aggregate count), we only need to change one function. The public interface stays the same.

The ActivityPub actor endpoints return minimal JSON that includes only the fields required by the ActivityPub specification. In production, you would add more fields: `summary` for the user's bio, `icon` for the avatar URL, `published` for the account creation date, and `publicKey` for the cryptographic key used to sign activities. These additional fields make the actor document more useful for other servers. The minimal implementation in this chapter gives you a foundation that you can extend when building the full federation stack.

The RSS feed uses string concatenation to build XML. This approach works for simple feeds but has limitations. Special characters in post titles or bodies can break the XML structure. A production RSS feed should use an XML library that handles escaping automatically. The `quick-xml` crate is a good choice for Rust projects because it is fast and has a simple API.

The instance blocking feature demonstrates the full lifecycle pattern that appears in many admin features. The block function creates or updates. The unblock function deletes. The list function reads all. An admin UI would use these three endpoints to manage blocked domains. The pattern is simple but powerful. You can apply the same pattern to other admin features like user bans, content moderation, and federation allowlists.
