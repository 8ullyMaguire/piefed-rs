#![recursion_limit = "512"]
use sqlx::postgres::PgPoolOptions;
use tracing_subscriber;

use piefed_backend::{config, instance, post};

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt::init();
    dotenvy::dotenv().ok();

    if std::env::args().nth(1).as_deref() == Some("refresh-jsonld-contexts") {
        match piefed_backend::ld_signature::download_bundled_contexts().await {
            Ok(written) => {
                for (filename, url) in written {
                    println!("{filename} <- {url}");
                }
                return;
            }
            Err(e) => {
                eprintln!("Failed to download contexts: {e}");
                std::process::exit(1);
            }
        }
    }

    let database_url =
        std::env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/piefed".to_string());

    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect(&database_url)
        .await
        .expect("Failed to connect to Postgres");

    sqlx::migrate!("../migrations")
        .run(&pool)
        .await
        .expect("Failed to run migrations");

    if std::env::args().nth(1).as_deref() == Some("purge_remote_image_cache") {
        let dry_run = std::env::args().any(|a| a == "--dry-run");
        let upload_dir = std::env::var("UPLOAD_DIR").unwrap_or_else(|_| "uploads".to_string());
        let server_prefix = format!("{}/", config::ap_base().trim_end_matches('/'));
        match piefed_backend::ops::purge_remote_image_cache(
            &pool,
            std::path::Path::new(&upload_dir),
            &server_prefix,
            dry_run,
        )
        .await
        {
            Ok(summary) => {
                println!("{} remote file rows to clear", summary.remote_rows_cleared);
                if dry_run {
                    for path in &summary.would_remove {
                        println!("would remove {path}");
                    }
                    println!(
                        "Done. Would remove {} orphaned remote cache files.",
                        summary.would_remove.len()
                    );
                } else {
                    println!(
                        "Done. Removed {} orphaned remote cache files.",
                        summary.removed
                    );
                }
                return;
            }
            Err(e) => {
                eprintln!("purge_remote_image_cache failed: {e}");
                std::process::exit(1);
            }
        }
    }

    // pyfedi creates this instance's own row at init. Without it the site-wide
    // posting warning has nowhere to live (`WHERE domain = $1` matches nothing,
    // and an empty result reads as "not configured"), federation cannot resolve
    // the local instance by domain, and the instance lists have to guess which
    // row is local by id. Not fatal: an instance with no row still serves, it
    // just cannot be configured as itself.
    let local_domain = config::stored_domain();
    match instance::ensure_local_instance(&pool, &local_domain).await {
        Ok(id) => tracing::info!("local instance row ready: {local_domain} (id {id})"),
        Err(e) => tracing::error!("could not create the local instance row: {e}"),
    }

    // Stamp the local instance on rows written before the write paths stamped
    // it. A NULL instance_id is not "local" to any of the instance filters
    // upstream writes -- `NULL NOT IN (...)` is NULL -- so until this runs, a
    // reader who blocked any instance sees every pre-existing local post and
    // reply as if it came from a blocked place. Idempotent, so it is safe on
    // every boot.
    match post::backfill_local_instances(&pool).await {
        Ok(()) => tracing::info!("local instance stamped on rows that carried none"),
        Err(e) => tracing::error!("could not backfill local instance ids: {e}"),
    }

    // CORS configured inline on the final router

    // Every route lives in the library; the process only chooses where to serve them.
    let app = piefed_backend::build_router(pool.clone());

    let port: u16 = std::env::var("PORT")
        .unwrap_or_else(|_| "8006".to_string())
        .parse()
        .expect("PORT must be a valid u16");
    // BIND_ADDR lets a deployment keep the app on loopback and leave nginx as
    // the only public listener (the pattern every other service on the deploy
    // host uses), without which the app is reachable directly on whatever the
    // LAN can route to. Unset means 0.0.0.0 — local dev unchanged.
    let addr = piefed_backend::bind_addr(port);
    tracing::info!("PieFed-RS server running on {}", addr);
    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(listener) => listener,
        Err(e) => {
            // A bare `.unwrap()` here produces "called Result::unwrap() on an
            // Err value: Os { code: 98, ... }" with no mention of the port or
            // what to do — and the default port (8006) is already held by an
            // unrelated service on the build host, so this fires on a plain
            // `cargo run`. Name the port and the fix instead.
            let hint = if e.kind() == std::io::ErrorKind::AddrInUse {
                format!(
                    " — port {port} is already in use; another process holds it \
                     (set PORT to a free port, e.g. PORT=8099)"
                )
            } else {
                String::new()
            };
            tracing::error!("could not bind {addr}: {e}{hint}");
            std::process::exit(1);
        }
    };
    // ── RSS feed ticker ──────────────────────────────────────────
    // pyfedi runs `rss_feeds()` under celery beat. There is no task queue in
    // this build, so a plain interval task takes its place — same rules, same
    // function the admin endpoint calls. `RSS_TICK_SECONDS=0` disables it (the
    // endpoint still works), which is what the test suite sets so a run cannot
    // have real HTTP fetches happening behind it.
    let tick_seconds: u64 = std::env::var("RSS_TICK_SECONDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300);
    if tick_seconds > 0 {
        let tick_pool = pool.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(tick_seconds));
            interval.tick().await; // the first tick is immediate; wait a period
            loop {
                interval.tick().await;
                match piefed_backend::rss_ingest::process_due_feeds(&tick_pool, 25, None).await {
                    Ok(summary) if summary.feeds_due > 0 => tracing::info!(
                        "rss: {} due, {} ok, {} failed, {} posts",
                        summary.feeds_due,
                        summary.feeds_ok,
                        summary.feeds_failed,
                        summary.posts_created
                    ),
                    Ok(_) => {}
                    Err(e) => tracing::warn!("rss tick failed: {}", e),
                }
            }
        });
    }

    // ── Instance health ticker ───────────────────────────────────
    // pyfedi refreshes every remote instance from celery beat's maintenance batch
    // (`app/cli.py` → `monitor_healthy_instances`,
    // `app/shared/tasks/maintenance.py:530`): nodeinfo discovery, then nodeinfo,
    // then the site's own registration policy into `liability`. There is no task
    // queue in this build, so an interval task takes its place — the same function
    // the admin endpoint calls, exactly as the RSS and send-queue tickers do.
    //
    // Until this existed, `instance.failures`, `.dormant`, `.gone_forever` and
    // `.liability` had READERS and NO WRITER anywhere in the port: the send queue's
    // dormant/410 handling and two admin listings all consulted fields nothing could
    // set, so a remote instance could never become dormant and `liability` could only
    // ever be whatever a hand-written SQL statement left behind.
    //
    // `INSTANCE_TICK_SECONDS=0` disables it (the endpoint still works), which is what
    // the test suite sets so a run cannot make real HTTP requests to real domains
    // behind it. The scheme override exists for the same reason (see the module docs).
    let instance_tick: u64 = std::env::var("INSTANCE_TICK_SECONDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3600);
    if instance_tick > 0 {
        let instance_pool = pool.clone();
        let scheme = std::env::var("INSTANCE_FETCH_SCHEME").unwrap_or_else(|_| "https".to_string());
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(instance_tick));
            interval.tick().await; // the first tick is immediate; wait a period
            loop {
                interval.tick().await;
                match piefed_backend::instance_health::monitor_healthy_instances(&instance_pool, &scheme).await {
                    Ok(outcome) if outcome.considered > 0 => tracing::info!(
                        "instance_health: {} considered, {} discovered, {} refreshed, {} failed, {} liability, {} banned",
                        outcome.considered,
                        outcome.discovered,
                        outcome.refreshed,
                        outcome.failed,
                        outcome.liability,
                        outcome.banned
                    ),
                    Ok(_) => {}
                    Err(e) => tracing::warn!("instance_health tick failed: {}", e),
                }
            }
        });
    }

    // ── Outbound delivery ticker ─────────────────────────────────
    // pyfedi drains SendQueue from a cron command every five minutes
    // (`app/cli.py:963`, `CronJobLog(frequency=timedelta(minutes=5))`) and runs
    // its send-queue cleanup in the same maintenance pass. There is no task queue
    // in this build, so an interval task takes its place — the same function the
    // admin endpoint calls, exactly as the RSS ticker does.
    //
    // Until this existed, NOTHING called the drain: outbound federation happened
    // only if an admin happened to request `GET /admin/drain-send-queue`, so a
    // local post reached its community's remote followers never.
    //
    // `SEND_QUEUE_TICK_SECONDS=0` disables it (the endpoint still works), which is
    // what the test suite sets so a run cannot make real HTTP requests behind it.
    let send_tick: u64 = std::env::var("SEND_QUEUE_TICK_SECONDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300);
    if send_tick > 0 {
        let send_pool = pool.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(send_tick));
            interval.tick().await; // the first tick is immediate; wait a period
            loop {
                interval.tick().await;
                match piefed_backend::send_queue::drain_send_queue(&send_pool).await {
                    Ok(outcome) if outcome.attempted > 0 => tracing::info!(
                        "send_queue: {} attempted, {} sent, {} retried, {} dropped, {} deferred",
                        outcome.attempted,
                        outcome.sent,
                        outcome.retried,
                        outcome.dropped,
                        outcome.deferred
                    ),
                    Ok(_) => {}
                    Err(e) => tracing::warn!("send_queue tick failed: {}", e),
                }
                match piefed_backend::send_queue::cleanup_sent_rows(&send_pool).await {
                    Ok(0) => {}
                    Ok(n) => tracing::info!("send_queue: removed {n} delivered rows past retention"),
                    Err(e) => tracing::warn!("send_queue cleanup failed: {}", e),
                }
            }
        });
    }

    axum::serve(listener, app.into_make_service())
        .await
        .unwrap();
}
