//! Client state: who is logged in, and the one data-loading pattern every page
//! uses.

use leptos::prelude::*;
use leptos::task::spawn_local;
use std::cell::Cell;
use std::rc::Rc;

use crate::api::{self, ApiError};

/// `None` means "still loading". Keeping that distinct from an empty `Vec` and
/// from an error is what lets the pages show a spinner, an honest empty state,
/// or the server's message instead of a blank area.
pub type Load<T> = Option<Result<T, ApiError>>;

/// Load `fetch(key())` and reload it whenever a signal read inside `key`
/// changes.
///
/// Two details that are easy to get wrong and are the reason this is a helper
/// rather than copy-pasted per page:
///
/// * `key()` is called in the effect body, so the signals it reads are tracked.
///   Reading them inside the `async` block would track nothing — the closure
///   only runs when the future is first polled, which is outside the reactive
///   context, and the page would then never reload on a sort change.
/// * responses can arrive out of order (click "Hot" then "New" quickly), so each
///   run takes a ticket and only the newest run is allowed to write. Without it
///   a slow first request overwrites the newer one and the page shows results
///   for a sort the user has already left.
pub fn loader<K, T, Fut>(
    key: impl Fn() -> K + 'static,
    fetch: impl Fn(K) -> Fut + 'static,
) -> RwSignal<Load<T>>
where
    K: 'static,
    // The *value* must be Send + Sync for `RwSignal::new`; the future only has
    // to be `'static`, which is what lets `gloo-net`'s non-Send wasm futures
    // (and therefore `spawn_local`) be used here at all.
    T: Clone + Send + Sync + 'static,
    Fut: std::future::Future<Output = Result<T, ApiError>> + 'static,
{
    let out: RwSignal<Load<T>> = RwSignal::new(None);
    let generation = Rc::new(Cell::new(0u64));
    Effect::new(move |_| {
        let key = key();
        let mine = generation.get() + 1;
        generation.set(mine);
        out.set(None);
        // Build the future HERE: moving `fetch` into the async block instead
        // would make the effect `FnOnce`, and an effect that can only run once
        // is an effect that never reloads.
        let future = fetch(key);
        let generation = Rc::clone(&generation);
        spawn_local(async move {
            let result = future.await;
            if generation.get() == mine {
                out.set(Some(result));
            }
        });
    });
    out
}

/// The session, shared through context.
#[derive(Clone, Copy)]
pub struct Auth {
    pub username: RwSignal<Option<String>>,
    /// The signed-in account's id, so a comment can tell whether it was written
    /// by this reader (`post_reply_options.html` shows Edit only to the author).
    pub user_id: RwSignal<Option<i64>>,
    /// False until the stored token has been checked against `/api/auth/me`, so
    /// the nav does not flash "Log in" for a user who is already signed in.
    pub checked: RwSignal<bool>,
}

impl Auth {
    pub fn new() -> Self {
        let state = Self {
            username: RwSignal::new(None),
            user_id: RwSignal::new(None),
            checked: RwSignal::new(false),
        };

        if api::token().is_some() {
            spawn_local(async move {
                match api::me().await {
                    Ok(me) => {
                        state.username.set(Some(me.username));
                        state.user_id.set(Some(me.user_id));
                    }
                    // A revoked or expired token is not a session: drop it
                    // rather than leave the UI offering writes that will 401.
                    Err(e) if e.is_unauthorized() => api::set_token(None),
                    // Server unreachable: keep the token and try again on the
                    // next load. Do not sign the user out over a network blip.
                    Err(_) => {}
                }
                state.checked.set(true);
            });
        } else {
            state.checked.set(true);
        }
        state
    }

    /// Tracking read: `username` starts `None` and becomes `Some` when
    /// `/api/auth/me` answers, so a view that reads this untracked decides once,
    /// while the session is still resolving, and never re-renders. That is how
    /// the submit page came to tell a signed-in user "You need an account to
    /// post" underneath a header offering "Log out".
    pub fn is_logged_in(&self) -> bool {
        self.username.get().is_some()
    }

    pub fn start_session(&self, auth: &api::Auth) {
        api::set_token(Some(&auth.token));
        self.username.set(Some(auth.username.clone()));
        self.user_id.set(Some(auth.user_id));
        self.checked.set(true);
    }

    pub fn end_session(&self) {
        api::set_token(None);
        self.username.set(None);
        self.user_id.set(None);
    }
}

/// The session from context. Every page that writes needs it.
pub fn auth() -> Auth {
    use_context::<Auth>().expect("Auth is provided by App")
}
