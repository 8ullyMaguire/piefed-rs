//! v1.8.x schema-parity guard.
//!
//! pyfedi added a set of columns/tables between v1.7.8 and v1.8.4 (see
//! `migrations/006_v18x_parity.sql` for the per-migration mapping). This test
//! pins them so a future migration that drops or renames one fails loudly,
//! instead of surfacing as a runtime ColumnDecode/NotFound at read time.
//!
//! It talks to the database directly (DATABASE_URL), not to the server, so it
//! runs in the same pass as the API tests without needing a live HTTP server.

use sqlx::{PgPool, Row};

/// The test database. Required, like `PIEFED_TEST_URL` and for the same reason.
///
/// The fallback here used to be `postgres://piefed@localhost:5432/piefed` — the
/// **deployed** instance's own URL. This file only reads, but the integration
/// pass it runs in writes, and on any host whose Postgres trusts local
/// connections a run without this variable set would have written test rows into
/// the live database. It failed loudly on the deployment only because that role
/// needs a password (`28P01 password authentication failed`): the failure was the
/// accident that protected production, not a guarantee.
fn database_url() -> String {
    std::env::var("DATABASE_URL").unwrap_or_else(|_| {
        panic!(
            "DATABASE_URL must point at a throwaway database, not the deployed one. \
             There is no default on purpose — the previous fallback was the deployed \
             instance's URL. Use e.g. postgres://piefed@127.0.0.1:5455/piefed_test"
        )
    })
}

async fn pool() -> PgPool {
    let url = database_url();
    PgPool::connect(&url).await.expect("db connect")
}

/// (table, column) pairs required for v1.8.x parity.
const REQUIRED_COLUMNS: &[(&str, &str)] = &[
    // pyfedi 230b284eaa7f_instance_liability
    ("instance", "defederated"),
    ("instance", "defederated_reason"),
    ("instance", "liability"),
    // pyfedi 944c5ae8f4ba_posting_warning
    ("instance", "posting_warning"),
    // pyfedi 77af2bc5bc3b_community_hashtag
    ("community", "default_hashtag"),
    ("community_flair", "default_hashtag"),
    // pyfedi e94c00548fff_comm_posting_warning
    ("community", "posting_warning_override"),
    ("community", "posting_warning"),
    // pyfedi abdb0f420a57_community_rss_url
    ("community", "rss_url"),
    // pyfedi d4e8677025cd_reposters
    ("post", "from_reposter"),
    ("user", "reposter"),
    ("user", "reposter_override"),
    ("user", "ignore_reposters"),
    // present since earlier tiers, pinned here so they cannot regress
    ("post", "sticky"),
    ("post", "instance_sticky"),
    ("post_reply", "collapsible"),
    ("post_reply", "replies_enabled"),
    ("post_reply", "sticky"),
];

const REQUIRED_TABLES: &[&str] = &["rss_feed", "rss_feed_item"];

/// Columns whose *type* is load-bearing: (table, column, sql_type).
///
/// Existing is not the same as being right, and this file proved it. The
/// presence check above passed for `community.posting_warning` for months while
/// the column was BOOLEAN and pyfedi's is VARCHAR(512) — a mismatch that is
/// invisible until something reads it, at which point sqlx fails with a
/// ColumnDecode error, which is precisely what the doc comment at the top of
/// this file says these tests exist to prevent. A moderator could only set the
/// warning to `true`; there was no message for anyone to read.
///
/// So: anything that stores *text* a human wrote goes here with its type. Only
/// list columns where getting the type wrong breaks behaviour — a wrong type on
/// a counter is a rounding question, a wrong type on a message is a feature that
/// cannot exist.
const REQUIRED_COLUMN_TYPES: &[(&str, &str, &str)] = &[
    // The posting warnings (migration 010). pyfedi `app/models.py`: all three
    // are `db.Column(db.String(512))`.
    ("community", "posting_warning", "character varying"),
    ("community", "posting_warning_override", "character varying"),
    ("instance", "posting_warning", "character varying"),
    // pyfedi `77af2bc5bc3b_community_hashtag`: a hashtag, not a flag.
    ("community", "default_hashtag", "character varying"),
    ("community_flair", "default_hashtag", "character varying"),
    // The float columns (migration 016). pyfedi declares them `db.Float`
    // (`app/models.py:1042, 1043, 1741, 1742, 2854`), and SQLAlchemy's
    // `Float` without a precision is Postgres `double precision` — NOT
    // `real` (float4), which is what this port had.
    //
    // The width is not a cosmetic choice, and it is pinned here because two
    // different failures came out of it:
    //   * a float4 column read as `f64` is a DECODE ERROR in sqlx, so the
    //     admin user list answered HTTP 500 on every call;
    //   * a float4 column silently discards the 7-place rounding the port
    //     deliberately mirrors from upstream, so the stored value was not
    //     the computed value.
    ("user", "reputation", "double precision"),
    ("user", "attitude", "double precision"),
    ("post", "ranking", "double precision"),
    ("post", "ranking_scaled", "double precision"),
    ("post_reply", "ranking", "double precision"),
];

#[tokio::test]
async fn v18x_columns_exist() {
    let pool = pool().await;
    let mut missing = Vec::new();

    for (table, column) in REQUIRED_COLUMNS {
        let row = sqlx::query(
            "SELECT 1 FROM information_schema.columns \
             WHERE table_schema = 'public' AND table_name = $1 AND column_name = $2",
        )
        .bind(table)
        .bind(column)
        .fetch_optional(&pool)
        .await
        .expect("information_schema query failed");

        if row.is_none() {
            missing.push(format!("{table}.{column}"));
        }
    }

    pool.close().await;
    assert!(missing.is_empty(), "missing v1.8.x columns: {missing:?}");
}

#[tokio::test]
async fn v18x_text_columns_have_the_right_type() {
    let pool = pool().await;
    let mut wrong = Vec::new();

    for (table, column, expected) in REQUIRED_COLUMN_TYPES {
        let actual: Option<String> = sqlx::query_scalar(
            "SELECT data_type FROM information_schema.columns \
             WHERE table_schema = 'public' AND table_name = $1 AND column_name = $2",
        )
        .bind(table)
        .bind(column)
        .fetch_optional(&pool)
        .await
        .expect("information_schema query failed");

        match actual {
            Some(ty) if ty == *expected => {}
            Some(ty) => wrong.push(format!("{table}.{column} is {ty}, expected {expected}")),
            None => wrong.push(format!("{table}.{column} does not exist")),
        }
    }

    pool.close().await;
    assert!(
        wrong.is_empty(),
        "columns with the wrong type — these are written by humans, so a wrong \
         type means the feature cannot work: {wrong:?}"
    );
}

#[tokio::test]
async fn v18x_rss_tables_exist_with_dedup_key() {
    let pool = pool().await;

    for table in REQUIRED_TABLES {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM information_schema.tables \
             WHERE table_schema = 'public' AND table_name = $1)",
        )
        .bind(table)
        .fetch_one(&pool)
        .await
        .expect("table existence query failed");
        assert!(exists, "missing table {table}");
    }

    // The feed-item de-duplication index is what stops a re-fetched feed from
    // re-posting the same item; assert the unique index rather than the table.
    let idx: String = sqlx::query(
        "SELECT indexdef FROM pg_indexes WHERE schemaname='public' \
         AND tablename='rss_feed_item' AND indexname='ix_rss_feed_item_feed_guid'",
    )
    .fetch_optional(&pool)
    .await
    .expect("index query failed")
    .map(|r| r.get::<String, _>("indexdef"))
    .unwrap_or_default();

    pool.close().await;
    assert!(
        idx.contains("UNIQUE"),
        "rss_feed_item(feed_id, guid) must be UNIQUE, got: {idx:?}"
    );
}
