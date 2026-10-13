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

async fn pool() -> PgPool {
    let url = std::env::var("DATABASE_URL").unwrap_or_else(|_| {
        "postgres://piefed@localhost:5432/piefed".to_string()
    });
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
