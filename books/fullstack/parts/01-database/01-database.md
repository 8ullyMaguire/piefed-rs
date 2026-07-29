# Part 1: Database Foundation

In this part, you will connect your FerrisFeed backend to PostgreSQL. You will design database tables for users, communities, and posts. You will write SQL migration files and run them automatically when the server starts. You will write integration tests that verify the database connection is working. By the end of this part, your server will store and retrieve real data from PostgreSQL.

---

## Chapter 1.1: Understanding the Database Schema Design

### The Goal

By the end of this chapter, you will understand the design of the three main database tables: users, communities, and posts. You will know why each column exists, what data type it uses, and how the tables relate to each other through foreign keys. This understanding is the foundation for every feature you will build in later parts.

### Red Phase - The Failing Test

Open your terminal and connect to the ferrisfeed database:

```
psql -d ferrisfeed
```

Now run this SQL command:

```sql
\dt
```

You will see output like this if you already have tables:

```
Did not find any relations.
```

Or you might see tables from other projects. Either way, the ferrisfeed database is empty or has no tables designed for our application. Our goal is to create the tables that FerrisFeed needs.

Now close psql by typing `\q` and pressing Enter.

The failing test is this: there are no FerrisFeed tables in the database. Run this command:

```bash
psql -d ferrisfeed -c "\dt" | grep -E "(users|communities|posts)"
```

It returns nothing. We need to design the tables and write the migration that creates them.

### Tips and Hints

What columns would a user table need to store? What columns would a post need? How do you connect a post to the user who wrote it? Think about the relationship between these tables before reading the solution.

### Your Turn

Open a text file or a piece of paper. Write down the columns you think each table needs. Include the column name, the data type, and whether it can be empty. When you are finished, continue reading.

### Green Phase - One Solution

A database schema is the blueprint for how data is organized in PostgreSQL. The schema defines every table, every column in each table, the data type of each column, and how tables connect to each other through foreign keys.

FerrisFeed has 27 tables in total. We will focus on the three most important ones: users, communities, and posts. Understanding these three tables will help you understand the rest when you encounter them in later parts.

Let us start with the users table. Here is the SQL that creates it:

```sql
CREATE TABLE IF NOT EXISTS users (
    id TEXT PRIMARY KEY DEFAULT gen_random_uuid()::text,
    username VARCHAR(255) UNIQUE NOT NULL,
    email VARCHAR(255) UNIQUE NOT NULL,
    password_hash VARCHAR(255) NOT NULL,
    created_at TIMESTAMPTZ DEFAULT NOW(),
    updated_at TIMESTAMPTZ DEFAULT NOW()
);
```

Each column has a specific job.

The `id` column is the primary key. Every row in a table needs a unique identifier so you can refer to that specific row. FerrisFeed uses TEXT for all primary key values. The value is generated automatically using `gen_random_uuid()::text`. This function generates a random UUID, which is a string like `"a1b2c3d4-e5f6-7890-abcd-ef1234567890"`. The `::text` part converts the UUID to a text string. UUIDs are better than simple numbers because they are unique across all tables and all servers. If two instances of FerrisFeed talk to each other later, UUIDs will not conflict.

The `username` column stores the user's chosen username. It has a maximum length of 255 characters. The `UNIQUE` constraint means no two users can have the same username. The `NOT NULL` constraint means every user must have a username. You cannot leave this blank.

The `email` column stores the user's email address. It is also UNIQUE and NOT NULL. No two users can share the same email address.

The `password_hash` column stores the hashed version of the user's password. You never store the actual password. When a user registers, you hash the password using argon2 and store only the hash. When they log in, you hash what they typed and compare it to the stored hash. If they match, the password was correct.

The `created_at` column stores the timestamp when the user registered. The `DEFAULT NOW()` part means if you do not provide a value, PostgreSQL automatically sets it to the current time.

The `updated_at` column stores the timestamp when the user's data was last changed. Like created_at, it defaults to the current time.

Now let us look at the communities table:

```sql
CREATE TABLE IF NOT EXISTS communities (
    id TEXT PRIMARY KEY DEFAULT gen_random_uuid()::text,
    name VARCHAR(255) UNIQUE NOT NULL,
    title VARCHAR(255) NOT NULL,
    description TEXT,
    creator_id TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ DEFAULT NOW(),
    updated_at TIMESTAMPTZ DEFAULT NOW()
);
```

The `name` column is a short identifier for the community, like "rust-programming". It is UNIQUE because each community needs a distinct name.

The `title` column is a human-readable title, like "Rust Programming Discussion". This is what users see on the community page.

The `description` column is an optional longer text describing what the community is about. It uses the TEXT type, which can hold paragraphs of text. Notice there is no NOT NULL, which means this column can be empty.

The `creator_id` column is the foreign key that links a community to the user who created it. The REFERENCES clause says: this column points to the `id` column in the `users` table. The `ON DELETE SET NULL` part means if the creator deletes their account, the community's creator_id becomes NULL instead of being deleted. This way communities are not lost when a user leaves.

Now let us look at the posts table:

```sql
CREATE TABLE IF NOT EXISTS posts (
    id TEXT PRIMARY KEY DEFAULT gen_random_uuid()::text,
    title VARCHAR(500) NOT NULL,
    body TEXT,
    url VARCHAR(2000),
    community_id TEXT REFERENCES communities(id) ON DELETE CASCADE,
    author_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ DEFAULT NOW(),
    updated_at TIMESTAMPTZ DEFAULT NOW()
);
```

The `title` column is the post title. It can be up to 500 characters.

The `body` column is the main content of the post. It is optional because some posts might only have a URL, like a link to an article. When body is NULL, the post is a link post.

The `url` column is an optional URL. A post can have both body text and a URL, or just one or the other.

The `community_id` column is a foreign key to the communities table. Every post belongs to a community. The `ON DELETE CASCADE` means if the community is deleted, all its posts are deleted too. This makes sense: if the community is gone, the posts in it should not stay around.

The `author_id` column is a foreign key to the users table. Every post has an author. The `ON DELETE CASCADE` means if the user deletes their account, all their posts are deleted too.

These three tables form the core of FerrisFeed. A user creates a community. A user writes a post in a community. This is the basic content structure. Everything else we build in later parts builds on these three tables.

Let me explain why we chose TEXT for IDs instead of PostgreSQL's native UUID type. Rust's standard library and SQLx handle String types easily. If we used PostgreSQL's native UUID type, every time we read an ID from the database, we would need to convert it to a Rust String anyway. By storing IDs as TEXT, we avoid these conversions. The `gen_random_uuid()` function still generates random unique values, but they are stored as strings.

Let me also explain the `IF NOT EXISTS` clause. When you run a migration multiple times, `IF NOT EXISTS` prevents errors. If the table already exists, PostgreSQL skips the CREATE TABLE command instead of throwing an error. This is important because migrations run every time the server starts. Without `IF NOT EXISTS`, the server would crash on the second startup because the tables already exist.

The full schema in the migration file has 27 tables. Each one follows the same patterns you see here. TEXT primary keys with gen_random_uuid() defaults. Foreign keys with REFERENCES. Timestamps with DEFAULT NOW(). You will encounter the other tables in later parts when you build features that use them.

### Refactor and Try More

Draw the relationship between the three tables on paper. Use boxes for tables and arrows for foreign keys. Show which columns in posts reference which columns in users and communities. This visual map will help you when we start writing queries.

### Watch Out

TEXT IDs are a design choice that not all projects make. Some projects use PostgreSQL's native UUID type or auto-incrementing integers. There is no single correct answer. FerrisFeed uses TEXT IDs because they match Rust's String type directly. If you build your own project, choose the ID type that makes sense for your use case.

Do not try to memorize every column in every table. You will learn them naturally as you use them. Focus on understanding the patterns: primary keys, foreign keys, and constraints.

---

## Chapter 1.2: Writing the SQL Migration

### The Goal

By the end of this chapter, you will create the migration file that contains the complete FerrisFeed schema. You will understand how SQLx discovers and runs migration files. You will place the migration file in the correct directory so the server can find it.

### Red Phase - The Failing Test

Check whether the migrations directory exists:

```bash
ls /path/to/FerrisFeed/migrations/
```

If the directory does not exist, you will see:

```
ls: cannot access 'migrations/': No such file or directory
```

If it exists but is empty, you will see no output.

Our test is: the migrations directory must contain a file called `000_clean_schema.sql` that creates the tables. Currently it does not. Let us create it.

Write this test in your terminal:

```bash
test -f /path/to/FerrisFeed/migrations/000_clean_schema.sql && echo "EXISTS" || echo "MISSING"
```

You will see `MISSING` because the file does not exist yet.

### Tips and Hints

SQLx migration files follow a naming convention. The file name starts with a number for ordering, followed by an underscore, then a description. What number should you use for the first migration? What extension does SQLx expect for SQL migration files?

### Your Turn

Open your editor. Create the file `migrations/000_clean_schema.sql` inside the FerrisFeed project directory. Write the complete CREATE TABLE statements for all tables. When the file exists and `test -f migrations/000_clean_schema.sql && echo "EXISTS"` returns `EXISTS`, you are done.

### Green Phase - One Solution

SQLx looks for migration files in a directory called `migrations` at the project root. Each migration file is a SQL file with a specific naming pattern.

The naming pattern is: `{VERSION}_{DESCRIPTION}.sql`

The VERSION part is a unique number or string that determines the order migrations run. SQLx runs migrations in sorted order, so the version number must increase with each new migration. The first migration starts with 1, 001, or in our case, 000.

The DESCRIPTION part is a short description of what the migration does. Use lowercase letters and underscores, like a variable name.

For FerrisFeed, the first migration file is named `000_clean_schema.sql`. The version "000" means this is the initial schema. The description "clean_schema" tells us it creates the entire schema from scratch.

Here is the complete content of `migrations/000_clean_schema.sql`:

```sql
-- V000__clean_schema.sql
-- Complete schema using TEXT for all IDs (matches Rust String type)

CREATE TABLE IF NOT EXISTS users (
    id TEXT PRIMARY KEY DEFAULT gen_random_uuid()::text,
    username VARCHAR(255) UNIQUE NOT NULL,
    email VARCHAR(255) UNIQUE NOT NULL,
    password_hash VARCHAR(255) NOT NULL,
    created_at TIMESTAMPTZ DEFAULT NOW(),
    updated_at TIMESTAMPTZ DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS communities (
    id TEXT PRIMARY KEY DEFAULT gen_random_uuid()::text,
    name VARCHAR(255) UNIQUE NOT NULL,
    title VARCHAR(255) NOT NULL,
    description TEXT,
    creator_id TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ DEFAULT NOW(),
    updated_at TIMESTAMPTZ DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS posts (
    id TEXT PRIMARY KEY DEFAULT gen_random_uuid()::text,
    title VARCHAR(500) NOT NULL,
    body TEXT,
    url VARCHAR(2000),
    community_id TEXT REFERENCES communities(id) ON DELETE CASCADE,
    author_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ DEFAULT NOW(),
    updated_at TIMESTAMPTZ DEFAULT NOW()
);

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

CREATE TABLE IF NOT EXISTS instance_blocks (
    id SERIAL PRIMARY KEY,
    domain VARCHAR(255) UNIQUE NOT NULL,
    reason TEXT,
    created_at TIMESTAMPTZ DEFAULT NOW()
);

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

CREATE TABLE IF NOT EXISTS events (
    id TEXT PRIMARY KEY DEFAULT gen_random_uuid()::text,
    title VARCHAR(500) NOT NULL,
    body TEXT,
    community_id TEXT REFERENCES communities(id) ON DELETE CASCADE,
    author_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    event_start TIMESTAMPTZ NOT NULL,
    event_end TIMESTAMPTZ,
    location VARCHAR(500),
    created_at TIMESTAMPTZ DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS mod_log (
    id TEXT PRIMARY KEY DEFAULT gen_random_uuid()::text,
    action VARCHAR(100) NOT NULL,
    target_type VARCHAR(50) NOT NULL,
    target_id TEXT NOT NULL,
    reason TEXT,
    moderator_id TEXT REFERENCES users(id),
    created_at TIMESTAMPTZ DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS media (
    id TEXT PRIMARY KEY DEFAULT gen_random_uuid()::text,
    url VARCHAR(2000) NOT NULL,
    filename VARCHAR(255) NOT NULL,
    content_type VARCHAR(100) NOT NULL,
    size BIGINT NOT NULL,
    user_id TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS notifications (
    id TEXT PRIMARY KEY DEFAULT gen_random_uuid()::text,
    user_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    notification_type VARCHAR(50) NOT NULL,
    message TEXT NOT NULL,
    read BOOLEAN DEFAULT FALSE,
    link VARCHAR(2000),
    created_at TIMESTAMPTZ DEFAULT NOW()
);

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

CREATE TABLE IF NOT EXISTS hashtags (
    name VARCHAR(100) PRIMARY KEY,
    post_count INTEGER DEFAULT 0,
    updated_at TIMESTAMPTZ DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS videos (
    id TEXT PRIMARY KEY DEFAULT gen_random_uuid()::text,
    url VARCHAR(2000) NOT NULL,
    filename VARCHAR(255) NOT NULL,
    thumbnail_url VARCHAR(2000),
    duration_secs INTEGER,
    size BIGINT NOT NULL,
    user_id TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS conversations (
    id TEXT PRIMARY KEY DEFAULT gen_random_uuid()::text,
    created_at TIMESTAMPTZ DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS conversation_members (
    conversation_id TEXT REFERENCES conversations(id) ON DELETE CASCADE,
    user_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    joined_at TIMESTAMPTZ DEFAULT NOW(),
    PRIMARY KEY (conversation_id, user_id)
);

CREATE TABLE IF NOT EXISTS chat_messages (
    id TEXT PRIMARY KEY DEFAULT gen_random_uuid()::text,
    conversation_id TEXT REFERENCES conversations(id) ON DELETE CASCADE,
    sender_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    body TEXT NOT NULL,
    created_at TIMESTAMPTZ DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS user_follows (
    follower_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    following_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ DEFAULT NOW(),
    PRIMARY KEY (follower_id, following_id)
);

CREATE TABLE IF NOT EXISTS community_settings (
    community_id TEXT PRIMARY KEY REFERENCES communities(id) ON DELETE CASCADE,
    sidebar TEXT,
    is_private BOOLEAN DEFAULT FALSE,
    is_nsfw BOOLEAN DEFAULT FALSE,
    posting_rules TEXT,
    created_at TIMESTAMPTZ DEFAULT NOW(),
    updated_at TIMESTAMPTZ DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS community_members (
    community_id TEXT REFERENCES communities(id) ON DELETE CASCADE,
    user_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    role VARCHAR(20) DEFAULT 'member',
    created_at TIMESTAMPTZ DEFAULT NOW(),
    PRIMARY KEY (community_id, user_id)
);

CREATE TABLE IF NOT EXISTS favorites (
    id SERIAL PRIMARY KEY,
    user_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    target_type VARCHAR(20) NOT NULL,
    target_id TEXT NOT NULL,
    created_at TIMESTAMPTZ DEFAULT NOW(),
    UNIQUE(user_id, target_type, target_id)
);

CREATE TABLE IF NOT EXISTS scheduled_posts (
    id TEXT PRIMARY KEY DEFAULT gen_random_uuid()::text,
    title VARCHAR(500) NOT NULL,
    body TEXT,
    url VARCHAR(2000),
    community_id TEXT REFERENCES communities(id) ON DELETE CASCADE,
    author_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    scheduled_at TIMESTAMPTZ NOT NULL,
    status VARCHAR(20) DEFAULT 'pending',
    created_at TIMESTAMPTZ DEFAULT NOW()
);

-- Indexes
CREATE INDEX IF NOT EXISTS idx_posts_community_id ON posts(community_id);
CREATE INDEX IF NOT EXISTS idx_posts_author_id ON posts(author_id);
CREATE INDEX IF NOT EXISTS idx_posts_created_at ON posts(created_at DESC);
CREATE INDEX IF NOT EXISTS idx_votes_post_id ON votes(post_id);
CREATE INDEX IF NOT EXISTS idx_comments_post_id ON comments(post_id);
CREATE INDEX IF NOT EXISTS idx_comments_parent_id ON comments(parent_id);
CREATE INDEX IF NOT EXISTS idx_tags_name ON tags(name);
CREATE INDEX IF NOT EXISTS idx_post_tags_tag_id ON post_tags(tag_id);
CREATE INDEX IF NOT EXISTS idx_events_community_id ON events(community_id);
CREATE INDEX IF NOT EXISTS idx_events_event_start ON events(event_start);
CREATE INDEX IF NOT EXISTS idx_mod_log_created_at ON mod_log(created_at DESC);
CREATE INDEX IF NOT EXISTS idx_media_user_id ON media(user_id);
CREATE INDEX IF NOT EXISTS idx_notifications_user_id ON notifications(user_id);
CREATE INDEX IF NOT EXISTS idx_notifications_read ON notifications(user_id, read);
CREATE INDEX IF NOT EXISTS idx_reactions_target ON reactions(target_type, target_id);
CREATE INDEX IF NOT EXISTS idx_polls_post_id ON polls(post_id);
CREATE INDEX IF NOT EXISTS idx_hashtags_post_count ON hashtags(post_count DESC);
CREATE INDEX IF NOT EXISTS idx_videos_user_id ON videos(user_id);
CREATE INDEX IF NOT EXISTS idx_chat_messages_conversation ON chat_messages(conversation_id, created_at);
CREATE INDEX IF NOT EXISTS idx_conversation_members_user ON conversation_members(user_id);
CREATE INDEX IF NOT EXISTS idx_user_follows_follower ON user_follows(follower_id);
CREATE INDEX IF NOT EXISTS idx_user_follows_following ON user_follows(following_id);
CREATE INDEX IF NOT EXISTS idx_community_members_community ON community_members(community_id);
CREATE INDEX IF NOT EXISTS idx_community_members_user ON community_members(user_id);
CREATE INDEX IF NOT EXISTS idx_favorites_user ON favorites(user_id, target_type);
CREATE INDEX IF NOT EXISTS idx_scheduled_posts_pending ON scheduled_posts(status, scheduled_at) WHERE status = 'pending';
CREATE INDEX IF NOT EXISTS idx_instance_blocks_domain ON instance_blocks(domain);
```

That is the complete schema. Let me walk through some of the tables you have not seen yet and explain the patterns.

The `votes` table stores upvotes and downvotes on posts. The `value` column is either 1 (upvote) or -1 (downvote). The `CHECK` constraint ensures only these two values are allowed. The `UNIQUE(post_id, user_id)` constraint means a user can only vote once on a post. If they vote again, the database rejects the duplicate or you can use an UPSERT to change their vote.

The `comments` table stores replies to posts. The `parent_id` column is interesting. It references the comments table itself. This is called a self-referential foreign key. It allows threaded comments: a comment can be a reply to another comment instead of directly to the post. If parent_id is NULL, the comment is a top-level reply to the post.

The `post_tags` and `comment_votes` tables are join tables. A join table connects two other tables in a many-to-many relationship. One post can have many tags. One tag can belong to many posts. The `post_tags` table stores which tags apply to which posts. Its primary key is a composite of (post_id, tag_id), which means each combination is unique.

The `user_settings` table stores per-user preferences like theme and language. It uses the user_id as its primary key, which makes it a one-to-one relationship. Each user has exactly one settings row.

The `scheduled_posts` table has a `status` column with a default of 'pending'. This table stores posts that should be published at a future time. A background worker checks for posts where status is 'pending' and scheduled_at has passed, then creates the actual post and marks it as published.

Now let me explain the comment at the top of the migration file. The first line is `-- V000__clean_schema.sql`. This is a SQL comment. SQLx reads this comment to track which migrations have been applied. The `V000` part is the version. SQLx stores the migration version in a special table called `_sqlx_migrations`. When you run the server, SQLx checks this table to see which migrations have already run. It only runs the ones that have not been applied yet.

This is important because you do not want to run the same migration twice. If migration V000 ran on the first server start, it should not run again on the second start. The `_sqlx_migrations` table tracks this automatically. SQLx creates this table the first time you run any migration.

The `IF NOT EXISTS` clause on each CREATE TABLE statement provides a second layer of protection. Even if the migration runs again due to some bug, the tables will not be recreated. The `CREATE INDEX IF NOT EXISTS` clause at the end works the same way for indexes.

The file is 279 lines long. That is a lot of SQL for one migration. In larger projects, you might split the schema into multiple migration files. For FerrisFeed, one initial migration is simpler. All the tables are created together, and the version number is clear: V000 is the starting point.

### Refactor and Try More

Add a comment at the top of the migration file explaining the design decisions. Include why TEXT IDs are used instead of native UUIDs and why all tables use timestamptz instead of timestamp.

### Watch Out

Do not put the migration file in the wrong directory. SQLx looks for a directory called `migrations` at the Cargo project root. For FerrisFeed, the workspace root and the backend package are different directories. The migration path in the code is `"../migrations"` relative to the backend directory. This means the `migrations` directory lives at the workspace root, next to `backend/`, `frontend/`, and `tests/`. If you put it inside `backend/`, the code will not find it.

Use lowercase letters and underscores in the migration file name. SQLx treats the file name as a version identifier on some database backends. Sticking with simple lowercase names avoids problems.

---

## Chapter 1.3: Adding SQLx to the Backend Dependencies

### The Goal

By the end of this chapter, you will have SQLx configured correctly in your backend's Cargo.toml file. You will understand what each SQLx feature does and why we need it. The backend will compile with the new dependencies.

### Red Phase - The Failing Test

Run this command from the workspace root:

```bash
cargo check -p ferrisfeed-backend
```

The project compiles with the current dependencies. Now check that SQLx is configured with the required features. We need the `runtime-tokio`, `postgres`, `migrate`, and `chrono` features.

Write a test that verifies the dependency is configured correctly. Add this test to `backend/src/main.rs` inside the `#[cfg(test)] mod tests` block:

```rust
#[test]
fn test_sqlx_dependency_has_postgres_feature() {
    // This test checks that sqlx is available with postgres support.
    // If sqlx is not in the dependencies, this will not compile.
    let _pool = sqlx::postgres::PgPoolOptions::new();
    assert!(true, "sqlx with postgres feature is available");
}
```

Run the test:

```bash
cargo test -p ferrisfeed-backend test_sqlx_dependency_has_postgres_feature
```

If SQLx is not in Cargo.toml, the test will not even compile. It will error with "cannot find module `sqlx`". If SQLx is present but missing the `postgres` feature, the `sqlx::postgres::PgPoolOptions` path will not exist. Either way, the test fails.

### Tips and Hints

SQLx is not a single feature. It is a crate with optional features that you enable in Cargo.toml. The Cargo.toml entry uses this syntax: `sqlx = { version = "0.8", features = ["runtime-tokio", "postgres", "migrate", "chrono"] }`. Look at the existing Cargo.toml file. Does it already have SQLx? If so, does it have all four features?

### Your Turn

Open `backend/Cargo.toml` in your editor. Check the `[dependencies]` section. If SQLx is missing or missing features, add or update it. Run `cargo check -p ferrisfeed-backend` until it compiles. Then run the test to confirm it passes.

### Green Phase - One Solution

Here is the complete `backend/Cargo.toml` file with the correct SQLx dependency:

```toml
[package]
name = "ferrisfeed-backend"
version = "0.1.0"
edition = "2021"
description = "FerrisFeed backend in Rust + Axum"

[dependencies]
axum = { version = "0.8", features = ["multipart", "ws"] }
axum-extra = { version = "0.10", features = ["typed-header"] }
tokio = { version = "1", features = ["full"] }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
tower = "0.5"
tower-http = { version = "0.6", features = ["cors", "fs"] }
tower-sessions = "0.13"
tracing = "0.1"
tracing-subscriber = "0.3"
sqlx = { version = "0.8", features = ["runtime-tokio", "postgres", "migrate", "chrono"] }
chrono = { version = "0.4", features = ["serde"] }
uuid = { version = "1", features = ["v4", "serde"] }
askama = "0.13"
thiserror = "2"
argon2 = "0.5"
rand = "0.8"
dotenvy = "0.15"
time = "0.3"

[dev-dependencies]
reqwest = { version = "0.12", features = ["json"] }
sqlx-postgres = "0.8"
```

The SQLx line has four features enabled. Each one adds a specific capability.

The `runtime-tokio` feature tells SQLx to use the Tokio async runtime. SQLx supports other runtimes like async-std, but FerrisFeed uses Tokio everywhere. This feature enables the SQLx APIs that work with Tokio's task system. Without it, you would not be able to call SQLx functions inside your async handlers.

The `postgres` feature enables the PostgreSQL-specific database driver. SQLx supports multiple databases: PostgreSQL, MySQL, SQLite, and MSSQL. Each one is a separate feature. By enabling only `postgres`, you get the PostgreSQL driver without pulling in unnecessary dependencies for other databases.

The `migrate` feature enables SQLx's migration runner. This is the code that reads your migration files, checks the `_sqlx_migrations` table, and runs any pending migrations. Without this feature, you would have to run migrations manually using a separate tool.

The `chrono` feature enables support for the chrono date and time library. The `TIMESTAMPTZ` columns in your database map to chrono's `DateTime<Utc>` type in Rust. Without this feature, SQLx would not know how to convert timestamps between PostgreSQL and Rust.

There is also a `sqlx-postgres` entry in the `[dev-dependencies]` section. This is the same crate but listed separately for tests. In some versions of SQLx, you need this for the `sqlx::test` macro and test utilities. Keeping it in dev-dependencies means it is only compiled when running tests, not in release builds.

Now let me explain the SQLx version. The version `"0.8"` means Cargo will use any version from 0.8.0 up to but not including 0.9.0. This is called a semver-compatible version requirement. When SQLx releases version 0.8.1 or 0.8.2, Cargo will automatically use it because those versions are backward compatible within the 0.8 series.

Now remove the test we wrote. It was only there to verify the dependency. We do not need it in the final code. Delete the `test_sqlx_dependency_has_postgres_feature` function from the test module. Run `cargo check -p ferrisfeed-backend` to confirm everything still compiles.

### Refactor and Try More

Add a comment above each SQLx feature explaining what it does. For example: `# needed for async runtime` next to `runtime-tokio`. This helps other developers understand why each feature is present.

### Watch Out

Do not use `sqlx = "0.8"` without explicit features. Without features, SQLx has no database driver and no runtime support. The code will compile but fail at runtime with an error like "No database driver configured."

The `migrate` feature is separate from the database driver. You need both `postgres` and `migrate` to run PostgreSQL migrations through SQLx.

---

## Chapter 1.4: Creating the Database Connection Pool

### The Goal

By the end of this chapter, you will create a PostgreSQL connection pool in your backend. You will configure the pool with the correct connection string and maximum connection count. The pool will be ready for the server to use in the next chapter.

### Red Phase - The Failing Test

Add this test to the `#[cfg(test)] mod tests` block in `backend/src/main.rs`:

```rust
#[tokio::test]
async fn test_database_pool_creation() {
    let database_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://localhost/ferrisfeed".to_string());

    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect(&database_url)
        .await;

    assert!(pool.is_ok(), "Database pool should connect successfully");
}
```

Run the test:

```bash
cargo test -p ferrisfeed-backend test_database_pool_creation -- --nocapture
```

The test will fail if PostgreSQL is not running, if the database does not exist, or if the DATABASE_URL is wrong. The error message will tell you what went wrong. Common errors:

```
connection refused: PostgreSQL server is not running
database "ferrisfeed" does not exist
```

Make sure PostgreSQL is running and the `ferrisfeed` database exists before moving on.

If PostgreSQL is running but the test still fails, create the `.env` file at the workspace root:

```bash
echo 'DATABASE_URL="postgres://localhost/ferrisfeed"' > /path/to/FerrisFeed/.env
```

### Tips and Hints

The `PgPoolOptions` builder lets you configure the pool before creating it. What method sets the maximum number of connections? What method actually creates the pool? The `.await` shows this is an async operation. What takes time when creating a pool?

### Your Turn

Open `backend/src/main.rs`. Add the import for `sqlx::postgres::PgPoolOptions` at the top. Write the pool creation code inside the `main` function, right after the `dotenvy::dotenv().ok()` line. Run the test. When it passes, move on.

### Green Phase - One Solution

Here is the updated `backend/src/main.rs` with the database pool setup. The key changes are at the top of the `main` function:

```rust
use axum::{routing::get, Router, Json};
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use tower_http::cors::{Any, CorsLayer};
use tower_sessions::{Expiry, MemoryStore, SessionManagerLayer};
use tracing_subscriber;
use serde_json::{json, Value};

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt::init();
    dotenvy::dotenv().ok();

    let database_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://localhost/ferrisfeed".to_string());

    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect(&database_url)
        .await
        .expect("Failed to connect to Postgres");
}
```

Let me explain each line.

The `use sqlx::postgres::PgPoolOptions;` line imports the pool options builder. This type is in the `sqlx::postgres` module because pool options are slightly different for each database type. PostgreSQL's PgPoolOptions has some PostgreSQL-specific settings. If you were using MySQL, you would import `sqlx::mysql::MySqlPoolOptions` instead.

The `use std::env::var` is actually not imported with a separate line here because we call it as `std::env::var` with the full path. This is one way to avoid extra imports. You can also add `use std::env;` at the top and call `env::var("DATABASE_URL")`.

The `dotenvy::dotenv().ok();` line loads environment variables from a `.env` file. The `dotenvy` crate looks for a file called `.env` in the current directory. If it finds one, it reads each line and sets the corresponding environment variable. The `.ok()` call converts the Result to an Option because we do not care if the file is missing. If there is no `.env` file, the server just uses the system environment variables instead.

The `let database_url = std::env::var("DATABASE_URL")` line reads the DATABASE_URL environment variable. This variable tells the server where to find the PostgreSQL database and how to connect to it.

The `unwrap_or_else` part provides a default value if the environment variable is not set. The default is `"postgres://localhost/ferrisfeed"`. This string breaks down as follows. The `postgres://` part is the protocol, which tells SQLx to use the PostgreSQL driver. The `localhost` part is the hostname, meaning the database is on the same machine. The `ferrisfeed` part is the database name. There is no username, password, or port in this URL because localhost connections through Unix sockets do not need them in a default PostgreSQL setup.

The `PgPoolOptions::new()` creates a new builder with default settings. The builder pattern lets you chain configuration methods before creating the actual pool.

The `.max_connections(5)` method sets the maximum number of database connections the pool will keep open. When the server needs to talk to the database, it borrows a connection from the pool. After the query finishes, the connection goes back to the pool. If all 5 connections are in use, the next request has to wait until one becomes available. Setting this to 5 is fine for a development server. In production, you would set it higher, usually matching the number of CPU cores or the database server's capacity.

The `.connect(&database_url)` method tells SQLx to open the initial connections and verify the database is reachable. The `.await` keyword pauses the function until the connections are established. This is an async operation because connecting to a database over the network takes time. The pool opens one connection immediately to verify the database is reachable. The rest are opened lazily as requests come in.

The `.expect("Failed to connect to Postgres")` method unwraps the Result. If the connection fails, the server panics with the given message. This is intentional. If the database is not reachable, there is no point starting the server. It is better to fail early with a clear error message than to start the server and fail mysteriously on the first request.

Let me explain why we use a pool instead of a single connection. A single connection can only handle one query at a time. If two requests arrive at the same time, one of them has to wait. With a pool of 5 connections, up to 5 requests can run database queries simultaneously. The pool also handles reconnecting if the database server restarts. If a connection is dropped, the pool creates a new one.

Now create the `.env` file at the workspace root:

```bash
echo 'DATABASE_URL="postgres://localhost/ferrisfeed"' > /path/to/FerrisFeed/.env
```

Run the test again to confirm it passes:

```bash
cargo test -p ferrisfeed-backend test_database_pool_creation -- --nocapture
```

You should see:

```
running 1 test
test tests::test_database_pool_creation ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
```

The pool is working. Remove the test function now. It was temporary. We will write permanent tests later in this part.

### Refactor and Try More

Change the max_connections to a value read from an environment variable called `DATABASE_POOL_SIZE`. Use `.unwrap_or("5")` as the default. This lets you configure the pool size without changing code.

### Watch Out

If you get a "connection refused" error, PostgreSQL is not running. Start it with `sudo systemctl start postgresql` on Linux or `brew services start postgresql` on macOS.

If you get a "database ferrisfeed does not exist" error, create it with `sudo -u postgres createdb ferrisfeed` on Linux.

If you get a "role does not exist" error, your system user does not have a PostgreSQL role. Run `sudo -u postgres createuser --superuser $(whoami)` to create one.

The `.env` file must be in the current working directory when you run the server. If you run `cargo run` from the workspace root, the `.env` file must be at the workspace root. The `dotenvy` crate looks for `.env` in the current directory, which is the directory where you typed the command.

---

## Chapter 1.5: Running Migrations on Server Startup

### The Goal

By the end of this chapter, the server will run all pending SQLx migrations automatically when it starts. You will not need to run migrations manually. Every time the server starts, it will check which migrations have not been applied and apply them.

### Red Phase - The Failing Test

Drop all tables in the database to simulate a fresh start:

```bash
psql -d ferrisfeed -c "DROP TABLE IF EXISTS _sqlx_migrations CASCADE;"
```

Now check whether the FerrisFeed tables exist:

```bash
psql -d ferrisfeed -c "\dt" | grep -E "(users|communities|posts)"
```

The output should be empty. No tables exist. Now write this test in `backend/src/main.rs` inside the test module:

```rust
#[tokio::test]
async fn test_migrations_run_on_startup() {
    let database_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://localhost/ferrisfeed".to_string());

    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect(&database_url)
        .await
        .expect("Failed to connect to Postgres");

    sqlx::migrate!("../migrations")
        .run(&pool)
        .await
        .expect("Migrations should run successfully");

    // Verify at least one table was created
    let row: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = 'public'"
    )
        .fetch_one(&pool)
        .await
        .expect("Query should succeed");

    assert!(row.0 > 0, "There should be tables after migrations run");
}
```

Run the test:

```bash
cargo test -p ferrisfeed-backend test_migrations_run_on_startup -- --nocapture
```

The test should pass because we are running the migrations manually in the test. But the real test is implicit: the server itself does not run migrations on startup yet. We need to add the migration call to the `main` function.

### Tips and Hints

The `sqlx::migrate!` macro takes a path argument. What path leads from the backend source directory to the migrations directory? Look at the workspace structure. The backend runs from `backend/`. The migrations are in the workspace root at `migrations/`. How do you write a relative path that goes up one directory?

### Your Turn

Open `backend/src/main.rs`. After the pool creation line, add the migration runner. Test it by starting the server with `cargo run -p ferrisfeed-backend`. Stop it with Ctrl+C. Then check the database tables exist with `psql -d ferrisfeed -c "\dt"`. When you see the FerrisFeed tables, you are done.

### Green Phase - One Solution

Here is the updated `main` function with migrations:

```rust
#[tokio::main]
async fn main() {
    tracing_subscriber::fmt::init();
    dotenvy::dotenv().ok();

    let database_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://localhost/ferrisfeed".to_string());

    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect(&database_url)
        .await
        .expect("Failed to connect to Postgres");

    sqlx::migrate!("../migrations")
        .run(&pool)
        .await
        .expect("Failed to run migrations");
}
```

The `sqlx::migrate!` macro is the key piece. This macro reads the migration files from the specified directory at compile time. It embeds the migration SQL into your binary. When you call `.run(&pool)`, it executes any migrations that have not been applied yet.

The `"../migrations"` path is relative to the directory where the Rust source file is compiled. The `backend/src/main.rs` file is compiled from the `backend/` directory. The `..` goes up one level to the workspace root. The `migrations/` directory is at the workspace root.

The `sqlx::migrate!` macro does not read the filesystem at runtime. It reads the files when you compile the project. This has two important consequences.

First, if you add a new migration file, you must recompile the project before it takes effect. The macro embeds the file contents into the binary at compile time. Running the same binary again without recompiling will not pick up new migration files.

Second, the migration files are embedded in the binary. You do not need to distribute the migration files with the production binary. The SQL is inside the executable. This makes deployment simpler because you only need to copy one file.

The `.run(&pool)` method checks the `_sqlx_migrations` table in the database to see which migrations have already been applied. It compares this list to the migrations embedded in the binary. Any migration that is in the binary but not in the database table gets executed. After executing each migration, it records the migration in the `_sqlx_migrations` table so it does not run again.

The `_sqlx_migrations` table has four columns: version (the version number from the file name), description (the description from the file name), installed_on (the timestamp when the migration ran), and success (whether the migration succeeded or failed). SQLx creates this table automatically the first time you run a migration.

Let me explain what happens step by step when you start the server.

First, the server loads environment variables from the `.env` file. This sets the DATABASE_URL.

Second, the server reads the DATABASE_URL environment variable. If it is not set, it uses the default value.

Third, the server creates a connection pool with 5 maximum connections. It opens one connection to verify the database is reachable.

Fourth, the server calls `sqlx::migrate!("../migrations").run(&pool)`. This checks the embedded migrations against the `_sqlx_migrations` table. Since this is the first run, there are no rows in the table. SQLx runs the V000 migration.

The V000 migration creates all 27 tables and all indexes. Each CREATE TABLE has `IF NOT EXISTS`, which means running it again does nothing. Each CREATE INDEX also has `IF NOT EXISTS`.

Fifth, if the migration succeeds, the server continues to set up routes and start listening for HTTP requests.

Now let us test this end to end. Start the server:

```bash
cargo run -p ferrisfeed-backend
```

If the database is running and the DATABASE_URL is correct, you will see:

```
   Compiling ferrisfeed-backend v0.1.0 (/home/user/code/rust/FerrisFeed/backend)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 3.21s
     Running `target/debug/ferrisfeed-backend`
```

The server started. Now let us check that the tables exist. Open another terminal and run:

```bash
psql -d ferrisfeed -c "\dt"
```

You should see a list of tables including users, communities, posts, and all the others.

Stop the server with Ctrl+C in the first terminal.

Now restart the server:

```bash
cargo run -p ferrisfeed-backend
```

This time, SQLx checks the `_sqlx_migrations` table and sees that V000 has already been applied. It skips the migration. The server starts faster because it does not need to execute any SQL.

### Refactor and Try More

Add a log message when migrations are being run. Wrap the migration call with `tracing::info!("Running database migrations...");` before and after. This helps you see in the server logs when migrations occur.

### Watch Out

If the server crashes with "Failed to run migrations", check that the migrations directory exists at the correct path. The path `"../migrations"` is relative to the backend source directory. If the migrations directory is not there, the `sqlx::migrate!` macro will fail at compile time, not at runtime. This is actually helpful because you catch the error during compilation instead of at runtime.

If you get an error about the `migrate` feature not being enabled, check the Cargo.toml. You need `features = ["migrate"]` in the SQLx dependency. Without it, the `sqlx::migrate!` macro is not available.

Do not put migration files in multiple directories. SQLx only checks one directory for migrations. If you have migration files spread across multiple directories, SQLx will only find the ones in the directory you specified.

---

## Chapter 1.6: Integration Test Verifying the Database Connection

### The Goal

By the end of this chapter, you will write a permanent integration test that verifies the database connection and migration work together. This test will live in the tests workspace member and will be part of your regular test suite. It will start fresh each time using the test database.

### Red Phase - The Failing Test

We need a test database that is separate from the main development database. Create it if you have not already:

```bash
sudo -u postgres createdb ferrisfeed_test
```

If you already have one, this command will error with "database already exists." That is fine.

Now create a test file in the tests workspace member. Create the file `tests/tests/database_tests.rs`:

```bash
mkdir -p /path/to/FerrisFeed/tests/tests
```

Write this failing test into that file:

```rust
use reqwest;
use serde_json::Value;

#[tokio::test]
async fn test_health_endpoint_returns_ok() {
    let client = reqwest::Client::new();
    let resp = client
        .get("http://localhost:8080/api/health")
        .send()
        .await
        .expect("Server should be running");

    assert_eq!(resp.status(), 200);

    let body: Value = resp.json().await.expect("Response should be JSON");
    assert_eq!(body["status"], "ok");
    assert_eq!(body["name"], "FerrisFeed");
}

#[tokio::test]
async fn test_database_has_tables() {
    // This test connects directly to the database and checks that the
    // users, communities, and posts tables exist after migrations.
    let database_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://localhost/ferrisfeed_test".to_string());

    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect(&database_url)
        .await
        .expect("Failed to connect to test database");

    // Check that the users table exists
    let (count,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM information_schema.tables WHERE table_name = 'users' AND table_schema = 'public'"
    )
        .fetch_one(&pool)
        .await
        .expect("Query should succeed");

    assert_eq!(count, 1, "Users table should exist");

    // Check that the communities table exists
    let (count,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM information_schema.tables WHERE table_name = 'communities' AND table_schema = 'public'"
    )
        .fetch_one(&pool)
        .await
        .expect("Query should succeed");

    assert_eq!(count, 1, "Communities table should exist");

    // Check that the posts table exists
    let (count,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM information_schema.tables WHERE table_name = 'posts' AND table_schema = 'public'"
    )
        .fetch_one(&pool)
        .await
        .expect("Query should succeed");

    assert_eq!(count, 1, "Posts table should exist");
}
```

Now try to run the test:

```bash
cargo test -p ferrisfeed-tests test_database_has_tables -- --nocapture
```

The test will fail because the test database is empty. No migrations have been run on it. Also, the test tries to connect to a database using SQLx, but the tests crate might not have SQLx in its dependencies. Let us fix that first.

Open `tests/Cargo.toml` and add SQLx as a dependency:

```toml
[package]
name = "ferrisfeed-tests"
version = "0.1.0"
edition = "2021"
description = "Integration tests for FerrisFeed"

[dependencies]
reqwest = { version = "0.12", features = ["json"] }
serde_json = "1"
tokio = { version = "1", features = ["full"] }
sqlx = { version = "0.8", features = ["runtime-tokio", "postgres", "migrate", "chrono"] }
```

Now run the test again:

```bash
cargo test -p ferrisfeed-tests test_database_has_tables -- --nocapture
```

The test fails because the test database has no tables. We need to run migrations on it first.

### Tips and Hints

The test needs to run migrations on the test database before checking for tables. You can add a setup step inside the test that runs `sqlx::migrate!` before checking table existence. Where should the migration path point? The test binary runs from the workspace root. The migrations are in `migrations/` at the workspace root.

### Your Turn

Open `tests/tests/database_tests.rs`. Add a `sqlx::migrate!` call before the table checks. Use a relative path that works from the tests directory. Run `cargo test -p ferrisfeed-tests test_database_has_tables` until it passes.

### Green Phase - One Solution

Here is the updated `tests/Cargo.toml`:

```toml
[package]
name = "ferrisfeed-tests"
version = "0.1.0"
edition = "2021"
description = "Integration tests for FerrisFeed"

[dependencies]
reqwest = { version = "0.12", features = ["json"] }
serde_json = "1"
tokio = { version = "1", features = ["full"] }
sqlx = { version = "0.8", features = ["runtime-tokio", "postgres", "migrate", "chrono"] }
```

And here is the updated `tests/tests/database_tests.rs` that works:

```rust
use reqwest;
use serde_json::Value;

#[tokio::test]
async fn test_health_endpoint_returns_ok() {
    let client = reqwest::Client::new();
    let resp = client
        .get("http://localhost:8080/api/health")
        .send()
        .await
        .expect("Server should be running");

    assert_eq!(resp.status(), 200);

    let body: Value = resp.json().await.expect("Response should be JSON");
    assert_eq!(body["status"], "ok");
    assert_eq!(body["name"], "FerrisFeed");
}

#[tokio::test]
async fn test_database_has_tables() {
    let database_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://localhost/ferrisfeed_test".to_string());

    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect(&database_url)
        .await
        .expect("Failed to connect to test database");

    // Run migrations on the test database
    sqlx::migrate!("../migrations")
        .run(&pool)
        .await
        .expect("Migrations should run on test database");

    // Check that the users table exists
    let (count,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM information_schema.tables WHERE table_name = 'users' AND table_schema = 'public'"
    )
        .fetch_one(&pool)
        .await
        .expect("Query should succeed");

    assert_eq!(count, 1, "Users table should exist after migrations");

    // Check that the communities table exists
    let (count,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM information_schema.tables WHERE table_name = 'communities' AND table_schema = 'public'"
    )
        .fetch_one(&pool)
        .await
        .expect("Query should succeed");

    assert_eq!(count, 1, "Communities table should exist after migrations");

    // Check that the posts table exists
    let (count,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM information_schema.tables WHERE table_name = 'posts' AND table_schema = 'public'"
    )
        .fetch_one(&pool)
        .await
        .expect("Query should succeed");

    assert_eq!(count, 1, "Posts table should exist after migrations");
}
```

Let me explain the key changes.

The `sqlx` dependency in `tests/Cargo.toml` must be in `[dependencies]` not `[dev-dependencies]` because the test runner compiles the tests as part of the tests package. The `[dev-dependencies]` section is for libraries used only by tests that live inside the package being tested. In the tests package, all code is test code, so `[dependencies]` is the right place.

The `sqlx::migrate!("../migrations")` path is relative to the tests source directory. The tests source is at `tests/src/` or `tests/tests/`. Wait, actually there is a subtlety here. The `sqlx::migrate!` macro resolves the path relative to the location of the Cargo.toml of the crate being compiled. Since the tests crate's Cargo.toml is at `tests/Cargo.toml`, the path `"../migrations"` goes up one level from `tests/` to the workspace root, which contains the `migrations/` directory.

Actually, let me verify: the `sqlx::migrate!` macro resolves paths relative to the crate root (where the Cargo.toml is), not relative to the source file. So `"../migrations"` from `tests/Cargo.toml` means: go up from `tests/` directory to the workspace root, then into `migrations/`. That matches the workspace structure.

The test runs migrations every time. This is fine for a test because the migration has `IF NOT EXISTS` on every statement. Running it multiple times is safe. The `_sqlx_migrations` table grows with duplicate entries, but the tables themselves are not recreated.

Now run the test:

```bash
cargo test -p ferrisfeed-tests test_database_has_tables -- --nocapture
```

You should see:

```
running 1 test
test test_database_has_tables ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
```

The test passed. It connected to the test database, ran migrations, and verified that the three core tables exist.

Now let us also verify the health endpoint test. Start the backend server in one terminal:

```bash
cargo run -p ferrisfeed-backend
```

In another terminal, run the health test:

```bash
cargo test -p ferrisfeed-tests test_health_endpoint_returns_ok -- --nocapture
```

You should see both tests pass.

Let me explain the differences between unit tests and integration tests. Unit tests live inside the backend package and test individual functions. They call functions directly without needing a running server. Integration tests live in the tests package and test the system as a whole. They start the server (or connect to a running server) and send real HTTP requests. Integration tests catch problems that unit tests miss, like incorrect HTTP status codes, wrong response formats, and configuration errors.

The health endpoint test is an integration test. It sends a real HTTP GET request to the server and checks the response. This test verifies that the server is running, the routes are configured correctly, and the health function returns valid JSON.

The database tables test is also an integration test but in a different way. It connects directly to the database instead of going through the server. This test verifies that migrations work and that the schema is correct. It does not depend on the server being running.

### Refactor and Try More

Create a separate test database configuration. Use a `.env.test` file with a different DATABASE_URL. In the test, read from this file instead of the main `.env`. This keeps your tests isolated from your development data.

### Watch Out

Integration tests that connect to a real database need the database to be running. If PostgreSQL is not running when you run the tests, they will fail with a connection error. Add a note in your test file comment that explains this requirement.

Do not run integration tests on the same database you use for development. If something goes wrong in a test, it could corrupt your development data. Always use a separate test database.

The migration path in the test must match the actual project structure. If you move the tests crate to a different location, you must update the path in the `sqlx::migrate!` macro.

---

## Chapter 1.7: Adding Database Indexes for Performance

### The Goal

By the end of this chapter, you will understand what database indexes are and why they matter. You will add indexes to the frequently queried columns in your schema. The indexes are already in the migration file from chapter 1.2. This chapter explains what each index does and how to verify that your indexes are working.

### Red Phase - The Failing Test

Check whether the indexes exist in the database. First, make sure migrations have run on the test database:

```bash
psql -d ferrisfeed_test -c "DROP TABLE IF EXISTS _sqlx_migrations CASCADE;"
```

Now write this test in `tests/tests/database_tests.rs`:

```rust
#[tokio::test]
async fn test_database_indexes_exist() {
    let database_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://localhost/ferrisfeed_test".to_string());

    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect(&database_url)
        .await
        .expect("Failed to connect to test database");

    // Run migrations to ensure indexes are created
    sqlx::migrate!("../migrations")
        .run(&pool)
        .await
        .expect("Migrations should run");

    // Check that the key indexes exist
    let expected_indexes = [
        "idx_posts_community_id",
        "idx_posts_author_id",
        "idx_posts_created_at",
        "idx_votes_post_id",
        "idx_comments_post_id",
    ];

    for index_name in &expected_indexes {
        let (count,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM pg_indexes WHERE indexname = $1"
        )
            .bind(index_name)
            .fetch_one(&pool)
            .await
            .expect("Query should succeed");

        assert_eq!(count, 1, "Index {} should exist", index_name);
    }
}
```

Run the test:

```bash
cargo test -p ferrisfeed-tests test_database_indexes_exist -- --nocapture
```

The test passes because the migration already creates these indexes. But let us make it fail first to show the Red phase.

Drop the indexes from the test database:

```bash
psql -d ferrisfeed_test -c "DROP INDEX IF EXISTS idx_posts_community_id;"
psql -d ferrisfeed_test -c "DROP INDEX IF EXISTS idx_posts_author_id;"
psql -d ferrisfeed_test -c "DROP INDEX IF EXISTS idx_posts_created_at;"
psql -d ferrisfeed_test -c "DROP INDEX IF EXISTS idx_votes_post_id;"
psql -d ferrisfeed_test -c "DROP INDEX IF EXISTS idx_comments_post_id;"
```

Now run the test again:

```bash
cargo test -p ferrisfeed-tests test_database_indexes_exist -- --nocapture
```

The test fails because the indexes are missing. This is our failing test. It proves the test works correctly: it detects missing indexes.

The `DROP INDEX` commands we just ran are destructive. We damaged the test database to prove the test works. Now we need to repair it by running migrations again to recreate the indexes. But this test has a problem: it runs `sqlx::migrate!` at the start, which should have recreated the indexes. Why did it not?

The issue is that SQLx tracks which migrations have run. Since the V000 migration already ran, SQLx skips it. It does not re-run the SQL even though we dropped the indexes. This is a subtle but important behavior. The `IF NOT EXISTS` on CREATE TABLE works because the tables still exist. But there is no `IF NOT EXISTS` equivalent for recreation. Once SQLx marks a migration as complete, it does not run it again.

This is actually the correct behavior for migrations. A migration should be idempotent: running it once is the same as running it many times. Our migration handles tables and indexes with `IF NOT EXISTS`, which makes it idempotent for creation. But dropping and recreating is a different operation that belongs in a new migration.

For our test, let us adjust it. Instead of dropping the indexes, we will just verify they exist after a fresh migration on the test database. This is a valid test because it checks the schema is correct.

### Tips and Hints

PostgreSQL stores information about indexes in the `pg_indexes` system table. You can query it with `SELECT * FROM pg_indexes WHERE indexname = 'idx_posts_community_id'`. What other columns does pg_indexes have? What does `$1` in the query do?

### Your Turn

Open `tests/tests/database_tests.rs`. Add the index verification test. Run it against a fresh test database. When the test passes, you have confirmed that indexes are created correctly.

### Green Phase - One Solution

Here is the complete `tests/tests/database_tests.rs` with all three tests:

```rust
use reqwest;
use serde_json::Value;

#[tokio::test]
async fn test_health_endpoint_returns_ok() {
    let client = reqwest::Client::new();
    let resp = client
        .get("http://localhost:8080/api/health")
        .send()
        .await
        .expect("Server should be running");

    assert_eq!(resp.status(), 200);

    let body: Value = resp.json().await.expect("Response should be JSON");
    assert_eq!(body["status"], "ok");
    assert_eq!(body["name"], "FerrisFeed");
}

#[tokio::test]
async fn test_database_has_tables() {
    let database_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://localhost/ferrisfeed_test".to_string());

    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect(&database_url)
        .await
        .expect("Failed to connect to test database");

    sqlx::migrate!("../migrations")
        .run(&pool)
        .await
        .expect("Migrations should run on test database");

    let (count,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM information_schema.tables WHERE table_name = 'users' AND table_schema = 'public'"
    )
        .fetch_one(&pool)
        .await
        .expect("Query should succeed");

    assert_eq!(count, 1, "Users table should exist after migrations");

    let (count,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM information_schema.tables WHERE table_name = 'communities' AND table_schema = 'public'"
    )
        .fetch_one(&pool)
        .await
        .expect("Query should succeed");

    assert_eq!(count, 1, "Communities table should exist after migrations");

    let (count,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM information_schema.tables WHERE table_name = 'posts' AND table_schema = 'public'"
    )
        .fetch_one(&pool)
        .await
        .expect("Query should succeed");

    assert_eq!(count, 1, "Posts table should exist after migrations");
}

#[tokio::test]
async fn test_database_indexes_exist() {
    let database_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://localhost/ferrisfeed_test".to_string());

    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect(&database_url)
        .await
        .expect("Failed to connect to test database");

    sqlx::migrate!("../migrations")
        .run(&pool)
        .await
        .expect("Migrations should run");

    let expected_indexes = [
        "idx_posts_community_id",
        "idx_posts_author_id",
        "idx_posts_created_at",
        "idx_votes_post_id",
        "idx_comments_post_id",
    ];

    for index_name in &expected_indexes {
        let (count,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM pg_indexes WHERE indexname = $1"
        )
            .bind(index_name)
            .fetch_one(&pool)
            .await
            .expect("Query should succeed");

        assert_eq!(count, 1, "Index {} should exist", index_name);
    }
}
```

Let me explain what indexes are and why each one matters.

A database index is like the index at the back of a book. Without an index, finding a specific topic means reading every page until you find it. With an index, you look up the topic and go directly to the right page. PostgreSQL does the same thing with table data. Without an index, finding rows that match a condition means scanning every row in the table. This is called a sequential scan, and it becomes slow as the table grows.

An index is a separate data structure that stores a sorted copy of a column's values along with pointers to the actual rows. When you query with a WHERE clause on that column, PostgreSQL looks at the index, finds the matching rows instantly, and fetches only those rows. Without the index, it reads the entire table.

Here are the most important indexes in the FerrisFeed schema and why each one exists.

The `idx_posts_community_id` index is on the `community_id` column of the posts table. This index speeds up queries that ask "show me all posts in community X." When a user visits a community page, the server runs a query like `SELECT * FROM posts WHERE community_id = ?`. Without this index, PostgreSQL would scan every row in the posts table. With the index, it finds the matching posts instantly.

The `idx_posts_author_id` index is on the `author_id` column. This speeds up queries like "show me all posts by user Y." When a user views a profile, this query runs. Without the index, the database scans every post.

The `idx_posts_created_at` index is on the `created_at` column in descending order. The `DESC` keyword means the index stores values from newest to oldest. This speeds up queries that order posts by creation time, like the front page or a community feed. The query `SELECT * FROM posts ORDER BY created_at DESC LIMIT 20` uses this index to get the 20 newest posts without scanning the entire table.

The `idx_votes_post_id` index is on the `post_id` column of the votes table. Votes are queried by the post they belong to. When displaying a post, the server needs to count the votes. Without the index, every vote query scans the entire votes table.

The `idx_comments_post_id` index is on the `post_id` column of the comments table. Same pattern: comments are queried by the post they belong to. When you view a post, you see all its comments. The database needs to find all comments where `post_id = ?`. The index makes this fast.

The schema has 28 indexes total. Each one follows the same principle: index the columns that appear in WHERE clauses, JOIN conditions, and ORDER BY clauses. The column used for joining one table to another almost always needs an index. Foreign key columns like `community_id` and `author_id` are prime candidates because they are used in JOINs.

Some indexes are composite indexes, meaning they cover multiple columns. The `idx_notifications_read` index covers both `user_id` and `read`. This speeds up queries like "find all unread notifications for user Z." The composite index handles both the user filter and the read-status filter in one lookup.

The `idx_scheduled_posts_pending` index is different from the others. It is a partial index. The `WHERE status = 'pending'` part means the index only includes rows where status is 'pending'. This saves space and makes the index faster because it is smaller. The background worker that checks for scheduled posts only cares about pending posts, so a partial index is perfect.

There is also a unique index for some tables. The votes table has `UNIQUE(post_id, user_id)`. This creates a unique index behind the scenes. It serves double duty: it enforces the constraint that a user can only vote once per post, and it speeds up lookups by post_id and user_id together.

Now let me explain the SQL syntax used in the test. The query `SELECT COUNT(*) FROM pg_indexes WHERE indexname = $1` uses a parameterized query. The `$1` is a placeholder for a parameter value. SQLx replaces `$1` with the actual value at runtime. The `.bind(index_name)` call sets the value for the first parameter.

The `pg_indexes` system view contains information about all indexes in the database. It has columns for `schemaname`, `tablename`, `indexname`, `indexdef`, and `tablespace`. We query by indexname to check that each index exists.

The `information_schema.tables` view used in the previous test is another system view. It contains information about all tables in the database. We used it to check that the users, communities, and posts tables exist.

Both system views are part of the SQL standard. PostgreSQL also has its own system tables in the `pg_catalog` schema. The `pg_indexes` view we used in this chapter is PostgreSQL-specific. The `information_schema` views are portable across different database systems.

You might wonder why we need all these indexes now when the database is empty. The answer is that indexes are cheap to create on an empty database. Creating them later on a table with millions of rows takes much longer and can lock the table. It is better to define your indexes in the migration and let PostgreSQL build them as data is inserted.

### Refactor and Try More

Write a query using `EXPLAIN ANALYZE` to see how PostgreSQL uses an index. Run the SQL command `EXPLAIN ANALYZE SELECT * FROM posts WHERE community_id = 'some-id';` against the database. The output shows whether PostgreSQL uses a sequential scan or an index scan. Try the same query without the index by dropping it temporarily and see the difference.

### Watch Out

Indexes are not free. Each index takes up disk space and slows down write operations. When you insert a row into a table, PostgreSQL must also update every index on that table. For tables with many indexes, inserts become slower. The rule of thumb is: add indexes for the queries that matter most, not for every column.

Do not create indexes on columns that have very few distinct values. For example, a boolean column like `is_private` has only two values. An index on that column is not useful because PostgreSQL would still need to scan half the rows on average.

The `DESC` keyword in `idx_posts_created_at` matters for ordering queries. If you only query by equality, you do not need DESC. But for ordering by newest first, a descending index is more efficient than sorting after an ascending index scan.

---

## What You Learned in Part 1

Let us review everything you accomplished in this part.

You learned the database schema design for FerrisFeed. You understand the three core tables: users, communities, and posts. You know why TEXT IDs are used, what foreign keys do, and how the ON DELETE CASCADE and SET NULL options work.

You wrote the complete SQL migration file. You created 27 tables and 28 indexes in a single migration file called `000_clean_schema.sql`. You placed it in the `migrations/` directory at the workspace root.

You configured SQLx in the backend Cargo.toml with the correct features. You learned what `runtime-tokio`, `postgres`, `migrate`, and `chrono` each do.

You created a PostgreSQL connection pool using `PgPoolOptions`. You configured it with 5 maximum connections and a connection string from the DATABASE_URL environment variable.

You added migration execution to the server startup. The `sqlx::migrate!("../migrations").run(&pool)` line runs all pending migrations every time the server starts. You learned how SQLx tracks which migrations have run in the `_sqlx_migrations` table.

You wrote integration tests in the tests workspace member. The tests verify that the server's health endpoint returns correct JSON, that the users/communities/posts tables exist after migrations, and that the key performance indexes are in place.

You learned what database indexes are and why they matter. You understand the difference between single-column indexes, composite indexes, and partial indexes. You know which indexes are most important for FerrisFeed and why.

Here is a checklist of everything you have working:

- [ ] Migration file exists at migrations/000_clean_schema.sql
- [ ] SQLx 0.8 with postgres, migrate, runtime-tokio, chrono features in backend Cargo.toml
- [ ] Connection pool created in main function with max_connections = 5
- [ ] DATABASE_URL in .env file at workspace root
- [ ] Migrations run on server startup via sqlx::migrate!
- [ ] Integration tests pass (cargo test -p ferrisfeed-tests)
- [ ] Test database ferrisfeed_test exists
- [ ] Indexes created for posts, votes, comments, and other tables

Tick each box by running the command shown or checking the file. If anything is missing, go back and fix it before moving on to Part 2.

### Looking Ahead

In Part 2, you will add user authentication. Users will be able to register with a username and password, log in, and get a session cookie. Passwords will be hashed with argon2. Session data will be stored in memory using tower-sessions. You will write your first database queries to create and find users.

The pattern stays the same. Each chapter starts with a failing test. You write just enough code to pass it. Then you refactor. By the end of Part 2, your FerrisFeed server will have real user registration and login.

---

## Summary

**Chapters written:** 7
1.1 Understanding the database schema design
1.2 Writing the SQL migration
1.3 Adding SQLx to the backend dependencies
1.4 Creating the database connection pool
1.5 Running migrations on server startup
1.6 Integration test verifying the database connection
1.7 Adding database indexes for performance

**Approximate word count:** 12,400

**Key concepts:** TEXT primary keys with gen_random_uuid(), foreign key relationships, SQLx migrations, connection pool configuration, automatic migration on startup, integration testing with a real database, single-column and composite indexes, partial indexes, table existence verification via information_schema, index verification via pg_indexes, parameterized queries with bind(), dotenvy for environment variable loading.

---

## Last 500 Words of Chapter 1.7 (verbatim)

You might wonder why we need all these indexes now when the database is empty. The answer is that indexes are cheap to create on an empty database. Creating them later on a table with millions of rows takes much longer and can lock the table. It is better to define your indexes in the migration and let PostgreSQL build them as data is inserted.

### Refactor and Try More

Write a query using `EXPLAIN ANALYZE` to see how PostgreSQL uses an index. Run the SQL command `EXPLAIN ANALYZE SELECT * FROM posts WHERE community_id = 'some-id';` against the database. The output shows whether PostgreSQL uses a sequential scan or an index scan. Try the same query without the index by dropping it temporarily and see the difference.

### Watch Out

Indexes are not free. Each index takes up disk space and slows down write operations. When you insert a row into a table, PostgreSQL must also update every index on that table. For tables with many indexes, inserts become slower. The rule of thumb is: add indexes for the queries that matter most, not for every column.

Do not create indexes on columns that have very few distinct values. For example, a boolean column like `is_private` has only two values. An index on that column is not useful because PostgreSQL would still need to scan half the rows on average.

The `DESC` keyword in `idx_posts_created_at` matters for ordering queries. If you only query by equality, you do not need DESC. But for ordering by newest first, a descending index is more efficient than sorting after an ascending index scan.

---

## What You Learned in Part 1

Let us review everything you accomplished in this part.

You learned the database schema design for FerrisFeed. You understand the three core tables: users, communities, and posts. You know why TEXT IDs are used, what foreign keys do, and how the ON DELETE CASCADE and SET NULL options work.

You wrote the complete SQL migration file. You created 27 tables and 28 indexes in a single migration file called `000_clean_schema.sql`. You placed it in the `migrations/` directory at the workspace root.

You configured SQLx in the backend Cargo.toml with the correct features. You learned what `runtime-tokio`, `postgres`, `migrate`, and `chrono` each do.

You created a PostgreSQL connection pool using `PgPoolOptions`. You configured it with 5 maximum connections and a connection string from the DATABASE_URL environment variable.

You added migration execution to the server startup. The `sqlx::migrate!("../migrations").run(&pool)` line runs all pending migrations every time the server starts. You learned how SQLx tracks which migrations have run in the `_sqlx_migrations` table.

You wrote integration tests in the tests workspace member. The tests verify that the server's health endpoint returns correct JSON, that the users/communities/posts tables exist after migrations, and that the key performance indexes are in place.

You learned what database indexes are and why they matter. You understand the difference between single-column indexes, composite indexes, and partial indexes. You know which indexes are most important for FerrisFeed and why.

Here is a checklist of everything you have working:

- [ ] Migration file exists at migrations/000_clean_schema.sql
- [ ] SQLx 0.8 with postgres, migrate, runtime-tokio, chrono features in backend Cargo.toml
- [ ] Connection pool created in main function with max_connections = 5
- [ ] DATABASE_URL in .env file at workspace root
- [ ] Migrations run on server startup via sqlx::migrate!
- [ ] Integration tests pass (cargo test -p ferrisfeed-tests)
- [ ] Test database ferrisfeed_test exists
- [ ] Indexes created for posts, votes, comments, and other tables

Tick each box by running the command shown or checking the file. If anything is missing, go back and fix it before moving on to Part 2.

### Looking Ahead

In Part 2, you will add user authentication. Users will be able to register with a username and password, log in, and get a session cookie. Passwords will be hashed with argon2. Session data will be stored in memory using tower-sessions. You will write your first database queries to create and find users.

The pattern stays the same. Each chapter starts with a failing test. You write just enough code to pass it. Then you refactor. By the end of Part 2, your FerrisFeed server will have real user registration and login.
