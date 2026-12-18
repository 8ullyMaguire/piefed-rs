//! Upstream `mark_site_active` / `site_last_active` (`app/utils.py:104-121`)
//! and RSS ETag support.
//!
//! Upstream stores a millisecond timestamp under the Redis key
//! `site_last_active`; this build has no Redis client, so the value lives in a
//! process-wide atomic. It is initialized lazily to "now" and every post or
//! reply marks it again; ETags derived from it change whenever new content
//! arrives, and multiple readers observe the same initialized value.

use std::sync::atomic::{AtomicI64, Ordering};

static SITE_LAST_ACTIVE_MS: AtomicI64 = AtomicI64::new(0);

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Record that new content has arrived, so ETags based on
/// [`site_last_active`] change.
pub fn mark_site_active() -> i64 {
    let now = now_ms();
    SITE_LAST_ACTIVE_MS.store(now, Ordering::SeqCst);
    now
}

/// Timestamp of the most recent post or reply (millisecond string), for use in
/// ETags. Lazily initialized once to now if nothing has marked yet.
pub fn site_last_active() -> String {
    loop {
        let current = SITE_LAST_ACTIVE_MS.load(Ordering::SeqCst);
        if current != 0 {
            return current.to_string();
        }
        let now = now_ms();
        if SITE_LAST_ACTIVE_MS
            .compare_exchange(0, now, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            return now.to_string();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn site_last_active_is_stable_until_marked() {
        let first = site_last_active();
        let parsed: i64 = first.parse().expect("millisecond integer string");
        assert!(parsed > 1_600_000_000_000, "looks like milliseconds: {first}");
        assert_eq!(site_last_active(), first, "initialization is stable");

        std::thread::sleep(Duration::from_millis(2));
        let marked = mark_site_active();
        assert!(marked > parsed);
        assert_eq!(site_last_active(), marked.to_string());
    }
}
