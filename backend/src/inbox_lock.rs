//! Per-actor inbox serialization, the in-process equivalent of upstream
//! 72487b0f's Redis NX lock that stops several activities from one actor being
//! processed at the same time (and refreshing the same profile repeatedly).
//! The Axum build has no Redis client, so an async keyed mutex serializes the
//! request path; entries disappear once the last waiter releases them.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

type Map = HashMap<String, Arc<AsyncMutex<()>>>;

fn map() -> &'static Mutex<Map> {
    static MAP: OnceLock<Mutex<Map>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

pub struct ActorGuard {
    key: String,
    arc: Arc<AsyncMutex<()>>,
    guard: Option<OwnedMutexGuard<()>>,
}

impl Drop for ActorGuard {
    fn drop(&mut self) {
        // Release first, then remove the map entry only if no other task is
        // waiting on or holding the same Arc. A waiter that has already cloned
        // the Arc raises the count above two (map + this guard).
        self.guard.take();
        let mut guard = match map().lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        if Arc::strong_count(&self.arc) == 2 {
            // map + this Arc only (the OwnedMutexGuard holds an Arc but it
            // was dropped above; any queued waiter would make >= 3).
            guard.remove(&self.key);
        }
    }
}

/// Serialize inbox processing for activities whose actor is `actor_url`.
pub async fn lock_actor(actor_url: &str) -> ActorGuard {
    let key = actor_url.trim().to_lowercase();
    let arc = {
        let mut guard = match map().lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard
            .entry(key.clone())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    };
    let owned = Arc::clone(&arc).lock_owned().await;
    ActorGuard {
        key,
        arc,
        guard: Some(owned),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    #[tokio::test]
    async fn same_actor_is_serialized_and_other_actors_are_independent() {
        let first = lock_actor("https://example.test/u/alice").await;
        let acquired = Arc::new(AtomicUsize::new(0));
        let flag = Arc::clone(&acquired);
        let waiter = tokio::spawn(async move {
            let _g = lock_actor("https://EXAMPLE.test/u/ALICE").await;
            flag.fetch_add(1, Ordering::SeqCst);
        });
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(
            acquired.load(Ordering::SeqCst),
            0,
            "second activity from the same actor waited for the first"
        );
        // A different actor is not blocked by the held lock.
        let other = tokio::time::timeout(
            Duration::from_millis(200),
            lock_actor("https://example.test/u/bob"),
        )
        .await
        .expect("unrelated actor not blocked");
        drop(other);
        drop(first);
        tokio::time::timeout(Duration::from_secs(1), waiter)
            .await
            .expect("waiter resumed")
            .expect("waiter task");
        assert_eq!(acquired.load(Ordering::SeqCst), 1);

        // Map entry is removed after the final release.
        let guard = map().lock().unwrap();
        assert!(
            guard.is_empty(),
            "keyed lock entries cleaned up: {:?}",
            guard.keys().collect::<Vec<_>>()
        );
    }
}
