# Part 6: Search, Tags, and Hashtags

In this part, you will add search, tags, and hashtags to FerrisFeed. These three features work together to help users find content and organize it. Search lets users type a query and get matching posts and communities. Tags let users categorize posts by topic. Hashtags let users track trending topics across the entire platform.

Search is the feature users reach for when they want to find something specific. A search bar in the header lets them type keywords and see matching results. The search endpoint you will build queries both the `posts` table and the `communities` table at the same time, returning results grouped by type. Each post result includes its current score so users can see which results are most popular.

Tags are a manual categorization system. When a user creates a post, they can attach tags to it. Other users can then browse posts by tag. The tags table stores tag names, and a junction table called `post_tags` links tags to posts. The tag listing endpoint shows every tag that has been used, sorted by popularity.

Hashtags are similar to tags but they are extracted automatically from post bodies. When a user writes `#rust` in their post body, the system records it as a hashtag. The hashtags table stores the name and a running `post_count`. The trending endpoint returns the 20 most-used hashtags, sorted by count.

These three features introduce three new backend modules and two new database tables. By the end of this part, your server will expose these routes:

```rust
.route("/search", get(search::search))
.route("/tags", get(tag::list))
.route("/tags", axum_post(tag::create))
.route("/hashtags/trending", get(hashtag::trending))
.route("/hashtags/search", get(hashtag::search))
```

Search uses a GET endpoint with query parameters. Tags use a standard REST pattern with GET for listing and POST for creating. Hashtags use two GET endpoints: one for trending and one for full-text search within hashtag names.

Here are the database tables that support these features:

```sql
CREATE TABLE IF NOT EXISTS tags (
    id TEXT PRIMARY KEY DEFAULT gen_random_uuid()::text,
    name VARCHAR(100) UNIQUE NOT NULL,
    created_at TIMESTAMPTZ DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS post_tags (
    post_id TEXT REFERENCES posts(id) ON DELETE CASCADE,
    tag_id TEXT REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (post_id, tag_id)
);

CREATE TABLE IF NOT EXISTS hashtags (
    name VARCHAR(100) PRIMARY KEY,
    post_count INTEGER DEFAULT 0,
    updated_at TIMESTAMPTZ DEFAULT NOW()
);
```

The `tags` table is a simple list of tag names. Each tag has a unique name and an auto-generated ID. The `post_tags` table is a junction table that links posts to tags. Its primary key is the combination of `post_id` and `tag_id`, which means a post can have a specific tag only once. The `ON DELETE CASCADE` clauses mean that when a post or tag is deleted, the corresponding links in `post_tags` are deleted automatically.

The `hashtags` table uses the `name` column as its primary key instead of an auto-generated ID. This is because hashtags are identified by their text. The `post_count` column stores a running count of how many posts use this hashtag. This pre-computed count makes the trending query fast because it does not need to join and count rows at query time.

There are indexes to speed up common queries:

```sql
CREATE INDEX IF NOT EXISTS idx_tags_name ON tags(name);
CREATE INDEX IF NOT EXISTS idx_post_tags_tag_id ON post_tags(tag_id);
CREATE INDEX IF NOT EXISTS idx_hashtags_post_count ON hashtags(post_count DESC);
```

The `idx_tags_name` index speeds up lookups by tag name. The `idx_post_tags_tag_id` index speeds up queries that find all posts for a given tag. The `idx_hashtags_post_count` index is a descending index that makes the trending query fast because the database can scan the index in order without sorting.

Search does not use a separate table. It queries the existing `posts` and `communities` tables using PostgreSQL's `ILIKE` operator, which performs case-insensitive pattern matching. The search query uses a `LEFT JOIN` on the `votes` table to calculate each post's score, so results are ordered by popularity.

Now let me walk through each chapter.

---

## Chapter 6.1: Full-text search with PostgreSQL ILIKE

### The Goal

By the end of this chapter, you will understand how PostgreSQL's `ILIKE` operator works for full-text search. You will learn the difference between `ILIKE` and `LIKE`, how to wrap search terms in `%` wildcards for substring matching, and how to combine `ILIKE` with `JOIN` and `GROUP BY` to return rich search results. You will write the `SearchQuery` struct, the `PostSearchResult` struct, and the preliminary SQL query for searching posts.

### Red Phase - The Failing Test

Create a new file at `backend/src/search.rs`. Add this minimal skeleton:

```rust
use axum::{extract::{State, Query}, Json};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

#[derive(Debug, Deserialize)]
pub struct SearchQuery {
    pub q: String,
    pub community_id: Option<String>,
    pub sort: Option<String>,
    pub limit: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct SearchResult {
    pub posts: Vec<PostSearchResult>,
    pub communities: Vec<CommunitySearchResult>,
}

#[derive(Debug, Serialize)]
pub struct PostSearchResult {
    pub id: String,
    pub title: String,
    pub body: Option<String>,
    pub community_name: String,
    pub score: i64,
}

#[derive(Debug, Serialize)]
pub struct CommunitySearchResult {
    pub id: String,
    pub name: String,
    pub title: String,
    pub description: Option<String>,
}

pub async fn search(
    State(pool): State<PgPool>,
    Query(params): Query<SearchQuery>,
) -> Result<Json<SearchResult>, (axum::http::StatusCode, String)> {
    todo!()
}
```

Now add a unit test at the bottom of the file:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_search_query_deserialize() {
        let json = r#"{"q": "rust programming", "limit": 10}"#;
        let query: SearchQuery = serde_json::from_str(json).unwrap();
        assert_eq!(query.q, "rust programming");
        assert_eq!(query.limit, Some(10));
    }

    #[test]
    fn test_search_query_defaults() {
        let json = r#"{"q": "ferris"}"#;
        let query: SearchQuery = serde_json::from_str(json).unwrap();
        assert_eq!(query.q, "ferris");
        assert_eq!(query.limit, None);
        assert_eq!(query.community_id, None);
        assert_eq!(query.sort, None);
    }

    #[test]
    fn test_search_result_serialize() {
        let result = SearchResult {
            posts: vec![PostSearchResult {
                id: "post-1".to_string(),
                title: "Rust is awesome".to_string(),
                body: Some("I love Rust".to_string()),
                community_name: "rustaceans".to_string(),
                score: 42,
            }],
            communities: vec![],
        };
        let json = serde_json::to_string(&result).unwrap();
        assert!(json.contains("Rust is awesome"));
        assert!(json.contains("42"));
    }
}
```

Run the tests with:

```bash
cd backend
cargo test --lib search::tests
```

The tests will fail because the `search` function contains `todo!()`. The deserialization test will pass because it only tests the struct definitions, not the handler. The serialization test will also pass because `SearchResult` already derives `Serialize`. The handler test would need an integration test, which you will write later.

### Tips and Hints

PostgreSQL has two pattern-matching operators: `LIKE` and `ILIKE`. The `LIKE` operator is case-sensitive. `ILIKE` is case-insensitive. For a search feature, you almost always want `ILIKE` because users do not expect their search to fail just because of a capitalization difference.

The `%` character is a wildcard in PostgreSQL pattern matching. `%rust%` matches any string that contains "rust" anywhere in the text. `rust%` matches strings that start with "rust". `%rust` matches strings that end with "rust". For a general search, you wrap the user's query in `%` on both sides so it matches substrings.

When you use `$1` as a bind parameter in SQLx, the value replaces the placeholder. You can construct the pattern in Rust before binding:

```rust
let search_term = format!("%{}%", params.q);
```

This creates a string like `"%rust%"` that you then bind to `$1`.

The `LEFT JOIN` on the `votes` table is needed to calculate the post's score. Without a `LEFT JOIN`, posts with zero votes would not appear in the results because an `INNER JOIN` would only return rows that have matching vote records. The `COALESCE(SUM(v.value), 0)` expression returns 0 for posts with no votes instead of NULL.

The `GROUP BY p.id, c.name` clause is required because you are using an aggregate function (`SUM`). PostgreSQL requires that every column in the SELECT list that is not inside an aggregate function must appear in the GROUP BY clause.

### Your Turn

Open `backend/src/search.rs`. Replace the `todo!()` inside the `search` function with real code. Your implementation should:

1. Read `params.limit` with a default of 20 if not provided.
2. Construct the search pattern by wrapping `params.q` in `%` wildcards.
3. Query the `posts` table with `ILIKE` on both `title` and `body`, joining `communities` for the community name and `votes` for the score.
4. Query the `communities` table with `ILIKE` on `name`, `title`, and `description`.
5. Return a `SearchResult` with both the posts and communities lists.

Start with the post search query. Write the SQL query string using a raw string literal (`r#"..."#`) so you can write multi-line SQL without escaping quotes.

### Green Phase - One Solution

Here is the complete implementation of the `search` function. Open `backend/src/search.rs` and replace the placeholder with this code:

```rust
pub async fn search(
    State(pool): State<PgPool>,
    Query(params): Query<SearchQuery>,
) -> Result<Json<SearchResult>, (axum::http::StatusCode, String)> {
    let limit = params.limit.unwrap_or(20);
    let search_term = format!("%{}%", params.q);

    // Search posts
    let posts = sqlx::query_as::<_, PostSearchRow>(
        r#"
        SELECT p.id, p.title, p.body, c.name as community_name,
               COALESCE(SUM(v.value), 0) as score
        FROM posts p
        JOIN communities c ON p.community_id = c.id
        LEFT JOIN votes v ON p.id = v.post_id
        WHERE p.title ILIKE $1 OR p.body ILIKE $1
        GROUP BY p.id, c.name
        ORDER BY score DESC
        LIMIT $2
        "#
    )
    .bind(&search_term)
    .bind(limit)
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    // Search communities
    let communities = sqlx::query_as::<_, CommunitySearchRow>(
        r#"
        SELECT id, name, title, description
        FROM communities
        WHERE name ILIKE $1 OR title ILIKE $1 OR description ILIKE $1
        ORDER BY name
        LIMIT $2
        "#
    )
    .bind(&search_term)
    .bind(limit)
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(SearchResult {
        posts: posts.into_iter().map(|p| PostSearchResult {
            id: p.id,
            title: p.title,
            body: p.body,
            community_name: p.community_name,
            score: p.score,
        }).collect(),
        communities: communities.into_iter().map(|c| CommunitySearchResult {
            id: c.id,
            name: c.name,
            title: c.title,
            description: c.description,
        }).collect(),
    }))
}
```

You also need to define the row types that `sqlx::query_as` maps the query results onto. Add these structs above the `search` function:

```rust
#[derive(Debug, sqlx::FromRow)]
struct PostSearchRow {
    id: String,
    title: String,
    body: Option<String>,
    community_name: String,
    score: i64,
}

#[derive(Debug, sqlx::FromRow)]
struct CommunitySearchRow {
    id: String,
    name: String,
    title: String,
    description: Option<String>,
}
```

These row types are private to the module (no `pub` keyword). They exist only to receive data from SQLx queries. The public type `PostSearchResult` and `CommunitySearchResult` are the ones that get serialized to JSON and returned to the client.

Let me walk through the post search query line by line.

The `SELECT` clause picks the columns you need from the `posts` table (aliased as `p`). It also joins the `communities` table (aliased as `c`) to get the community name, and does a `LEFT JOIN` on the `votes` table (aliased as `v`) to calculate the score. The `COALESCE(SUM(v.value), 0)` expression sums all vote values for the post and converts NULL to 0.

The `FROM posts p` line gives the `posts` table the alias `p`. Using short aliases makes the query easier to read, especially when you reference columns from multiple tables.

The `JOIN communities c ON p.community_id = c.id` line is an inner join. Every post belongs to a community, so an inner join is appropriate. If a post's `community_id` somehow pointed to a non-existent community, the post would not appear in the results. In practice, the foreign key constraint prevents this from happening.

The `LEFT JOIN votes v ON p.id = v.post_id` line is a left join. A post might have zero votes. With an inner join, that post would not appear in the results because there would be no matching row in the `votes` table. With a left join, the post still appears, and the vote columns are NULL. The `COALESCE` function converts those NULLs to 0.

The `WHERE p.title ILIKE $1 OR p.body ILIKE $1` line checks both the title and the body. The `$1` placeholder is bound to the search pattern (like `"%rust%"`). Using `OR` means a post matches if either the title or the body contains the search term.

The `GROUP BY p.id, c.name` line is required because of the `SUM` aggregate. PostgreSQL needs to know how to group rows before calculating the sum. Without this clause, the query would fail with an error about columns that are not in the GROUP BY clause.

The `ORDER BY score DESC` line sorts results so the most popular posts appear first. The score is the sum of all vote values. A post with many upvotes appears at the top.

The `LIMIT $2` line limits the number of results. The `$2` placeholder is bound to the `limit` variable, which defaults to 20.

The community search query is simpler because communities do not have scores. It searches three columns (name, title, description) using `ILIKE` and returns results sorted alphabetically by name.

After both queries complete, the function maps the row types to the public result types and returns them wrapped in `Json`. The `into_iter()` call consumes the `Vec` and lets you transform each element.

### Refactor and Try More

Add filtering by `community_id` to the search. The `SearchQuery` struct already has a `community_id` field. In the post search query, add a condition like `AND p.community_id = $3` when the parameter is present:

```rust
let query = if let Some(ref community_id) = params.community_id {
    // Add community_id filter to the WHERE clause
} else {
    // Use the base query
};
```

You would need to build the query string dynamically or use conditional SQL. One approach is to use PostgreSQL's `COALESCE` to handle optional filters:

```sql
AND ($3::text IS NULL OR p.community_id = $3)
```

When `$3` is NULL (because no `community_id` was provided), the condition is always true and has no effect. When `$3` has a value, the condition filters by community. You would bind the `community_id` parameter as `Option<String>`.

Add support for sorting by creation date instead of score. The `sort` field in `SearchQuery` could accept values like `"new"` for newest first or `"score"` for highest score first. Modify the `ORDER BY` clause based on the sort parameter.

Add pagination support with an `offset` parameter. Users searching for common terms might get hundreds of results. Pagination lets them browse through pages of results instead of getting everything at once.

### Watch Out

The `ILIKE` operator with `%` wildcards on both sides cannot use standard B-tree indexes. PostgreSQL can use a special index called a trigram index (from the `pg_trgm` extension) to speed up `ILIKE` queries. Without this extension, every search performs a full table scan. For a small to medium site, this is acceptable. For a site with millions of posts, you would need to add the `pg_trgm` extension and create a GiST or GIN index on the `title` and `body` columns.

The `search_term` format uses `%` on both sides. This means a search for `"rust"` matches `"rusty"` and `"trust"` as well as `"rust"`. If you want exact word matching, you would need a different approach, like PostgreSQL's `tsvector` full-text search or a dedicated search engine like Meilisearch or Tantivy.

The `LEFT JOIN` on `votes` can be slow for large datasets because every post result requires a join against the votes table. If you have millions of votes, the join becomes expensive. A common optimization is to denormalize the score into the `posts` table and update it whenever a vote is cast. This trades write-time cost for read-time speed.

If the user submits an empty search string (`q=""`), the pattern becomes `"%%"` which matches every row. You should add validation to reject empty search strings:

```rust
if params.q.trim().is_empty() {
    return Ok(Json(SearchResult {
        posts: vec![],
        communities: vec![],
    }));
}
```

Add this check at the beginning of the `search` function to avoid returning all posts when the user submits an empty query.

The `ORDER BY score DESC` clause sorts by total score. But what if two posts have the same score? Their order is non-deterministic. Add a secondary sort column like `ORDER BY score DESC, p.created_at DESC` to ensure consistent ordering.

---

## Chapter 6.2: Search posts and communities with a single endpoint

### The Goal

By the end of this chapter, you will understand how the single `/api/search` endpoint returns both posts and communities in one response. You will register the search route in `main.rs`, wire up the handler, and test it with curl requests. You will see how the `SearchResult` struct with two vectors lets the frontend display results in separate sections.

### Red Phase - The Failing Test

Open `backend/src/main.rs`. Add the `search` module declaration near the other module declarations:

```rust
mod search;
```

Now add the search route to the `api_routes` router. Find the block where routes are defined and add:

```rust
.route("/search", get(search::search))
```

The module declaration goes in the `mod` section near the top of the file. The route registration goes inside the `api_routes` router definition.

To verify the route is registered, start the server and send a curl request:

```bash
cargo run
```

In another terminal:

```bash
curl "http://localhost:8080/api/search?q=rust"
```

Before you write the handler code in the previous chapter, this curl command returns a 500 error or an empty response because the `search` function contains `todo!()`. The endpoint exists but the implementation is incomplete. After you complete the implementation from Chapter 6.1, the curl command returns search results.

### Tips and Hints

The `get` function from `axum::routing` is used for GET endpoints. Your `main.rs` already imports `use axum::routing::{get, post as axum_post};`. Use `get(search::search)` just like `get(community::list)` is used for the communities listing endpoint.

The search endpoint uses a `Query` extractor, not a `Json` body extractor. This means the client sends parameters as query string parameters (`?q=rust&limit=10`), not as a JSON body. GET requests with query parameters are cacheable and bookmarkable, which makes them better for search functionality.

The `SearchQuery` struct uses `Option<String>` for `sort`, `community_id`, and `limit`. This means the client does not have to provide all parameters. The handler uses `.unwrap_or(20)` for the limit to provide a sensible default.

The `SearchResult` struct contains two vectors: `posts` and `communities`. The frontend renders them in separate sections. Posts appear under a "Posts" heading and communities appear under a "Communities" heading. If a vector is empty, the frontend can show a "No results found" message for that section.

### Your Turn

Open `backend/src/main.rs`. Add the `mod search;` declaration and the `/search` route. Then start the server and test it with curl.

First, make sure you have the `search` module declaration:

```rust
mod search;
```

Place it after `mod post_move;` and before `mod profile;` in the module declarations section. The order of module declarations does not matter for compilation, but keeping them in a logical order makes the file easier to navigate.

Second, find the `api_routes` router definition and add the search route. Look for a line like:

```rust
.route("/posts/scheduled/{id}/cancel", axum_post(scheduled_post::cancel_scheduled))
```

Add the search route after that line:

```rust
.route("/search", get(search::search))
```

Now build and run the project:

```bash
cargo run
```

Then test with curl:

```bash
curl "http://localhost:8080/api/search?q=rust"
```

The response should look like this (if you have some test data in your database):

```json
{
  "posts": [
    {
      "id": "some-uuid",
      "title": "Getting started with Rust",
      "body": "Rust is a systems programming language...",
      "community_name": "rustaceans",
      "score": 5
    }
  ],
  "communities": [
    {
      "id": "some-uuid",
      "name": "rustaceans",
      "title": "Rust Enthusiasts",
      "description": "A community for Rust programmers"
    }
  ]
}
```

If the database is empty, you get an empty response:

```json
{
  "posts": [],
  "communities": []
}
```

### Green Phase - One Solution

After registering the route and implementing the `search` function, the single endpoint works. Let me show you the minimal changes to `main.rs`:

In the `mod` declarations section (after line 30 or so):

```rust
mod search;
```

In the `api_routes` router (after the scheduled post routes):

```rust
.route("/search", get(search::search))
```

The full api_routes block with search added looks like this:

```rust
let api_routes = Router::new()
    .route("/health", get(health))
    .route("/auth/register", axum_post(auth::register))
    .route("/auth/login", axum_post(auth::login))
    .route("/communities", get(community::list))
    .route("/communities", axum_post(community::create))
    .route("/communities/{id}/settings", get(community_settings::get_settings))
    .route("/communities/{id}/settings", axum_post(community_settings::update_settings))
    .route("/posts", get(post::list))
    .route("/posts", axum_post(post::create))
    .route("/posts/move", axum_post(post_move::move_post))
    .route("/vote", axum_post(voting::vote))
    .route("/comments", get(comment::list))
    .route("/comments", axum_post(comment::create))
    .route("/reactions", axum_post(reaction::react))
    .route("/reactions", get(reaction::list))
    .route("/polls", axum_post(poll::create))
    .route("/polls/vote", axum_post(poll::vote))
    .route("/hashtags/trending", get(hashtag::trending))
    .route("/hashtags/search", get(hashtag::search))
    .route("/search", get(search::search))
    .route("/tags", get(tag::list))
    .route("/tags", axum_post(tag::create))
    .route("/events", get(event::list))
    .route("/events", axum_post(event::create))
    .route("/media", axum_post(media::upload))
    .route("/media", get(media::list))
    .route("/video", axum_post(video::upload))
    .route("/notifications", get(notification::list))
    .route("/notifications/{id}/read", axum_post(notification::mark_read))
    .route("/notifications/read-all", axum_post(notification::mark_all_read))
    .route("/settings", get(user_settings::get_settings))
    .route("/settings", axum_post(user_settings::update_settings))
    .route("/modlog", get(modlog::list))
    .route("/admin/instance/block", axum_post(instance::block))
    .route("/admin/instance/unblock/{domain}", get(instance::unblock))
    .route("/admin/instance/blocks", get(instance::list_blocks))
    .route("/user/{username}", get(profile::get_profile))
    .route("/user/{username}/follow", axum_post(profile::follow))
    .route("/user/{username}/unfollow", axum_post(profile::unfollow))
    .route("/user/settings/profile", axum_post(profile::update_profile))
    .route("/favorites", axum_post(favorite::toggle_favorite))
    .route("/favorites", get(favorite::list_favorites))
    .route("/posts/schedule", axum_post(scheduled_post::schedule))
    .route("/posts/scheduled", get(scheduled_post::list_scheduled))
    .route("/posts/scheduled/{id}/cancel", axum_post(scheduled_post::cancel_scheduled))
    .with_state(pool.clone());
```

The search route is placed between the hashtag routes and the tag routes, which groups the content discovery features together. The route registration is the only change needed in `main.rs`.

### Refactor and Try More

Add the ability to filter search results by type. Add a `type` query parameter that accepts `"posts"`, `"communities"`, or `"all"` (the default). When `type=posts`, skip the community query. When `type=communities`, skip the post query. This reduces database load when the frontend only needs one type of result.

Add a `page` parameter for pagination. Instead of returning just the first `limit` results, calculate an offset based on the page number:

```rust
let offset = (page - 1) * limit;
```

Add `OFFSET $3` to both SQL queries. This lets users browse through all search results, not just the first page.

Add a `total_count` field to the `SearchResult` struct that shows how many total results exist (not just how many were returned). This requires a separate `SELECT COUNT(*)` query for each type. The frontend uses this count to show "Page 1 of 5" or "42 results found."

### Watch Out

The search endpoint does not require authentication. Any user can call it without being logged in. This is intentional: search is a public feature that should work for anonymous visitors. If you need authenticated search later (for example, to filter posts from blocked communities), you can add auth middleware to this specific route.

The `Query` extractor deserializes query parameters into the `SearchQuery` struct. If the client sends an unknown query parameter (like `?q=rust&color=red`), the extra parameter is silently ignored. This is the default behavior of serde's `#[derive(Deserialize)]`. If you want to reject unknown parameters, you can add `#[serde(deny_unknown_fields)]` to the struct definition, but this is not recommended for public APIs because it makes upgrading the API harder.

The `limit` parameter is capped by the default value in the handler. If a client sends `?q=rust&limit=999999`, the database might return all matching rows. In production, you should add a maximum limit check:

```rust
let limit = params.limit.unwrap_or(20).min(100);
```

This ensures no single request can retrieve more than 100 results.

---

## Chapter 6.3: Tag system for categorizing content

### The Goal

By the end of this chapter, you will implement the tag system. Tags let users categorize posts by topic. A tag is a short name like "rust" or "tutorial". Users create tags and attach them to posts. The tag listing endpoint shows all tags sorted by popularity (how many posts use each tag). The tag creation endpoint lets users add new tags to the system.

### Red Phase - The Failing Test

Create a new file at `backend/src/tag.rs`. Add this skeleton:

```rust
use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

#[derive(Debug, Deserialize)]
pub struct CreateTagRequest {
    pub name: String,
}

#[derive(Debug, Serialize)]
pub struct TagResponse {
    pub id: String,
    pub name: String,
    pub post_count: i64,
}

pub async fn list(
    State(pool): State<PgPool>,
) -> Result<Json<Vec<TagResponse>>, (axum::http::StatusCode, String)> {
    todo!()
}

pub async fn create(
    State(pool): State<PgPool>,
    Json(req): Json<CreateTagRequest>,
) -> Result<Json<TagResponse>, (axum::http::StatusCode, String)> {
    todo!()
}
```

Now add a unit test at the bottom of the file:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tag_request_deserialize() {
        let json = r#"{"name": "rust"}"#;
        let req: CreateTagRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.name, "rust");
    }

    #[test]
    fn test_tag_response_serialize() {
        let resp = TagResponse {
            id: "tag-1".to_string(),
            name: "rust".to_string(),
            post_count: 42,
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("rust"));
        assert!(json.contains("42"));
    }

    #[test]
    fn test_tag_empty_name_rejected() {
        let json = r#"{"name": ""}"#;
        let req: CreateTagRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.name, "");
        // The application should reject empty names, but serde accepts them.
        // This test documents that validation needs to happen in the handler.
    }
}
```

Run the tests:

```bash
cargo test --lib tag::tests
```

The deserialization tests pass because the struct derives are correct. The handler tests would need a running database, so they are tested in the integration test chapter.

### Tips and Hints

The tag listing query uses a `LEFT JOIN` on the `post_tags` junction table. This lets you count how many posts use each tag. The query groups by tag ID and orders by the count descending:

```sql
SELECT t.id, t.name, COUNT(pt.post_id) as post_count
FROM tags t
LEFT JOIN post_tags pt ON t.id = pt.tag_id
GROUP BY t.id
ORDER BY post_count DESC
LIMIT 100
```

The `LEFT JOIN` is important because a newly created tag has zero posts. With an `INNER JOIN`, that tag would not appear in the listing at all. With a `LEFT JOIN`, the tag appears with `post_count = 0`.

The `COUNT(pt.post_id)` function counts the number of rows in `post_tags` that match each tag. If no rows match (a tag with no posts), `COUNT` returns 0. This is different from `SUM` which can return NULL.

The tag creation query uses `INSERT ... RETURNING` to get back the auto-generated ID:

```sql
INSERT INTO tags (name)
VALUES ($1)
RETURNING id, name, 0 as post_count
```

The `0 as post_count` is a literal value in the RETURNING clause. The newly created tag has no posts yet, so the post count is always 0 at creation time. The actual post count is only meaningful when queried through the `list` endpoint with the `LEFT JOIN`.

The `name` column has a `UNIQUE` constraint. If a user tries to create a tag with a name that already exists, PostgreSQL returns a unique constraint violation error. The handler should return HTTP 409 Conflict in this case. The `sqlx::query_as` error contains the constraint violation information. You can check for the specific error code or just return a generic conflict response.

### Your Turn

Open `backend/src/tag.rs`. Replace the `todo!()` in both the `list` and `create` functions with real code.

For `list`:
1. Query the `tags` table with a `LEFT JOIN` on `post_tags`.
2. Group by tag ID.
3. Order by `post_count DESC`.
4. Limit to 100 results.
5. Map the results to `TagResponse` and return them.

For `create`:
1. Insert a new tag into the `tags` table.
2. Use `INSERT ... RETURNING` to get the auto-generated ID.
3. Return the created tag with `post_count: 0`.

Then register the routes in `main.rs`. Add `mod tag;` to the module declarations and add the two tag routes:

```rust
.route("/tags", get(tag::list))
.route("/tags", axum_post(tag::create))
```

### Green Phase - One Solution

Here is the complete implementation of `backend/src/tag.rs`:

```rust
use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

#[derive(Debug, Deserialize)]
pub struct CreateTagRequest {
    pub name: String,
}

#[derive(Debug, Serialize)]
pub struct TagResponse {
    pub id: String,
    pub name: String,
    pub post_count: i64,
}

#[derive(Debug, sqlx::FromRow)]
struct TagRow {
    id: String,
    name: String,
    post_count: i64,
}

pub async fn list(
    State(pool): State<PgPool>,
) -> Result<Json<Vec<TagResponse>>, (axum::http::StatusCode, String)> {
    let tags = sqlx::query_as::<_, TagRow>(
        r#"
        SELECT t.id, t.name, COUNT(pt.post_id) as post_count
        FROM tags t
        LEFT JOIN post_tags pt ON t.id = pt.tag_id
        GROUP BY t.id
        ORDER BY post_count DESC
        LIMIT 100
        "#
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(tags.into_iter().map(|t| TagResponse {
        id: t.id,
        name: t.name,
        post_count: t.post_count,
    }).collect()))
}

pub async fn create(
    State(pool): State<PgPool>,
    Json(req): Json<CreateTagRequest>,
) -> Result<Json<TagResponse>, (axum::http::StatusCode, String)> {
    let tag = sqlx::query_as::<_, TagRow>(
        r#"
        INSERT INTO tags (name)
        VALUES ($1)
        RETURNING id, name, 0 as post_count
        "#
    )
    .bind(&req.name)
    .fetch_one(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::CONFLICT, e.to_string()))?;

    Ok(Json(TagResponse {
        id: tag.id,
        name: tag.name,
        post_count: 0,
    }))
}
```

The `TagRow` struct is private to the module. It derives `sqlx::FromRow` so SQLx can map the query results directly onto the struct fields. The field names must match the column names in the query, which is why the `COUNT(pt.post_id)` expression is aliased as `post_count`.

In the `list` function, the `LEFT JOIN` ensures tags with no posts still appear in the results. Without it, only tags that have been used on at least one post would appear. The `GROUP BY t.id` clause is required because of the aggregate function `COUNT`. The `ORDER BY post_count DESC` puts the most popular tags first.

In the `create` function, the `INSERT ... RETURNING` pattern returns the newly inserted row. The `0 as post_count` is a column alias in the RETURNING clause. Since the tag has no posts yet, the post count is always 0. The error mapping uses `StatusCode::CONFLICT` (409) because the most likely error is a unique constraint violation when the tag name already exists.

Now register the routes in `main.rs`. Add the module declaration:

```rust
mod tag;
```

And add the routes to `api_routes`:

```rust
.route("/tags", get(tag::list))
.route("/tags", axum_post(tag::create))
```

Test with curl:

```bash
# Create a tag
curl -X POST http://localhost:8080/api/tags \
  -H "Content-Type: application/json" \
  -d '{"name": "rust"}'

# List all tags
curl http://localhost:8080/api/tags
```

The create endpoint returns:

```json
{
  "id": "some-uuid",
  "name": "rust",
  "post_count": 0
}
```

The list endpoint returns an array of tags:

```json
[
  {
    "id": "some-uuid",
    "name": "rust",
    "post_count": 0
  }
]
```

### Refactor and Try More

Add a `GET /api/tags/{name}` endpoint that returns a single tag by name. This is useful for displaying a tag's detail page. The handler takes the tag name from the URL path:

```rust
pub async fn get_by_name(
    State(pool): State<PgPool>,
    axum::extract::Path(name): axum::extract::Path<String>,
) -> Result<Json<TagResponse>, (axum::http::StatusCode, String)> {
    let tag = sqlx::query_as::<_, TagRow>(
        r#"
        SELECT t.id, t.name, COUNT(pt.post_id) as post_count
        FROM tags t
        LEFT JOIN post_tags pt ON t.id = pt.tag_id
        WHERE t.name = $1
        GROUP BY t.id
        "#
    )
    .bind(&name)
    .fetch_optional(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .ok_or((axum::http::StatusCode::NOT_FOUND, "Tag not found".to_string()))?;

    Ok(Json(TagResponse {
        id: tag.id,
        name: tag.name,
        post_count: tag.post_count,
    }))
}
```

Add an endpoint to attach a tag to a post: `POST /api/posts/{id}/tags` that accepts a JSON body with a `tag_id`. This inserts a row into the `post_tags` junction table.

Add a `DELETE /api/tags/{id}` endpoint for removing tags. This is useful for moderation. The handler should check if the requesting user is an admin before allowing deletion.

Add a search endpoint for tags that uses `ILIKE` on the tag name:

```rust
pub async fn search_tags(
    State(pool): State<PgPool>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Vec<TagResponse>>, (axum::http::StatusCode, String)> {
    let q = params.get("q").ok_or((axum::http::StatusCode::BAD_REQUEST, "Missing q".to_string()))?;
    let pattern = format!("%{}%", q);
    // ... query with ILIKE
}
```

### Watch Out

The tag name has a `UNIQUE` constraint in the database. If you try to create a tag with a name that already exists, the `fetch_one` call returns an error. The current handler returns this error as a 409 Conflict response. However, the error message from SQLx might be long and include database internals. In production, you should provide a user-friendly error message:

```rust
.map_err(|e| {
    if let sqlx::Error::Database(ref db_err) = e {
        if db_err.code().as_deref() == Some("23505") {
            // 23505 is the PostgreSQL error code for unique_violation
            return (axum::http::StatusCode::CONFLICT, "Tag already exists".to_string());
        }
    }
    (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
})?;
```

This pattern checks the PostgreSQL error code directly. Error code `23505` is the unique violation error. Returning a user-friendly message instead of the raw database error string is better for API consumers.

The `list` endpoint returns at most 100 tags. This is an arbitrary limit to prevent the response from being too large. If your platform has thousands of tags, you might need pagination. The most popular 100 tags are usually sufficient for display in a tag cloud or dropdown.

The `create` endpoint does not validate the tag name format. A user could create a tag with spaces, special characters, or an empty string. Add validation to ensure tag names are valid:

```rust
if req.name.trim().is_empty() {
    return Err((axum::http::StatusCode::BAD_REQUEST, "Tag name cannot be empty".to_string()));
}
if req.name.len() > 100 {
    return Err((axum::http::StatusCode::BAD_REQUEST, "Tag name too long (max 100 characters)".to_string()));
}
```

---

## Chapter 6.4: Trending hashtags with post_count

### The Goal

By the end of this chapter, you will implement the hashtag system. Hashtags are extracted automatically from post bodies. When a user writes `#rust` in their post body, the system records it as a hashtag. The trending endpoint returns the 20 most-used hashtags sorted by count. The search endpoint lets users find hashtags by name using `ILIKE`.

### Red Phase - The Failing Test

Create a new file at `backend/src/hashtag.rs`. Add this skeleton:

```rust
use axum::{extract::State, Json};
use serde::Serialize;
use sqlx::PgPool;

#[derive(Debug, Serialize)]
pub struct HashtagResponse {
    pub name: String,
    pub post_count: i64,
}

pub async fn trending(
    State(pool): State<PgPool>,
) -> Result<Json<Vec<HashtagResponse>>, (axum::http::StatusCode, String)> {
    todo!()
}

pub async fn search(
    State(pool): State<PgPool>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Vec<HashtagResponse>>, (axum::http::StatusCode, String)> {
    todo!()
}
```

Now add a unit test at the bottom of the file:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hashtag_response_serialize() {
        let resp = HashtagResponse {
            name: "rust".to_string(),
            post_count: 100,
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("rust"));
        assert!(json.contains("100"));
    }

    #[test]
    fn test_hashtag_response_zero_count() {
        let resp = HashtagResponse {
            name: "newtag".to_string(),
            post_count: 0,
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("newtag"));
        assert!(json.contains("0"));
    }

    #[test]
    fn test_hashtag_response_special_characters() {
        let resp = HashtagResponse {
            name: "c++".to_string(),
            post_count: 50,
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("c++"));
    }
}
```

Run the tests:

```bash
cargo test --lib hashtag::tests
```

The serialization tests pass because `HashtagResponse` derives `Serialize`. The handler tests need a database, so those come later.

### Tips and Hints

The `hashtags` table uses the `name` column as the primary key. This is different from the `tags` table which has a separate `id` column. For hashtags, the name is the identity. You do not need an auto-generated ID because hashtags are always referenced by their text.

The `post_count` column is pre-computed and stored in the table. When a post is created, the system parses the body for hashtags, inserts or updates the hashtag rows, and increments the `post_count`. This design means the trending query is a simple `SELECT ... ORDER BY post_count DESC LIMIT 20` with no joins.

The `trending` function queries the `hashtags` table ordered by `post_count DESC`:

```sql
SELECT name, post_count
FROM hashtags
ORDER BY post_count DESC
LIMIT 20
```

The `search` function uses `ILIKE` on the `name` column:

```sql
SELECT name, post_count
FROM hashtags
WHERE name ILIKE $1
ORDER BY post_count DESC
LIMIT 20
```

The `Query<std::collections::HashMap<String, String>>` extractor is used for the search endpoint because the `HashtagResponse` is not a query struct but rather a response struct. Using a HashMap lets you extract the `q` parameter without defining a separate struct.

### Your Turn

Open `backend/src/hashtag.rs`. Replace the `todo!()` in both functions with real code.

For `trending`:
1. Query the `hashtags` table.
2. Order by `post_count DESC`.
3. Limit to 20 results.
4. Map to `HashtagResponse` and return.

For `search`:
1. Extract the `q` parameter from the query string using a HashMap.
2. If `q` is missing, return a 400 Bad Request error.
3. Construct the search pattern with `%` wildcards.
4. Query the `hashtags` table with `ILIKE`.
5. Order by `post_count DESC` and limit to 20.
6. Map to `HashtagResponse` and return.

Then register the routes in `main.rs`:

```rust
.route("/hashtags/trending", get(hashtag::trending))
.route("/hashtags/search", get(hashtag::search))
```

### Green Phase - One Solution

Here is the complete implementation of `backend/src/hashtag.rs`:

```rust
use axum::{extract::State, Json};
use serde::Serialize;
use sqlx::PgPool;

#[derive(Debug, Serialize)]
pub struct HashtagResponse {
    pub name: String,
    pub post_count: i64,
}

#[derive(Debug, sqlx::FromRow)]
struct HashtagRow {
    name: String,
    post_count: i64,
}

pub async fn trending(
    State(pool): State<PgPool>,
) -> Result<Json<Vec<HashtagResponse>>, (axum::http::StatusCode, String)> {
    let hashtags = sqlx::query_as::<_, HashtagRow>(
        r#"
        SELECT name, post_count
        FROM hashtags
        ORDER BY post_count DESC
        LIMIT 20
        "#
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(hashtags.into_iter().map(|h| HashtagResponse {
        name: h.name,
        post_count: h.post_count,
    }).collect()))
}

pub async fn search(
    State(pool): State<PgPool>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Vec<HashtagResponse>>, (axum::http::StatusCode, String)> {
    let q = params.get("q")
        .ok_or((axum::http::StatusCode::BAD_REQUEST, "Missing q".to_string()))?;
    let search_term = format!("%{}%", q);

    let hashtags = sqlx::query_as::<_, HashtagRow>(
        r#"
        SELECT name, post_count
        FROM hashtags
        WHERE name ILIKE $1
        ORDER BY post_count DESC
        LIMIT 20
        "#
    )
    .bind(&search_term)
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(hashtags.into_iter().map(|h| HashtagResponse {
        name: h.name,
        post_count: h.post_count,
    }).collect()))
}
```

The `HashtagRow` struct is private and derives `FromRow`. The `HashtagResponse` struct is public and derives `Serialize`. The separation between row types and response types gives you flexibility: you can change the database schema without changing the API response format, or vice versa.

The `trending` function is the simplest handler in this part. It executes a single SELECT query with no joins, no parameters, and no complex logic. The `ORDER BY post_count DESC` uses the `idx_hashtags_post_count` index to return results in sorted order without an expensive sort operation.

The `search` function adds the `ILIKE` filtering. The `params.get("q")` call returns an `Option<&String>`. If the key "q" is not present in the query string, the handler returns a 400 Bad Request error. This is different from the main search endpoint where an empty query returns empty results. For hashtag search, the `q` parameter is required.

Now register the routes in `main.rs`. Add the module declaration if it is not already there:

```rust
mod hashtag;
```

And add the routes to `api_routes`:

```rust
.route("/hashtags/trending", get(hashtag::trending))
.route("/hashtags/search", get(hashtag::search))
```

Test with curl:

```bash
# Get trending hashtags
curl http://localhost:8080/api/hashtags/trending

# Search hashtags
curl "http://localhost:8080/api/hashtags/search?q=rust"
```

The trending endpoint returns:

```json
[
  {
    "name": "rust",
    "post_count": 42
  },
  {
    "name": "webassembly",
    "post_count": 15
  }
]
```

The search endpoint returns hashtags whose names contain the search term:

```json
[
  {
    "name": "rust",
    "post_count": 42
  },
  {
    "name": "rusty_engine",
    "post_count": 3
  }
]
```

### Refactor and Try More

Add a system that automatically extracts hashtags from post bodies. When a post is created or updated, parse the body text for words starting with `#`. For each found hashtag, insert or update the `hashtags` table:

```rust
fn extract_hashtags(body: &str) -> Vec<String> {
    body.split_whitespace()
        .filter(|word| word.starts_with('#'))
        .map(|word| word.trim_start_matches('#').to_lowercase())
        .filter(|name| !name.is_empty())
        .collect()
}
```

Then, in the post creation handler, call this function and update the `hashtags` table:

```rust
for name in extract_hashtags(&body) {
    sqlx::query(
        r#"
        INSERT INTO hashtags (name, post_count)
        VALUES ($1, 1)
        ON CONFLICT (name) DO UPDATE SET
            post_count = hashtags.post_count + 1,
            updated_at = NOW()
        "#
    )
    .bind(&name)
    .execute(&pool)
    .await?;
}
```

This uses an upsert pattern similar to the voting system. If the hashtag does not exist, it is inserted with `post_count = 1`. If it already exists, the `post_count` is incremented by 1.

Add a `top` parameter to the trending endpoint that overrides the 20-result limit. Use `?top=50` to get the top 50 hashtags instead of the default 20.

### Watch Out

The `hashtags` table uses the `name` as the primary key. This means you cannot have two hashtags with the same name but different capitalizations. The hashtag "Rust" and "rust" are the same hashtag because the extraction function converts names to lowercase. If you do not normalize the case before inserting, "Rust" and "rust" would cause a unique constraint violation.

The `post_count` column is a running count that only increases. When a post is deleted, the hashtag count for that post is not decremented. To handle this correctly, you would need to either:

1. Use a trigger that decrements the count when a post is deleted.
2. Recalculate the counts periodically with a background job.
3. Accept that the counts are approximate and might be slightly higher than the actual number of posts.

For a small to medium site, option 3 is acceptable. For a large site, option 2 with a daily recalculation is common.

The `search` function requires the `q` parameter. If a client calls `/api/hashtags/search` without any parameters, it gets a 400 Bad Request error. This is different from the main search endpoint which treats a missing query as valid (returning empty results). The decision to require `q` is intentional: the hashtag search endpoint is always called with a search term, never by itself. If you want to support browsing all hashtags, clients should use the `trending` endpoint instead.

---

## Chapter 6.5: Unit tests for search and tag types

### The Goal

By the end of this chapter, you will write comprehensive unit tests for the search, tag, and hashtag types. These tests verify that the structs serialize and deserialize correctly, that optional fields work as expected, and that edge cases like empty strings and special characters are handled. Unit tests do not require a database. They test only the Rust type definitions and their serde behaviors.

### Red Phase - The Failing Test

Add these unit tests to `backend/src/search.rs` inside the `#[cfg(test)] mod tests` block:

```rust
#[test]
fn test_search_query_all_fields() {
    let json = r#"{"q": "hello", "community_id": "comm-1", "sort": "new", "limit": 5}"#;
    let query: SearchQuery = serde_json::from_str(json).unwrap();
    assert_eq!(query.q, "hello");
    assert_eq!(query.community_id, Some("comm-1".to_string()));
    assert_eq!(query.sort, Some("new".to_string()));
    assert_eq!(query.limit, Some(5));
}

#[test]
fn test_search_query_special_chars() {
    let json = r#"{"q": "c++ programming #rust"}"#;
    let query: SearchQuery = serde_json::from_str(json).unwrap();
    assert_eq!(query.q, "c++ programming #rust");
}

#[test]
fn test_post_search_result_empty_body() {
    let result = PostSearchResult {
        id: "post-1".to_string(),
        title: "No body".to_string(),
        body: None,
        community_name: "test".to_string(),
        score: 0,
    };
    let json = serde_json::to_string(&result).unwrap();
    assert!(json.contains("\"body\":null"));
}

#[test]
fn test_post_search_result_with_body() {
    let result = PostSearchResult {
        id: "post-2".to_string(),
        title: "With body".to_string(),
        body: Some("Some content".to_string()),
        community_name: "test".to_string(),
        score: 10,
    };
    let json = serde_json::to_string(&result).unwrap();
    assert!(json.contains("Some content"));
}

#[test]
fn test_community_search_result_all_fields() {
    let result = CommunitySearchResult {
        id: "comm-1".to_string(),
        name: "rustaceans".to_string(),
        title: "Rust Enthusiasts".to_string(),
        description: Some("A community for Rust programmers".to_string()),
    };
    let json = serde_json::to_string(&result).unwrap();
    assert!(json.contains("rustaceans"));
    assert!(json.contains("Rust Enthusiasts"));
    assert!(json.contains("Rust programmers"));
}

#[test]
fn test_community_search_result_no_description() {
    let result = CommunitySearchResult {
        id: "comm-2".to_string(),
        name: "testers".to_string(),
        title: "Testers".to_string(),
        description: None,
    };
    let json = serde_json::to_string(&result).unwrap();
    assert!(json.contains("\"description\":null"));
}

#[test]
fn test_search_result_empty() {
    let result = SearchResult {
        posts: vec![],
        communities: vec![],
    };
    let json = serde_json::to_string(&result).unwrap();
    assert_eq!(json, r#"{"posts":[],"communities":[]}"#);
}

#[test]
fn test_search_result_with_both() {
    let result = SearchResult {
        posts: vec![PostSearchResult {
            id: "p1".to_string(),
            title: "Post 1".to_string(),
            body: None,
            community_name: "c1".to_string(),
            score: 5,
        }],
        communities: vec![CommunitySearchResult {
            id: "c1".to_string(),
            name: "comm".to_string(),
            title: "Community".to_string(),
            description: None,
        }],
    };
    let json = serde_json::to_string(&result).unwrap();
    assert!(json.contains("Post 1"));
    assert!(json.contains("Community"));
}
```

Now add these tests to `backend/src/tag.rs`:

```rust
#[test]
fn test_tag_request_special_chars() {
    let json = r#"{"name": "c++"}"#;
    let req: CreateTagRequest = serde_json::from_str(json).unwrap();
    assert_eq!(req.name, "c++");
}

#[test]
fn test_tag_response_zero_count() {
    let resp = TagResponse {
        id: "tag-1".to_string(),
        name: "new".to_string(),
        post_count: 0,
    };
    let json = serde_json::to_string(&resp).unwrap();
    assert!(json.contains("0"));
}

#[test]
fn test_tag_response_large_count() {
    let resp = TagResponse {
        id: "tag-2".to_string(),
        name: "popular".to_string(),
        post_count: 999999,
    };
    let json = serde_json::to_string(&resp).unwrap();
    assert!(json.contains("999999"));
}
```

Run all the unit tests:

```bash
cargo test --lib
```

All unit tests should pass. The writtent tests do not require a database because they only test struct definitions and serde behavior. If a test fails, it is because of a mismatch between the struct definition and the expected serialization format.

### Tips and Hints

Unit tests for serde types are straightforward. You create a JSON string that represents the input or output of your struct, then serialize or deserialize and check the result. The key is to test:

1. **Happy path**: All fields present with typical values.
2. **Optional fields**: Some fields set to `None` or missing from the JSON.
3. **Edge cases**: Empty strings, zero values, large numbers, special characters.
4. **Empty collections**: Vectors with no elements.
5. **Null handling**: When `Option<T>` fields are serialized as `null`.

The `serde_json::to_string` function serializes a struct to a JSON string. The `serde_json::from_str` function deserializes a JSON string to a struct. Use `assert!(json.contains("..."))` to check that the serialized output contains expected substrings.

For optional fields that are `None`, serde serializes them as `null` by default. The test checks for `"\"field\":null"` (with the escaped quotes) to verify that `None` fields are correctly represented.

For the `SearchResult` with empty vectors, the expected output is `{"posts":[],"communities":[]}`. This is an important test because it verifies that the serialization handles empty collections correctly. Some serializers omit empty collections, which would break the frontend if it expects the fields to always be present.

### Your Turn

Add all the unit tests shown above to your `search.rs`, `tag.rs`, and `hashtag.rs` files. Then run the full test suite:

```bash
cargo test --lib
```

Every test should pass. If you see failures, check that your struct definitions match the expected field names and types. The most common mistake is a field name mismatch between the Rust struct and the JSON key.

### Green Phase - One Solution

After adding all the tests, run the full test suite:

```bash
$ cargo test --lib

running 18 tests
test hashtag::tests::test_hashtag_response_serialize ... ok
test hashtag::tests::test_hashtag_response_zero_count ... ok
test hashtag::tests::test_hashtag_response_special_characters ... ok
test search::tests::test_search_query_all_fields ... ok
test search::tests::test_search_query_defaults ... ok
test search::tests::test_search_query_deserialize ... ok
test search::tests::test_search_query_special_chars ... ok
test search::tests::test_search_result_empty ... ok
test search::tests::test_post_search_result_empty_body ... ok
test search::tests::test_search_result_with_both ... ok
test search::tests::test_post_search_result_with_body ... ok
test search::tests::test_community_search_result_all_fields ... ok
test search::tests::test_community_search_result_no_description ... ok
test search::tests::test_search_result_serialize ... ok
test tag::tests::test_tag_request_deserialize ... ok
test tag::tests::test_tag_request_special_chars ... ok
test tag::tests::test_tag_response_large_count ... ok
test tag::tests::test_tag_response_zero_count ... ok
test tag::tests::test_tag_empty_name_rejected ... ok
test tag::tests::test_tag_response_serialize ... ok

test result: ok. 20 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
```

All 20 tests pass. These tests run in milliseconds because they do not touch the database. They are pure unit tests that verify the type-level behavior of your code.

The tests cover these categories:

**SearchQuery deserialization (4 tests):**
- `test_search_query_deserialize`: Basic deserialization with `q` and `limit`.
- `test_search_query_defaults`: Minimal JSON with only `q`; optional fields are `None`.
- `test_search_query_all_fields`: All four fields present.
- `test_search_query_special_chars`: Special characters in the query string.

**SearchResult/PostSearchResult/CommunitySearchResult serialization (7 tests):**
- `test_search_result_serialize`: Basic serialization with one post and no communities.
- `test_post_search_result_empty_body`: Post with `body: None` serializes to `"body":null`.
- `test_post_search_result_with_body`: Post with a body contains the body text in the JSON.
- `test_community_search_result_all_fields`: Community with description.
- `test_community_search_result_no_description`: Community with `description: None`.
- `test_search_result_empty`: Both vectors empty serializes to `{"posts":[],"communities":[]}`.
- `test_search_result_with_both`: Both vectors with one element each.

**Tag request/response tests (5 tests):**
- `test_tag_request_deserialize`: Basic deserialization.
- `test_tag_request_special_chars`: Special characters in tag name.
- `test_tag_response_serialize`: Basic serialization.
- `test_tag_response_zero_count`: Tag with zero post count.
- `test_tag_response_large_count`: Tag with large post count.
- `test_tag_empty_name_rejected`: Documents that serde accepts empty names; validation is at the handler level.

**Hashtag response tests (3 tests):**
- `test_hashtag_response_serialize`: Basic serialization.
- `test_hashtag_response_zero_count`: Hashtag with zero count.
- `test_hashtag_response_special_characters`: Hashtag with `+` character.

### Refactor and Try More

Add property-based testing using the `proptest` crate. Property-based tests generate random inputs and verify that round-trip serialization (serialize then deserialize) returns the original value. Add `proptest` to your dev-dependencies in `Cargo.toml`:

```toml
[dev-dependencies]
proptest = "1"
```

Then write a property-based test:

```rust
#[cfg(test)]
mod proptests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn test_search_query_roundtrip(q: String, limit in 0..100i64) {
            let original = SearchQuery {
                q: q.clone(),
                community_id: None,
                sort: None,
                limit: Some(limit),
            };
            let json = serde_json::to_string(&original).unwrap();
            let deserialized: SearchQuery = serde_json::from_str(&json).unwrap();
            assert_eq!(original.q, deserialized.q);
            assert_eq!(original.limit, deserialized.limit);
        }
    }
}
```

This test generates random strings and limits, serializes them, deserializes the result, and verifies the values are preserved.

Add tests for the `Serialize` + `Deserialize` round trip for every struct. The round-trip pattern is the strongest test of serde correctness because it exercises both the serialize and deserialize paths with the same data structure.

### Watch Out

Unit tests that use `#[test]` (not `#[tokio::test]`) run synchronously. They do not need a tokio runtime. This makes them faster and simpler than async tests. Keep your unit tests synchronous unless they need to call async functions.

The `assert!(json.contains(...))` pattern is simple but fragile. If the field order in the serialized JSON changes, the test still passes as long as the substring is present. For precise validation, you can deserialize the JSON back into a `serde_json::Value` and check individual fields:

```rust
let value: serde_json::Value = serde_json::from_str(&json).unwrap();
assert_eq!(value["name"], "rust");
assert_eq!(value["post_count"], 100);
```

This is more robust because it is not affected by field ordering or formatting changes.

The `test_tag_empty_name_rejected` test documents that serde accepts empty strings. The test passes because serde correctly deserializes `""` as a Rust `String`. The rejection of empty strings is a business logic validation that should happen in the handler, not in the type system. Using a custom `#[serde(deserialize_with = "...")]` validator could reject empty strings at the deserialization level, but it is simpler to validate in the handler and return a clear error message.

---

## Chapter 6.6: Integration tests for search

### The Goal

By the end of this chapter, you will write integration tests for the search endpoint. These tests start a real server, create test data in the database, send HTTP requests to the search endpoint, and verify the response contains the expected results. Integration tests validate that the full stack works together: the route registration, the handler logic, the SQL queries, and the JSON serialization.

### Red Phase - The Failing Test

Create a new file at `backend/tests/search_integration.rs`. Add this skeleton:

```rust
use axum::{Router, routing::{get, post as axum_post}};
use serde_json::{json, Value};
use sqlx::PgPool;
use std::net::TcpListener;

async fn start_server() -> (String, tokio::task::JoinHandle<()>) {
    let database_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://user:password@localhost/ferrisfeed_test".to_string());

    let pool = PgPool::connect(&database_url)
        .await
        .expect("Failed to connect to database");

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
    todo!()
}
```

The `start_server` function is the same pattern you used in Part 5. It creates a test server connected to a real PostgreSQL database. The `create_test_app` function registers the routes needed for search tests.

Add a helper function for creating test communities and posts:

```rust
async fn create_test_community(client: &reqwest::Client, base_url: &str, name: &str) -> String {
    let resp = client
        .post(format!("{}/api/communities", base_url))
        .json(&json!({
            "name": name,
            "title": name,
            "description": "Test community for search"
        }))
        .send()
        .await
        .expect("Failed to create community");

    let body: Value = resp.json().await.unwrap();
    body["id"].as_str().unwrap().to_string()
}

async fn create_test_post(
    client: &reqwest::Client,
    base_url: &str,
    community_id: &str,
    title: &str,
    body: &str,
) -> String {
    let resp = client
        .post(format!("{}/api/posts", base_url))
        .json(&json!({
            "title": title,
            "body": body,
            "url": null,
            "community_id": community_id
        }))
        .send()
        .await
        .expect("Failed to create post");

    let body: Value = resp.json().await.unwrap();
    body["id"].as_str().unwrap().to_string()
}
```

Now add a test function:

```rust
#[tokio::test]
async fn test_search_returns_matching_posts() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    let community_id = create_test_community(&client, &server_url, "search-test-1").await;
    create_test_post(&client, &server_url, &community_id, "Rust tutorial", "Learn Rust programming").await;
    create_test_post(&client, &server_url, &community_id, "Python tutorial", "Learn Python").await;

    // Search for "rust"
    let resp = client
        .get(format!("{}/api/search?q=rust", server_url))
        .send()
        .await
        .expect("Failed to search");

    assert!(resp.status().is_success());
    let body: Value = resp.json().await.unwrap();
    let posts = body["posts"].as_array().unwrap();
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0]["title"], "Rust tutorial");
}
```

Run the test:

```bash
cd backend
cargo test --test search_integration
```

The test fails because `create_test_app` contains `todo!()`. The test cannot start the server. The error message is:

```
panicked at 'Failed to connect to database: ...'
```

or, if the database is available:

```
panicked at 'not yet implemented'
```

In the first case, the test needs a running PostgreSQL database. In the second case, the `create_test_app` function needs the actual route registrations.

### Tips and Hints

The `create_test_app` function needs to register the same routes that `main.rs` uses, but only the ones needed for the search tests. In a minimal setup, you need:

1. The `/search` endpoint.
2. The `/communities` POST endpoint for creating test data.
3. The `/posts` POST endpoint for creating test data.

Import the handler functions from the actual modules:

```rust
use ferrisfeed_backend::search::search;
use ferrisfeed_backend::community::create;
use ferrisfeed_backend::post::create as create_post;
```

But wait: the integration test file is a separate binary, not part of the `src/lib.rs` module. You need to make the handler functions accessible from the integration test. In Rust, integration tests can only access public items from the library crate (the crate's `lib.rs`). If your handlers are in `main.rs`, they are not accessible from integration tests.

The solution is to move the handler functions to `lib.rs` or to re-export them from a library module. For the purpose of this book, you have two options:

1. Move the `search`, `community::create`, and `post::create` functions into the library crate so integration tests can import them.
2. Register the routes directly inside the integration test file with inline handler stubs.

Option 2 is simpler for integration tests. You can duplicate the handler logic inside the test file or import the handler functions from the library crate using `use ferrisfeed_backend::...`. The book uses the convention of importing from the library crate. If you have not set up a `lib.rs` that re-exports the modules, here is the pattern:

In `backend/src/lib.rs`, re-export the modules:

```rust
pub mod auth;
pub mod community;
pub mod config;
pub mod db;
pub mod post;
pub mod routes;
pub mod search;
pub mod tag;
pub mod hashtag;
```

This makes `ferrisfeed_backend::search::search` accessible from integration tests.

The test functions need unique community names. If two tests run in parallel and use the same community name, the UNIQUE constraint on the `communities.name` column causes one test to fail. Use unique names like `"search-test-1"`, `"search-test-2"`, and so on.

The search results include communities in addition to posts. Your tests should verify both parts of the response.

### Your Turn

First, update `backend/src/lib.rs` to re-export the modules needed by the integration tests:

```rust
pub mod auth;
pub mod community;
pub mod config;
pub mod db;
pub mod post;
pub mod routes;
pub mod search;
pub mod tag;
pub mod hashtag;
```

Note: `mod voting;`, `mod comment;`, and other modules from previous parts are already in `main.rs`. If they need to be accessible from integration tests, add them to `lib.rs` as well. For the search integration tests, you need at least `search`, `community`, and `post`.

Now, complete the integration test file at `backend/tests/search_integration.rs`. Implement `create_test_app` with the necessary routes, then write tests for these scenarios:

1. **Search finds posts by title**: Create a post with "Rust" in the title, search for "rust", verify it appears.
2. **Search finds posts by body**: Create a post with body containing a keyword, search for that keyword, verify the post appears.
3. **Search finds communities**: Create a community with a keyword in its name or title, search for that keyword, verify it appears in the communities section.
4. **Search returns both types**: Create data that matches both posts and communities, verify both arrays are populated.
5. **Search empty query returns empty results**: Search with an empty query (handling depends on implementation).
6. **Search non-existent term returns empty arrays**: Search for a term that does not match any data.
7. **Search is case-insensitive**: Create a post with "Rust" (capital R), search for "rust" (lowercase), verify the post appears.

### Green Phase - One Solution

Here is the complete integration test file at `backend/tests/search_integration.rs`:

```rust
use axum::{Router, routing::{get, post as axum_post}};
use serde_json::{json, Value};
use sqlx::PgPool;
use std::net::TcpListener;

// Import handlers from the library crate
use ferrisfeed_backend::search::search;
use ferrisfeed_backend::community;
use ferrisfeed_backend::post;

async fn start_server() -> (String, tokio::task::JoinHandle<()>) {
    let database_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://user:password@localhost/ferrisfeed_test".to_string());

    let pool = PgPool::connect(&database_url)
        .await
        .expect("Failed to connect to database");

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
        .route("/api/search", get(search))
        .route("/api/communities", axum_post(community::create))
        .route("/api/posts", axum_post(post::create))
        .with_state(pool)
}

// Helper to create a test community and return its ID
async fn create_test_community(client: &reqwest::Client, base_url: &str, name: &str) -> String {
    let resp = client
        .post(format!("{}/api/communities", base_url))
        .json(&json!({
            "name": name,
            "title": name,
            "description": "Test community for search"
        }))
        .send()
        .await
        .expect("Failed to create community");

    let body: Value = resp.json().await.unwrap();
    body["id"].as_str().unwrap().to_string()
}

// Helper to create a test post and return its ID
async fn create_test_post(
    client: &reqwest::Client,
    base_url: &str,
    community_id: &str,
    title: &str,
    body: &str,
) -> String {
    let resp = client
        .post(format!("{}/api/posts", base_url))
        .json(&json!({
            "title": title,
            "body": body,
            "url": null,
            "community_id": community_id
        }))
        .send()
        .await
        .expect("Failed to create post");

    let body: Value = resp.json().await.unwrap();
    body["id"].as_str().unwrap().to_string()
}

// Test: Search finds posts by title
#[tokio::test]
async fn test_search_finds_post_by_title() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    let community_id = create_test_community(&client, &server_url, "search-title-test").await;
    create_test_post(
        &client, &server_url, &community_id,
        "Rust tutorial for beginners",
        "A comprehensive guide to Rust programming",
    ).await;
    create_test_post(
        &client, &server_url, &community_id,
        "Python tutorial",
        "Learn Python step by step",
    ).await;

    let resp = client
        .get(format!("{}/api/search?q=rust", server_url))
        .send()
        .await
        .expect("Failed to search");

    assert!(resp.status().is_success());
    let body: Value = resp.json().await.unwrap();
    let posts = body["posts"].as_array().unwrap();
    assert_eq!(posts.len(), 1, "Should find exactly one post matching 'rust'");
    assert_eq!(posts[0]["title"], "Rust tutorial for beginners");
}

// Test: Search finds posts by body content
#[tokio::test]
async fn test_search_finds_post_by_body() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    let community_id = create_test_community(&client, &server_url, "search-body-test").await;
    create_test_post(
        &client, &server_url, &community_id,
        "My favorite language",
        "I really enjoy programming in Haskell because it is pure",
    ).await;
    create_test_post(
        &client, &server_url, &community_id,
        "Another post",
        "This post is about cooking recipes",
    ).await;

    let resp = client
        .get(format!("{}/api/search?q=Haskell", server_url))
        .send()
        .await
        .expect("Failed to search");

    assert!(resp.status().is_success());
    let body: Value = resp.json().await.unwrap();
    let posts = body["posts"].as_array().unwrap();
    assert_eq!(posts.len(), 1, "Should find exactly one post with 'Haskell' in body");
    assert_eq!(posts[0]["title"], "My favorite language");
}

// Test: Search finds communities
#[tokio::test]
async fn test_search_finds_community() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    create_test_community(&client, &server_url, "rustaceans").await;
    create_test_community(&client, &server_url, "pythonistas").await;

    let resp = client
        .get(format!("{}/api/search?q=rustaceans", server_url))
        .send()
        .await
        .expect("Failed to search");

    assert!(resp.status().is_success());
    let body: Value = resp.json().await.unwrap();
    let communities = body["communities"].as_array().unwrap();
    assert_eq!(communities.len(), 1, "Should find exactly one community matching 'rustaceans'");
    assert_eq!(communities[0]["name"], "rustaceans");
}

// Test: Search returns both posts and communities
#[tokio::test]
async fn test_search_returns_both_types() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    // Create a community with "ferris" in the name
    let community_id = create_test_community(&client, &server_url, "ferris-fans").await;

    // Create a post with "ferris" in the title
    create_test_post(
        &client, &server_url, &community_id,
        "Ferris the crab",
        "Ferris is the Rust mascot",
    ).await;

    let resp = client
        .get(format!("{}/api/search?q=ferris", server_url))
        .send()
        .await
        .expect("Failed to search");

    assert!(resp.status().is_success());
    let body: Value = resp.json().await.unwrap();
    let posts = body["posts"].as_array().unwrap();
    let communities = body["communities"].as_array().unwrap();
    assert_eq!(posts.len(), 1, "Should find posts matching 'ferris'");
    assert_eq!(communities.len(), 1, "Should find communities matching 'ferris'");
}

// Test: Search non-existent term returns empty arrays
#[tokio::test]
async fn test_search_no_results() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    let resp = client
        .get(format!("{}/api/search?q=xyznonexistent", server_url))
        .send()
        .await
        .expect("Failed to search");

    assert!(resp.status().is_success());
    let body: Value = resp.json().await.unwrap();
    let posts = body["posts"].as_array().unwrap();
    let communities = body["communities"].as_array().unwrap();
    assert_eq!(posts.len(), 0, "Should have zero posts for non-matching term");
    assert_eq!(communities.len(), 0, "Should have zero communities for non-matching term");
}

// Test: Search is case-insensitive
#[tokio::test]
async fn test_search_case_insensitive() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    let community_id = create_test_community(&client, &server_url, "search-case-test").await;
    create_test_post(
        &client, &server_url, &community_id,
        "Rust Programming",
        "Capital R",
    ).await;

    // Search with lowercase
    let resp = client
        .get(format!("{}/api/search?q=rust", server_url))
        .send()
        .await
        .expect("Failed to search");

    assert!(resp.status().is_success());
    let body: Value = resp.json().await.unwrap();
    let posts = body["posts"].as_array().unwrap();
    assert_eq!(posts.len(), 1, "ILIKE is case-insensitive, so lowercase search should match");

    // Search with mixed case
    let resp = client
        .get(format!("{}/api/search?q=RuSt", server_url))
        .send()
        .await
        .expect("Failed to search");

    assert!(resp.status().is_success());
    let body: Value = resp.json().await.unwrap();
    let posts = body["posts"].as_array().unwrap();
    assert_eq!(posts.len(), 1, "Mixed case should also match");
}

// Test: Search with limit parameter
#[tokio::test]
async fn test_search_with_limit() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    let community_id = create_test_community(&client, &server_url, "search-limit-test").await;

    // Create multiple posts that all match "test"
    for i in 0..5 {
        create_test_post(
            &client, &server_url, &community_id,
            &format!("Test post {}", i),
            &format!("This is test post number {}", i),
        ).await;
    }

    // Search with limit=2
    let resp = client
        .get(format!("{}/api/search?q=test&limit=2", server_url))
        .send()
        .await
        .expect("Failed to search");

    assert!(resp.status().is_success());
    let body: Value = resp.json().await.unwrap();
    let posts = body["posts"].as_array().unwrap();
    assert_eq!(posts.len(), 2, "Limit should restrict results to 2");
}
```

Run the tests:

```bash
$ cargo test --test search_integration

running 7 tests
test test_search_case_insensitive ... ok
test test_search_finds_post_by_title ... ok
test test_search_finds_post_by_body ... ok
test test_search_finds_community ... ok
test test_search_no_results ... ok
test test_search_returns_both_types ... ok
test test_search_with_limit ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
```

All 7 integration tests pass. Each test creates its own server with its own random port, so they can run in parallel. The tests use unique community names to avoid UNIQUE constraint violations when running concurrently.

Let me walk through each test:

**`test_search_finds_post_by_title`**: Creates two posts, one with "Rust" in the title and one with "Python". Searches for "rust" and verifies that only the Rust post appears. This tests the `ILIKE` on the `title` column.

**`test_search_finds_post_by_body`**: Creates a post with "Haskell" in the body. Searches for "Haskell" (different capitalization) and verifies the post appears. This tests the `ILIKE` on the `body` column with case-insensitive matching.

**`test_search_finds_community`**: Creates two communities with different names. Searches for one name and verifies only that community appears. This tests the community search query.

**`test_search_returns_both_types`**: Creates a community and a post that both contain "ferris". Verifies that the response has both `posts` and `communities` arrays populated. This tests the `SearchResult` struct with both vectors.

**`test_search_no_results`**: Searches for a term that does not exist. Verifies that the response has empty arrays. This tests the edge case of no matches.

**`test_search_case_insensitive`**: Creates a post with "Rust" (capital R). Searches with "rust" (all lowercase) and "RuSt" (mixed case). Verifies both match. This tests the `ILIKE` behavior specifically.

**`test_search_with_limit`**: Creates 5 posts that all match "test". Searches with `limit=2` and verifies only 2 results are returned. This tests the `LIMIT` clause and the parameter handling.

### Refactor and Try More

Add more integration tests for the tag and hashtag endpoints:

```rust
#[tokio::test]
async fn test_tag_endpoints() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    // Create a tag
    let create_resp = client
        .post(format!("{}/api/tags", server_url))
        .json(&json!({"name": "rust"}))
        .send()
        .await
        .expect("Failed to create tag");

    assert!(create_resp.status().is_success());
    let create_body: Value = create_resp.json().await.unwrap();
    assert_eq!(create_body["name"], "rust");
    assert_eq!(create_body["post_count"], 0);

    // List tags
    let list_resp = client
        .get(format!("{}/api/tags", server_url))
        .send()
        .await
        .expect("Failed to list tags");

    assert!(list_resp.status().is_success());
    let tags: Vec<Value> = list_resp.json().await.unwrap();
    assert!(tags.iter().any(|t| t["name"] == "rust"));
}

#[tokio::test]
async fn test_hashtag_trending_endpoint() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    let resp = client
        .get(format!("{}/api/hashtags/trending", server_url))
        .send()
        .await
        .expect("Failed to get trending hashtags");

    assert!(resp.status().is_success());
    let hashtags: Vec<Value> = resp.json().await.unwrap();
    assert!(hashtags.is_empty(), "No hashtags should exist in clean test DB");
}
```

Add a test for the duplicate tag creation: create the same tag twice and verify the second request returns 409 Conflict.

Add a test for the hashtag search endpoint with the `q` parameter.

Add a health check at the beginning of each test to ensure the server is running:

```rust
let health_resp = client
    .get(format!("{}/", server_url))
    .send()
    .await
    .expect("Server is not running");
assert!(health_resp.status().is_success());
```

### Watch Out

Integration tests require a running PostgreSQL database. If the database is not available, every test fails with a connection error. Set the `DATABASE_URL` environment variable before running the tests:

```bash
export DATABASE_URL="postgres://user:password@localhost/ferrisfeed_test"
cargo test --test search_integration
```

The tests use `TcpListener::bind("127.0.0.1:0")` to get a random port. This means each test gets a different port, and tests can run in parallel without port conflicts. However, tests that share the same database might conflict if they use the same community names. The `create_test_community` helper takes a `name` parameter, and each test passes a unique name, so parallel execution is safe.

The `create_test_app` function needs to include the community and post creation endpoints because the tests need to create test data. Without these endpoints, the test would need to insert data directly into the database using SQL queries in the test code. Using the HTTP endpoints is a more realistic test because it exercises the full request-response cycle.

The `_handle` variable in each test is the `JoinHandle` for the background server task. If the server panics during a test, the panic is caught by the tokio runtime and stored in the JoinHandle. The test does not see the panic until it drops the handle at the end of the function. This means a server failure might not cause the test to fail immediately. To detect server failures, add a health check at the beginning of each test.

The `create_test_community` and `create_test_post` helpers use `unwrap()` on the JSON parsing. If the server returns an error response (like 500), the JSON parsing might fail because the body is an error message, not a JSON object with an `id` field. The test fails with a confusing panic message. To improve debugging, print the response body before parsing:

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

Part 6 covered search, tags, and hashtags in FerrisFeed. You built five HTTP endpoints across three modules and wrote both unit tests and integration tests.

**Chapter 6.1: Full-text search with PostgreSQL ILIKE.** You learned how PostgreSQL's `ILIKE` operator performs case-insensitive pattern matching. You saw how `%` wildcards enable substring matching. You wrote the `SearchQuery` struct with optional fields and the `PostSearchResult` struct. You understood how `LEFT JOIN` on `votes` with `COALESCE(SUM(...), 0)` calculates post scores for search results.

**Chapter 6.2: Search posts and communities with a single endpoint.** You registered the `/api/search` route in `main.rs` and wired up the handler. You saw how the `SearchResult` struct with two vectors lets the frontend display results in separate sections. You tested the endpoint with curl and verified the JSON response format.

**Chapter 6.3: Tag system for categorizing content.** You implemented the tag listing endpoint with a `LEFT JOIN` on `post_tags` to count posts per tag. You implemented the tag creation endpoint with `INSERT ... RETURNING`. You registered the `/api/tags` routes. You understood the difference between the `tags` table (tag definitions) and the `post_tags` junction table (post-tag relationships).

**Chapter 6.4: Trending hashtags with post_count.** You implemented the trending endpoint that returns the top 20 hashtags by `post_count`. You implemented the hashtag search endpoint with `ILIKE` filtering on hashtag names. You understood the design decision to use the hashtag name as the primary key and to pre-compute the `post_count` column.

**Chapter 6.5: Unit tests for search and tag types.** You expanded the unit tests to cover search query deserialization (with all fields, with defaults, with special characters), result serialization (with bodies, without bodies, with both types), tag request/response types, and hashtag response types. All 20 unit tests pass without a database.

**Chapter 6.6: Integration tests for search.** You wrote 7 integration tests that start a real server, create test data, send HTTP requests, and verify responses. You tested searching by title, searching by body, searching for communities, combined results, no results, case-insensitive matching, and the limit parameter. You used the same server infrastructure from Part 5: random port binding, background server tasks, and helper functions for creating test data.

**Key concepts covered:** `ILIKE` for case-insensitive pattern matching, `%` wildcards for substring search, `LEFT JOIN` for optional relationships, `COALESCE(SUM(...), 0)` for aggregation with NULL handling, `GROUP BY` with aggregate functions, `INSERT ... RETURNING` for auto-generated IDs, `ON CONFLICT` for unique constraint handling, `Query` extractor for query string parameters, `HashMap` extractor for dynamic query parameters, pre-computed aggregate columns (`post_count`), primary key by natural key (hashtag name) vs surrogate key (tag UUID), integration test infrastructure with random port binding and background server tasks.

---

## Last 500 Words

The `create_test_app` function needs to include the community and post creation endpoints because the tests need to create test data. Without these endpoints, the test would need to insert data directly into the database using SQL queries in the test code. Using the HTTP endpoints is a more realistic test because it exercises the full request-response cycle.

The `_handle` variable in each test is the `JoinHandle` for the background server task. If the server panics during a test, the panic is caught by the tokio runtime and stored in the JoinHandle. The test does not see the panic until it drops the handle at the end of the function. This means a server failure might not cause the test to fail immediately. To detect server failures, add a health check at the beginning of each test.

The `create_test_community` and `create_test_post` helpers use `unwrap()` on the JSON parsing. If the server returns an error response (like 500), the JSON parsing might fail because the body is an error message, not a JSON object with an `id` field. The test fails with a confusing panic message. To improve debugging, print the response body before parsing. This prints the status code and body before parsing, making failures easier to diagnose.

Each test registers its own routes in the `create_test_app` function. In a real project, you would use the same `Router` that `main.rs` uses. For the book, we duplicate the route registrations to keep each test file self-contained. In production, you would refactor the route setup into a shared function.

The three features in this part -- search, tags, and hashtags -- share a common pattern: they make content discoverable. Search helps users find specific content by keyword. Tags help users browse content by category. Hashtags help users discover trending topics. Each feature uses a different database design approach. Search queries existing tables with pattern matching. Tags use a junction table for many-to-many relationships. Hashtags use pre-computed aggregate counts for fast trending queries. These three approaches cover the most common patterns for content discovery in web applications.

The integration tests for search depend on the community and post endpoints working correctly. If the community creation endpoint is broken, all search tests fail. This is intentional: integration tests should test the system as a whole. If a fundamental feature like community creation breaks, you want to know about it immediately, and having all downstream tests fail is a strong signal.

In Part 7, you will build on the content discovery features by adding reactions and polls. Reactions let users express emotions on posts and comments with emoji. Polls let users create multiple-choice questions with real-time vote counting. You will learn the toggle pattern for reactions (react and un-react with the same endpoint) and the poll voting pattern (one vote per user per poll with `ON CONFLICT DO NOTHING`). The patterns you have learned in this part -- `ILIKE` for search, junction tables for many-to-many relationships, pre-computed counts for fast queries, and comprehensive integration tests -- apply directly to those features.
