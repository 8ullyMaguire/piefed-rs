//! Shared UI pieces.
//!
//! Three states are represented everywhere and never collapsed into one: still
//! loading, failed (with the server's own message), and empty. A page that
//! renders an empty list for all three is how "the instance has no communities
//! yet" becomes indistinguishable from "the API is down" — the confusion this
//! frontend exists to remove.
//!
//! ## Why these class names
//!
//! This is a port of pyfedi, so the layout, navbar, post teaser and side pane
//! are written in **pyfedi's own DOM vocabulary** and styled by **pyfedi's own
//! stylesheet** (`app/static/styles.css`, vendored at `frontend/public/static/`)
//! plus Bootstrap 5.3.5. `post_teaser`, `post_utilities_bar`, `voting_buttons_new`,
//! `main_pane`, `side_pane`, `card` are pyfedi's, not invented here, so a change
//! upstream can be diffed against this file instead of guessed at.
//!
//! Pages not yet ported (the post page, the comment thread, every form) still
//! use Tailwind utilities, which is why `deploy-piefed.sh` still runs the
//! Tailwind CLI. M2/M3 of `docs/spec/2026-11-11-ui-parity.md` retire them.

use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::use_location;

use crate::api::{self, ApiError, Comment, Community, Post};
use crate::state::{self, Load};

// ─────────────────────────── layout ───────────────────────────

/// The site navbar — `app/templates/base.html:159-320`.
///
/// Differences from upstream, all deliberate for now:
/// * no `htmx` dropdowns (Communities/Explore menus are loaded from a partial);
///   the links navigate instead, which is what a CSR app has to do anyway;
/// * no notification bell / settings icons, because the endpoints behind them
///   are not ported (roadmap M4);
/// * the collapse is a signal rather than `bootstrap.bundle.js`. Bootstrap's
///   JS owns one attribute (`class="show"`) and does it by mutating a node
///   Leptos also renders, which is the classic way a hydrated app fights its
///   own DOM.
#[component]
pub fn Nav(site_name: Memo<String>) -> impl IntoView {
    let auth = state::auth();
    let location = use_location();
    let open = RwSignal::new(false);

    let active = move |path: &'static str| {
        let here = location.pathname.get();
        if path == "/" {
            here == "/"
        } else {
            here.starts_with(path)
        }
    };
    let item_class = move |path: &'static str| {
        if active(path) {
            "nav-item active"
        } else {
            "nav-item"
        }
    };

    // The current theme, seeded from what index.html's inline copy of
    // `set_theme.js` already put on <html>. The control reads and writes that
    // attribute directly — it is the same place Bootstrap's CSS looks — and
    // keeps its own copy only so the icon can follow.
    let theme = RwSignal::new(current_theme());
    // Whether the reader has chosen a theme in this session. Until they do the
    // icon stays at base.html's resting `fe-eye`.
    let theme_chosen = RwSignal::new(false);
    // `data-dark`/`data-light` are not typed attributes either; `setupLightDark`
    // reads them for the link's tooltip, so they are set on the node.
    let color_mode = NodeRef::<leptos::html::A>::new();
    Effect::new(move |_| {
        if let Some(el) = color_mode.get() {
            let _ = el.set_attribute("data-dark", "Dark mode");
            let _ = el.set_attribute("data-light", "Light mode");
            let _ = el.set_attribute(
                "data-bs-theme-value",
                if theme.get_untracked() == "dark" { "light" } else { "dark" },
            );
        }
    });
    Effect::new(move |_| {
        if let Some(el) = color_mode.get() {
            let _ = el.set_attribute(
                "data-bs-theme-value",
                if theme.get() == "dark" { "light" } else { "dark" },
            );
        }
    });

    // `data-bs-toggle` is not in Leptos 0.8's typed attribute set and `attr:`
    // emits nothing for plain elements, so it is set on the node. Bootstrap's
    // dropdown data-api is delegated on `document`, so an attribute added after
    // mount still opens the menu (and the earlier attempt proved the cost of
    // assuming `attr:` works: the attribute was simply absent from the DOM and
    // the menu never opened).
    let account_toggle = NodeRef::<leptos::html::A>::new();
    Effect::new(move |_| {
        if let Some(el) = account_toggle.get() {
            let _ = el.set_attribute("data-bs-toggle", "dropdown");
        }
    });
    // `base.html:201` gives the Communities toggle `data-bs-toggle="dropdown"`.
    // Same reason as the account toggle above: the attribute is not in Leptos's
    // typed set, so it is set on the node after mount and Bootstrap's delegated
    // data-api picks it up.
    let communities_toggle = NodeRef::<leptos::html::A>::new();
    Effect::new(move |_| {
        if let Some(el) = communities_toggle.get() {
            let _ = el.set_attribute("data-bs-toggle", "dropdown");
        }
    });

    view! {
        <div class="navbar navbar-expand-lg sticky-lg-top">
            <div class="container-lg pl-lg-0" role="banner">
                // `base.html:160` — the back affordance iOS users get instead of a
                // system back gesture; upstream hides it with CSS until needed.
                <a href="#" id="navbar-back-ios" aria-label="Back">
                    <span class="fe fe-back"></span>
                </a>
                <a class="navbar-brand" href="/" aria-label="To home page">
                    <img
                        src="/static/images/piefed_logo_full_t_300x300.svg"
                        alt="Logo"
                        width="50"
                        height="50"
                    />
                    {move || site_name.get()}
                </a>
                <button
                    id="navbar-toggler"
                    class="navbar-toggler"
                    type="button"
                    aria-controls="navbarSupportedContent"
                    aria-expanded=move || if open.get() { "true" } else { "false" }
                    aria-label="Toggle navigation"
                    on:click=move |_| open.update(|o| *o = !*o)
                >
                    <span class="navbar-toggler-icon"></span>
                </button>

                <div
                    // `base.html:197` — `collapse navbar-collapse{% if
                    // current_user.is_authenticated %} authenticated{% endif %}`.
                    class=move || {
                        let signed_in = auth.username.get().is_some();
                        match (open.get(), signed_in) {
                            (true, true) => "collapse navbar-collapse show authenticated",
                            (true, false) => "collapse navbar-collapse show",
                            (false, true) => "collapse navbar-collapse authenticated",
                            (false, false) => "collapse navbar-collapse",
                        }
                    }
                    id="navbarSupportedContent"
                    role="navigation"
                >
                    <ul class="nav navbar-nav text-end text-lg-start">
                        // `base.html:200-203` — the Communities dropdown, the same
                        // markup signed in and out. Upstream fills
                        // `div.communities_menu` from `main.communities_menu` over
                        // htmx; this port has no such partial, so the menu carries
                        // the links it can serve. The class vocabulary is upstream's
                        // because `styles.css` positions the popup by it.
                        <li class="nav-item dropdown communities_menu_parent">
                            <a
                                class="nav-link dropdown-toggle"
                                href="/communities"
                                aria-haspopup="true"
                                aria-expanded="false"
                                node_ref=communities_toggle
                            >
                                "Communities"
                            </a>
                            <ul class="dropdown-menu communities_menu text-end text-lg-start">
                                <li><a class="dropdown-item" href="/communities">"All communities"</a></li>
                                <li><a class="dropdown-item" href="/tags">"Tags"</a></li>
                                <li><a class="dropdown-item" href="/statistics">"Statistics"</a></li>
                            </ul>
                        </li>
                        <li class=item_class("/tags")>
                            <a class="nav-link" href="/tags">"Tags"</a>
                        </li>
                        <li class=item_class("/about")>
                            <a class="nav-link" href="/about">"About"</a>
                        </li>
                        // Estate network link: Atlas is the metadata catalogue for the Polaris
                        // sites. Deliberately outside pyfedi's own navbar parity, like the estate
                        // topbar on the other properties, so a reader can move between siblings.
                        <li class="nav-item">
                            <a
                                class="nav-link"
                                href="https://atlas.polarisocial.xyz"
                                title="Polaris Atlas media catalogue"
                            >"Atlas"</a>
                        </li>
                        // `base.html:297` — the search item is unconditional, which
                        // is why an anonymous page carries `#search` too. The page
                        // behind it is S11 work; until then `/search` lands on the
                        // router's not-found page rather than vanishing from the nav.
                        <li class="nav-item content-center" aria-label="Search">
                            <a class="nav-link" id="search" href="/search" title="Search">
                                <span class="fe fe-search"></span>
                            </a>
                        </li>
                        {move || match auth.username.get() {
                            Some(name) => view! {
                                // `:222-267` — the account dropdown. Only the
                                // items whose target this port actually serves
                                // are rendered; pyfedi's View profile, Edit
                                // profile, Chats, Bookmarks, Follow requests,
                                // Activity alerts, Scheduled posts and Hidden
                                // posts all point at pages this port has not
                                // built, and a dropdown full of 404s is not a
                                // port of the dropdown.
                                <li class="nav-item dropdown account_menu_parent">
                                    <a
                                        class="nav-link dropdown-toggle"
                                        href="#"
                                        node_ref=account_toggle
                                        aria-haspopup="true"
                                        aria-expanded="false"
                                        // Upstream's toggle says "Account" and
                                        // identifies the reader through the
                                        // "View profile" item inside it. This
                                        // port has no profile page, so the name
                                        // rides on the toggle's title and
                                        // accessible name instead of
                                        // disappearing from the navbar.
                                        title=name.clone()
                                        aria-label=format!("Account, signed in as {name}")
                                    >"Account"</a>
                                    <ul class="dropdown-menu text-end text-lg-start">
                                        <li>
                                            <a class="dropdown-item" href="/submit">"Submit post"</a>
                                        </li>
                                        <li>
                                            // `:263` is `<a class="dropdown-item"
                                            // href="/auth/logout">`; this API
                                            // revokes with a POST, so the item
                                            // renders in the same place and does
                                            // the same thing.
                                            <a
                                                class="dropdown-item"
                                                href="/"
                                                on:click=move |ev| {
                                                    ev.prevent_default();
                                                    auth.end_session();
                                                    spawn_local(async move { let _ = api::logout().await; });
                                                }
                                            >"Log out"</a>
                                        </li>
                                    </ul>
                                </li>
                                // `:293-295`
                                <li class="nav-item content-center create_menu_parent">
                                    <a class="nav-link" href="/submit" title="Create post">
                                        <span class="fe fe-plus"></span>
                                    </a>
                                </li>
                            }.into_any(),
                            // Until the stored token has been checked, show nothing
                            // rather than flashing "Log in" at a signed-in user.
                            None if !auth.checked.get() => view! {
                                <li class="nav-item right"><span class="nav-link">&hellip;</span></li>
                            }.into_any(),
                            None => view! {
                                <li class="nav-item right">
                                    <a class="nav-link" href="/login">"Log in"</a>
                                </li>
                                <li class="nav-item">
                                    <a class="nav-link" href="/register">"Register"</a>
                                </li>
                            }.into_any(),
                        }}
                        // `base.html:298` — the colour-mode control. pyfedi's
                        // behaviour is `static/js/scripts.js:486-520`
                        // (`setupLightDark`): read `data-bs-theme-value`, store
                        // it, set `data-bs-theme`, and swap the icon between
                        // `fe-sun` and `fe-moon`.
                        <li class="nav-item content-center" aria-label="Color mode">
                            <a
                                class="nav-link"
                                id="color_mode"
                                href="#"
                                tabindex=""
                                // `scripts.js:495-513` retitles the control to
                                // the theme a click would switch TO, and sets
                                // the same text as `aria-label`.
                                title=move || if theme.get() == "dark" { "Light mode" } else { "Dark mode" }
                                aria-label=move || if theme.get() == "dark" { "Light mode" } else { "Dark mode" }
                                node_ref=color_mode
                                on:click=move |ev| {
                                    ev.prevent_default();
                                    let next = if theme.get_untracked() == "dark" {
                                        "light"
                                    } else {
                                        "dark"
                                    };
                                    theme_chosen.set(true);
                                    theme.set(next.to_string());
                                    set_stored_theme(next);
                                }
                            >
                                // `base.html:298` ships `class="fe fe-eye"` on the
                                // icon and lets `set_theme.js` swap it on click.
                                // Same here: the eye is the resting state, and the
                                // sun/moon only appears once the reader has chosen.
                                <span
                                    id="color_mode_icon"
                                    class=move || match theme_chosen.get() {
                                        false => "fe fe-eye",
                                        true if theme.get() == "dark" => "fe fe-sun",
                                        true => "fe fe-moon",
                                    }
                                ></span>
                            </a>
                        </li>
                    </ul>
                </div>
            </div>
        </div>
    }
}

/// pyfedi's footer — `app/templates/base.html:333-350`, reduced to the links the
/// port actually has. A link to `/modlog` that 404s would be worse than its
/// absence.
#[component]
pub fn Footer() -> impl IntoView {
    view! {
        <footer class="footer mt-auto" role="contentinfo">
            // `base.html:324` — the install prompt, hidden until the browser says
            // the app is installable. The id and the button classes are upstream's
            // because `static/js/scripts.js` shows it by that id.
            <p class="text-center mt-4">
                <button class="btn btn-primary" style="display: none;" id="btn_add_home_screen">
                    "Install PieFed app"
                </button>
            </p>
            <div class="text-center">
                <p>
                    <a href="/about">"About"</a>
                    {" | "}
                    <a href="/communities">"Communities"</a>
                    {" | "}
                    <a href="/tags">"Tags"</a>
                </p>
            </div>
            // `base.html:339` — where `scripts.js` writes the month's reading time.
            <p
                role="timer"
                id="timeSpent"
                class="text-center mt-4"
                title="How long you have spent on this site this month."
            ></p>
        </footer>
    }
}

/// pyfedi's bottom navigation (`base.html:341-353`), the `d-lg-none` bar below
/// 992px. It is rendered outside the collapse container, so it is the only nav a
/// phone reader gets without opening the hamburger.
///
/// Two of upstream's five entries have no page here: `/explore` and `/search`
/// are not built, and `Settings` is not either. The bar carries the entries that
/// answer — Home, Communities, Tags, and Login (or nothing) — because a bottom
/// bar whose links 404 is worse than a shorter one.
#[component]
pub fn MobileNav() -> impl IntoView {
    let auth = state::auth();
    view! {
        <nav class="d-lg-none mobilenav nav nav-pills nav-fill border-top">
            <a class="nav-link py-2 small" href="/">
                <span class="fe fe-home"></span>
                <br />
                "Home"
            </a>
            <a class="nav-link py-2 small" href="/communities">
                <span class="fe fe-communities"></span>
                <br />
                "Communities"
            </a>
            <a class="nav-link py-2 small" href="/tags">
                <span class="fe fe-label"></span>
                <br />
                "Tags"
            </a>
            <a class="nav-link py-2 small" href="https://atlas.polarisocial.xyz" title="Polaris Atlas media catalogue">
                <span class="fe fe-globe"></span>
                <br />
                "Atlas"
            </a>
            // `base.html:347` — the bottom bar's Search entry.
            <a class="nav-link py-2 small" href="/search" id="search-link">
                <span class="fe fe-search"></span>
                <br />
                "Search"
            </a>
            {move || if auth.username.get().is_some() {
                ().into_any()
            } else {
                view! {
                    <a class="nav-link py-2 small" href="/login">
                        <span class="fe fe-join"></span>
                        <br />
                        "Login"
                    </a>
                }.into_any()
            }}
        </nav>
    }
}


/// The shell's three dialogs — `base.html:354-382`.
///
/// They are on every pyfedi page and idle until a script opens them, which is why
/// the port renders them once at the root rather than per page: `#voting_dialog`
/// is opened by the vote buttons, `#reaction_dialog` by the reaction picker, and
/// `#loading_animation` by any htmx request. Rendering the markup without the
/// handlers yet is deliberate — the class and id vocabulary is what `styles.css`
/// and `scripts.js` address, and a later milestone wires behaviour without having
/// to move markup around.
#[component]
pub fn ShellDialogs() -> impl IntoView {
    view! {
        <dialog id="voting_dialog">
            <div class="p-3">
                <div class="d-flex justify-content-between align-items-center mb-3">
                    <h5 class="mb-0">"Voting Options"</h5>
                    <button
                        type="button"
                        class="btn-close"
                        aria-label="Close"
                        id="voting_dialog_close"
                    ></button>
                </div>
                <div class="d-grid gap-2">
                    <button type="button" class="btn btn-success" id="voting_dialog_upvote_public">
                        <i class="fe fe-arrow-up"></i>
                        "Upvote (federated)"
                    </button>
                    <button type="button" class="btn btn-outline-success" id="voting_dialog_upvote_private">
                        <i class="fe fe-arrow-up"></i>
                        "Upvote (local)"
                    </button>
                    <button type="button" class="btn btn-outline-danger" id="voting_dialog_downvote_private">
                        <i class="fe fe-arrow-down"></i>
                        "Downvote (local)"
                    </button>
                    <button type="button" class="btn btn-danger" id="voting_dialog_downvote_public">
                        <i class="fe fe-arrow-down"></i>
                        "Downvote (federated)"
                    </button>
                </div>
                <p align="center" class="mt-3 mb-0 small">"Local votes are a bit more private."</p>
            </div>
        </dialog>
        <dialog id="reaction_dialog">
            <div class="d-flex justify-content-between align-items-center mb-3">
                <h5 class="mb-0">"React with an emoji"</h5>
                <button
                    type="button"
                    class="btn-close"
                    aria-label="Close"
                    id="reaction_dialog_close"
                ></button>
            </div>
            <div id="reaction_dialog_contents"></div>
        </dialog>
        <div id="loading_animation" class="hidden">
            <img src="/static/images/spinner.svg" alt="Loading" />
        </div>
    }
}

// ─────────────────────── colour mode (`set_theme.js`) ───────────────────────

/// The theme actually on the document, which index.html's inline copy of
/// `static/js/set_theme.js` set before first paint.
fn current_theme() -> String {
    leptos::web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.document_element())
        .and_then(|h| h.get_attribute("data-bs-theme"))
        .unwrap_or_else(|| "dark".to_string())
}

/// `setStoredTheme` + `setTheme` from `set_theme.js`, applied to the same two
/// places pyfedi's own script touches: `localStorage['theme']` and
/// `<html data-bs-theme>`.
fn set_stored_theme(next: &str) {
    let Some(win) = leptos::web_sys::window() else {
        return;
    };
    if let Some(html) = win.document().and_then(|d| d.document_element()) {
        let _ = html.set_attribute("data-bs-theme", next);
    }
    if let Ok(Some(storage)) = win.local_storage() {
        let _ = storage.set_item("theme", next);
    }
}

// ─────────────────────────── states ───────────────────────────

#[component]
pub fn Loading() -> impl IntoView {
    view! {
        <p class="text-center my-4" role="status">"Loading…"</p>
    }
}

#[component]
pub fn ErrorNote(error: ApiError) -> impl IntoView {
    view! {
        <div class="alert alert-danger" role="alert">
            {error.message}
        </div>
    }
}

/// Props are plain values, and a caller that needs them to react wraps the whole
/// component in a closure. That keeps this component free of prop-conversion
/// guesswork, which is the kind of thing that compiles into a UI that silently
/// never updates.
#[component]
pub fn EmptyState(
    title: String,
    hint: String,
    #[prop(optional)] action_href: Option<String>,
    #[prop(optional)] action_label: Option<String>,
) -> impl IntoView {
    view! {
        <div class="my-4 text-center">
            <h3>{title}</h3>
            <p>{hint}</p>
            {action_href.map(|href| view! {
                <a class="btn btn-primary" href=href>{action_label.unwrap_or_else(|| "Continue".to_string())}</a>
            })}
        </div>
    }
}

/// Render `Load<T>` through the three-state convention.
pub fn render_load<T, V>(
    load: RwSignal<Load<T>>,
    render: impl Fn(T) -> V + Send + Sync + 'static,
) -> impl IntoView
where
    // The returned view closure has to be `Send + Sync`, so everything it
    // captures must be: the signal, and the renderer. `V` itself only needs
    // `Send` — `AnyView`, which every caller ends up with, holds a `NonNull` and
    // is deliberately not `Sync`.
    T: Clone + Send + Sync + 'static,
    V: IntoView + Send + 'static,
{
    move || match load.get() {
        None => view! { <Loading /> }.into_any(),
        Some(Err(e)) => view! { <ErrorNote error=e /> }.into_any(),
        Some(Ok(value)) => render(value).into_any(),
    }
}

// ─────────────────────────── parts ───────────────────────────

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VoteKind {
    Post,
    Comment,
}

/// Up/down voting — `post/post_teaser/_macros.html:104-145` (`render_utilities_bar`).
///
/// It calls the API itself rather than taking a callback, because the vote
/// response `{score, user_vote}` is the only place the viewer's own vote is
/// published for that item — a page-level refetch would rebuild this component
/// with `mine = 0` and drop the highlight the user just earned. The score shown
/// is always the server's number, and a failed vote rolls the arrow back and
/// says why instead of looking like it worked.
#[component]
pub fn VoteButtons(
    kind: VoteKind,
    id: i64,
    #[prop(into)] initial_score: Signal<i32>,
) -> impl IntoView {
    let auth = state::auth();
    let score = RwSignal::new(initial_score.get_untracked());
    Effect::new(move |_| score.set(initial_score.get()));
    let mine = RwSignal::new(0i32);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);

    let cast = move |value: i32| {
        if busy.get_untracked() {
            return;
        }
        if !auth.is_logged_in() {
            error.set(Some("Log in to vote.".into()));
            return;
        }
        // Clicking the arrow you already chose would re-send the same value,
        // and the API has no "retract": leave the vote as it is rather than
        // fake a retraction the server never sees.
        if mine.get_untracked() == value {
            return;
        }
        let previous = mine.get_untracked();
        mine.set(value);
        busy.set(true);
        spawn_local(async move {
            let result = match kind {
                VoteKind::Post => api::vote_post(id, value).await,
                VoteKind::Comment => api::vote_comment(id, value).await,
            };
            match result {
                Ok(vote) => {
                    score.set(vote.score);
                    error.set(None);
                }
                Err(e) => {
                    mine.set(previous);
                    error.set(Some(e.message));
                }
            }
            busy.set(false);
        });
    };

    view! {
        <div class="voting_buttons_new" aria-live="assertive">
            <div
                class=move || if mine.get() == 1 { "upvote_button voted_up" } else { "upvote_button" }
                role="button"
                tabindex="0"
                aria-label="UpVote button."
                on:click=move |_| cast(1)
            >
                <span class="fe fe-arrow-up"></span>
            </div>
            <span class="score" aria-live="assertive">{move || score.get()}</span>
            <div
                class=move || if mine.get() == -1 { "downvote_button voted_down" } else { "downvote_button" }
                role="button"
                tabindex="0"
                aria-label="DownVote button."
                on:click=move |_| cast(-1)
            >
                <span class="fe fe-arrow-down"></span>
            </div>
            {move || error.get().map(|e| view! {
                <span class="small text-warning ms-1">{e}</span>
            })}
        </div>
    }
}

/// A post's hashtags, as links to the pages that list them.
///
/// One component for the card and the post page: two copies would be two chances
/// to render a tag as text that cannot be clicked, which is a tag the reader can
/// see and not use.
#[component]
pub fn TagStrip(tags: Vec<String>) -> impl IntoView {
    view! {
        <div class="post_tags mt-1">
            {tags.into_iter().map(|tag| {
                let href = format!("/tags/{tag}");
                view! {
                    <span class="post_tag"><a href=href>{format!("#{tag}")}</a></span>
                }
            }).collect_view()}
        </div>
    }
}

/// The first paragraph of a sanitised HTML body.
///
/// Upstream passes `first_paragraph(post.body_html)` into the teaser
/// (`post/post_teaser/_macros.html:309`); a teaser that shows the whole body is
/// a different page. Cutting at the first `</p>` keeps the markup balanced,
/// which a character count cannot promise.
fn first_paragraph(html: &str) -> Option<String> {
    let trimmed = html.trim();
    if trimmed.is_empty() {
        return None;
    }
    match trimmed.find("</p>") {
        Some(end) => Some(trimmed[..end + 4].to_string()),
        // No paragraph element (a bare inline fragment): the first line is the
        // only honest clip.
        None => Some(trimmed.lines().next().unwrap_or_default().to_string()),
    }
}

/// A post in the feed — `post/_post_teaser.html` + `post/post_teaser/_macros.html`
/// `render_link` (`:290-315`) and `render_title` (`:32-84`).
///
/// Deviations from upstream markup, named:
/// * no `@instance` suffix after the community/author name: the API does not
///   publish `ap_domain` for either, and inventing one would be a lie about
///   federation (the port declares no federation today);
/// * no flair, emoji reactions, cross-post count or options dropdown: those
///   endpoints are unported (roadmap M2);
/// * a post whose `community_id`/`user_id` is NULL renders `[deleted]` labels
///   rather than failing to deserialize. Three such rows exist in the deployed
///   database and one of them blanked the entire feed.
#[component]
pub fn PostCard(post: Post) -> impl IntoView {
    let href = format!("/post/{}", post.id);
    let community = post
        .community_name
        .clone()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "[deleted]".into());
    let author = post
        .author_username
        .clone()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "[deleted]".into());
    let when_iso = post.created_at.clone();
    let when = api::relative_time(&post.created_at);
    let score = post.score;
    let reply_count = post.reply_count;
    let preview = post.body_html.as_deref().and_then(first_paragraph);
    // pyfedi splits the teaser by post type (`_post_teaser.html:9-30`); the only
    // difference that shows today is the thumbnail column's icon, so that is the
    // only split made here.
    let is_link = post.url.is_some();
    let external = post.url.clone().unwrap_or_else(|| href.clone());

    view! {
        <div class=format!("h-entry pb-0 post_teaser type_{}", post.kind) id=format!("post_{}", post.id)>
            <div class="row">
                <div class="col post_teaser_body">
                    // The thumbnail column is INSIDE the body, not a sibling of it:
                    // `post/post_teaser/_macros.html:290-305` opens
                    // `<div class="col post_teaser_body">` first and only then
                    // `<div class="col_thumbnail thumbnail lbw">`. That nesting is
                    // what makes `float: right` matter — as a flex sibling the
                    // float is ignored and the column became a 170px empty gutter
                    // on the LEFT (measured at 1440px, against piefed.social's
                    // thumbnail sitting at x=749 of an 878px column).
                    //
                    // `lbw` is pyfedi's low-bandwidth variant (icon instead of a
                    // thumbnail image), which is the only one this port can render:
                    // the API publishes no image for a post.
                    <div class="col_thumbnail thumbnail lbw">
                        <a
                            class="post_link"
                            href=external.clone()
                            rel="nofollow ugc"
                            target="_blank"
                            aria-label="Follow link"
                        >
                            // The icon is decoration; the link is not. `aria-hidden` used to sit on the
                            // wrapper, which hid a focusable link from assistive technology and is what
                            // axe reports as aria-hidden-focus (5 nodes on the front page). It belongs
                            // on the glyph.
                            <span aria-hidden="true" class=if is_link { "fe fe-external fe-external-noimg" } else { "fe fe-reply" }></span>
                        </a>
                    </div>
                    <h3>
                        {post.sticky.then(|| view! { <span class="fe fe-sticky-left"></span> })}
                        <a class="post_teaser_title_a" href=href.clone()>{post.title.clone()}</a>
                        {post.url.clone().map(|url| view! {
                            <span class="domain_link">
                                "("
                                <a href=url rel="nofollow ugc" target="_blank">{host_of(&url)}</a>
                                ")"
                            </span>
                        })}
                        {post.nsfw.then(|| view! { <span class="warning_badge nsfw" title="Not safe for work">"nsfw"</span> })}
                        {post.nsfl.then(|| view! { <span class="warning_badge nsfl" title="Potentially emotionally scarring content">"nsfl"</span> })}
                    </h3>
                    <div class="author small">
                        <a href=format!("/c/{community}")>
                            {community.clone()}
                        </a>
                        {" by "}
                        <a href=format!("/u/{author}") class="author_link" rel="author">
                            {author.clone()}
                        </a>
                        {" "}
                        <time datetime=when_iso.clone() title=when_iso>{when}</time>
                    </div>
                    {preview.map(|html| view! {
                        <div class="post_teaser_link_preview small post_teaser_clickable" inner_html=html></div>
                    })}
                    {(!post.tags.is_empty()).then(|| view! { <TagStrip tags=post.tags.clone() /> })}
                    <div class="post_utilities_bar">
                        <div class="post_replies_link">
                            <a href=format!("{href}#post_replies") aria-label="View comments">
                                <span class="fe fe-reply"></span>
                                {" "}
                                <span>{reply_count}</span>
                                <span class="visually-hidden">" comments"</span>
                            </a>
                        </div>
                        <VoteButtons kind=VoteKind::Post id=post.id initial_score=Signal::derive(move || score) />
                    </div>
                </div>
            </div>
        </div>
    }
}

/// pyfedi's `ngettext` for the two counts a community shows. English-only, which
/// is what this port is until i18n (roadmap M6).
pub fn plural(n: i64, one: &'static str, many: &'static str) -> &'static str {
    if n == 1 {
        one
    } else {
        many
    }
}

/// The host of a URL, for pyfedi's `(domain)` link in a teaser title.
fn host_of(url: &str) -> String {
    url.split("://")
        .nth(1)
        .unwrap_or(url)
        .split('/')
        .next()
        .unwrap_or(url)
        .trim_start_matches("www.")
        .to_string()
}

#[component]
pub fn CommunityCard(community: Community) -> impl IntoView {
    let name = community.name.clone();
    let description = community
        .description
        .clone()
        .filter(|d| !d.trim().is_empty())
        .map(|d| d.chars().take(200).collect::<String>());
    view! {
        <li class="list-group-item">
            <span class="render_community">
                <a href=format!("/c/{name}")>{community.title.clone()}</a>
            </span>
            <div class="small">
                {format!(
                    "{} {} · {} {}",
                    community.post_count,
                    plural(community.post_count as i64, "post", "posts"),
                    community.subscriptions_count,
                    plural(community.subscriptions_count as i64, "subscriber", "subscribers"),
                )}
            </div>
            {description.map(|d| view! { <div class="small text-muted">{d}</div> })}
        </li>
    }
}

/// pyfedi's community side pane: the `community_actions` card
/// (`_side_pane.html:4-40`) and the `about_community` card (`:87-130`).
///
/// Extracted from the post page, which carried it inline, so the post page, the
/// community page and any later page that includes `_side_pane.html` render one
/// component instead of three copies that drift.
#[component]
pub fn CommunitySidePane(community: Community, on_change: Callback<()>) -> AnyView {
    let auth = state::auth();
    let cid = community.id;
    let name = community.name.clone();
    let title = community.title.clone();
    let description = community
        .description
        .clone()
        .filter(|d| !d.trim().is_empty());
    let rules = community.rules.clone().filter(|r| !r.trim().is_empty());
    let joined = community.is_member.unwrap_or(false);
    let posts = community.post_count;
    let members = community.subscriptions_count;
    let local_only = community.local_only;
    let private = community.private;

    view! {
        <div class="card" id="community_actions">
            <div class="card-body">
                <div class="row mb-2">
                    <div class="col-6">
                        <a class="w-100 btn btn-primary" href=format!("/submit?community={name}")>
                            "Create post"
                        </a>
                    </div>
                    <div class="col-6">
                        {move || if !auth.is_logged_in() {
                            view! {
                                <a class="w-100 btn btn-outline-secondary" href="/login">"Join"</a>
                            }.into_any()
                        } else if joined {
                            view! {
                                <button
                                    class="w-100 btn btn-warning"
                                    on:click=move |_| {
                                        leptos::task::spawn_local(async move {
                                            let _ = api::leave_community(cid).await;
                                            // Re-read rather than trusting the click.
                                            on_change.run(());
                                        });
                                    }
                                >"Leave"</button>
                            }.into_any()
                        } else {
                            view! {
                                <button
                                    class="w-100 btn btn-primary"
                                    on:click=move |_| {
                                        leptos::task::spawn_local(async move {
                                            let _ = api::join_community(cid).await;
                                            on_change.run(());
                                        });
                                    }
                                >"Join"</button>
                            }.into_any()
                        }}
                    </div>
                </div>
            </div>
        </div>

        // `:87-130`
        <div class="card mt-3" id="about_community">
            <div class="card-header">
                <h2>{title}</h2>
            </div>
            <div class="card-body">
                {local_only.then(|| view! {
                    <p class="border bg-body-secondary border-secondary rounded-pill text-center px-3 py-1">
                        "This community does not federate with other instances."
                    </p>
                })}
                {private.then(|| view! {
                    <p class="border bg-body-secondary border-secondary rounded-pill text-center px-3 py-1">
                        "This community is private and only visible to members."
                    </p>
                })}
                {description.map(|d| view! { <p>{d}</p> })}
                {rules.map(|r| view! {
                    <div>
                        <hr />
                        <h3>"Rules"</h3>
                        <div style="white-space: pre-wrap">{r}</div>
                    </div>
                })}
                <p class="small text-muted mb-0">
                    {format!(
                        "{posts} {} · {members} {}",
                        plural(posts as i64, "post", "posts"),
                        plural(members as i64, "subscriber", "subscribers"),
                    )}
                </p>
            </div>
        </div>
    }
    .into_any()
}

/// One reply and the replies nested under it.
///
/// pyfedi's thread is **nested**, not indented: `post/_post_replies.html:31-35`
/// includes `_post_reply_teaser.html`, which recurses into its own `children`
/// block at `:184-198` inside `div.replies.depth_{n}`. Flattening the list and
/// pushing it right with a margin produces the same picture and none of the
/// structure — a screen reader loses the levels, and `role="treeitem"` on a
/// flat list is a lie — so the port nests.
#[derive(Clone, PartialEq)]
pub struct CommentNode {
    pub comment: Comment,
    pub children: Vec<CommentNode>,
}

/// Group the flat reply list into pyfedi's tree.
///
/// Sibling order is **the API's order, not re-sorted here**: the listing already
/// applied the requested `sort` (`backend/src/comment.rs` `order_clause`), and a
/// second ordering in the client would silently disagree with `?sort=top`.
fn tree(comments: Vec<Comment>) -> Vec<CommentNode> {
    use std::collections::HashMap;

    let mut children: HashMap<Option<i64>, Vec<Comment>> = HashMap::new();
    for comment in comments {
        children.entry(comment.parent_id).or_default().push(comment);
    }

    fn walk(
        parent: Option<i64>,
        children: &mut HashMap<Option<i64>, Vec<Comment>>,
    ) -> Vec<CommentNode> {
        children
            .remove(&parent)
            .unwrap_or_default()
            .into_iter()
            .map(|comment| {
                let id = comment.id;
                CommentNode {
                    comment,
                    children: walk(Some(id), children),
                }
            })
            .collect()
    }

    walk(None, &mut children)
}

/// `post/_post_replies.html` — the sort buttons, the `#replies` tree, and the
/// recursive teaser.
#[component]
pub fn CommentThread(
    comments: Vec<Comment>,
    #[prop(into)] sort: Signal<String>,
    on_sort: Callback<String>,
    on_reply: Callback<(i64, String)>,
    can_reply: Signal<bool>,
) -> impl IntoView {
    let total = comments.len() as i64;
    let nodes = tree(comments);
    // `_post_replies.html:14-26`: Hot / Top / New / Old, with the titles pyfedi
    // gives them. `hot` reads `post_reply.ranking` (pyfedi `app/post/util.py:172`).
    let sorts = [
        ("hot", "Hot", "Sort by magic"),
        ("top", "Top", "Comments with the most upvotes"),
        ("new", "New", "Show newest first"),
        ("old", "Old", "Show oldest first"),
    ];

    view! {
        <div class="row">
            <div class="col">
                <h2 class="visually-hidden">{plural(total, "Comment", "Comments")}</h2>
                <div class="btn-group mt-1 mb-2">
                    {sorts
                        .into_iter()
                        .map(|(key, label, title)| {
                            let href_sort = key.to_string();
                            let current = key.to_string();
                            let click = key.to_string();
                            view! {
                                <a
                                    href=format!("?sort={href_sort}#post_replies")
                                    title=title
                                    rel="nofollow noindex"
                                    class=move || {
                                        if sort.get() == current {
                                            "btn btn-sm btn-primary"
                                        } else {
                                            "btn btn-sm btn-outline-secondary"
                                        }
                                    }
                                    on:click=move |ev| {
                                        ev.prevent_default();
                                        on_sort.run(click.clone());
                                    }
                                >{label}</a>
                            }
                        })
                        .collect_view()}
                </div>

                // `_post_replies.html:30`
                <div
                    id="replies"
                    class="comments"
                    role="tree"
                    aria-label="Comments"
                    aria-expanded="true"
                >
                    {nodes
                        .into_iter()
                        .map(|node| {
                            view! { <CommentItem node=node on_reply=on_reply can_reply=can_reply /> }
                        })
                        .collect_view()}
                </div>
            </div>
        </div>
    }
}

/// `post/_post_reply_teaser.html` — one `div.container.comment`, recursing into
/// `div.replies.depth_{n}` for its children.
///
/// The classes are pyfedi's: `comment`, plus `low_score` (score ≤ −10 and
/// non-zero, `:17`), `distinguished`, `answer`. `original_poster`, `my_comment`
/// and `reported` depend on the post's author, the viewer and a report table the
/// reply payload does not carry; they are deliberately absent rather than
/// guessed — a wrong `original_poster` badge is worse than none.
#[component]
pub fn CommentItem(
    node: CommentNode,
    on_reply: Callback<(i64, String)>,
    can_reply: Signal<bool>,
) -> AnyView {
    let comment = node.comment;
    let children = node.children;

    let cid = comment.id;
    let post_id = comment.post_id;
    let depth = comment.depth;
    let username = comment.username.clone();
    let score = comment.score;
    let up_votes = comment.up_votes;
    let down_votes = comment.down_votes;
    let deleted = comment.deleted;
    let deleted_by = comment.deleted_by;
    let author_id = comment.user_id;
    let distinguished = comment.distinguished;
    let answer = comment.answer;
    let replies_enabled = comment.replies_enabled;
    let body_html = comment.body_html.clone();
    let body_text = comment.body.clone();
    let created_at = comment.created_at.clone();
    let edited_at = comment.edited_at.clone();
    let child_count = comment.child_count;

    // The reader's own collapse, which starts from the server's answer for this
    // viewer (`collapsed` is resolved per-viewer in the backend, threshold and
    // all) rather than from a threshold re-derived here.
    let open = RwSignal::new(!comment.collapsed);
    let reply_open = RwSignal::new(false);
    let draft = RwSignal::new(String::new());
    let stored_collapsible = RwSignal::new(comment.collapsible);
    let can_moderate = comment.can_moderate;
    // `post_reply_edit_inline.html` — the body is swapped for a form, not sent
    // to another page. `body_current` is what the thread re-renders after a
    // successful save, so the DOM shows the server's answer rather than the
    // textarea's contents.
    let editing = RwSignal::new(false);
    let edit_body = RwSignal::new(comment.body.clone());
    let body_current = RwSignal::new(comment.body.clone());
    let html_current = RwSignal::new(comment.body_html.clone());
    let edited_current = RwSignal::new(comment.edited_at.clone());
    let viewer = crate::state::auth();
    // `post_reply_options.html:3-15` shows Edit only to the reply's author.
    let is_author = move || Some(author_id) == viewer.user_id.get() && author_id != 0;

    let mut classes = String::from("container comment");
    // `_post_reply_teaser.html:17` — `{% if post_reply.score and post_reply.score <= -10 %}`
    if score != 0 && score <= -10 {
        classes.push_str(" low_score");
    }
    if distinguished {
        classes.push_str(" distinguished");
    }
    if answer {
        classes.push_str(" answer");
    }

    let depth_class = format!("replies hidable depth_{depth}");
    // `aria-level` is not in Leptos 0.8's typed attribute set, and `attr:` is
    // emitted literally, so it is set on the node. pyfedi writes
    // `aria-level="{{ post_reply.depth+1 }}"` (`_post_reply_teaser.html:17`);
    // a tree whose items do not announce their level is not a tree.
    let node = NodeRef::<leptos::html::Div>::new();
    let level = (depth + 1).to_string();
    Effect::new(move |_| {
        if let Some(el) = node.get() {
            let _ = el.set_attribute("aria-level", &level);
        }
    });
    let time_iso = created_at.clone();
    let time_text = api::relative_time(&created_at);
    let edited = edited_at.clone();

    view! {
        <div node_ref=node class=classes id=format!("comment_{cid}") role="treeitem">
            // `:31-64` — who wrote it and when. pyfedi's `render_username` emits
            // the `u/` link; the flair spans it may add are not in this payload.
            <div class="row">
                <div class="col-auto comment_author">
                    <span class="visually-hidden">"by"</span>
                    <a class="author_link" href=format!("/u/{username}")>{username.clone()}</a>
                    {distinguished.then(|| view! {
                        <span class="fe fe-distinguished orangered" title="Moderator"></span>
                    })}
                    <span class="comment_time">
                        <a href=format!("/post/{post_id}#comment_{cid}")>
                            // Reads the signal, not the value captured at
                            // mount: an in-line edit has to show its own
                            // "edited …" without a page reload.
                            {move || match edited_current.get() {
                                Some(when) => {
                                    let iso = when.clone();
                                    let text = api::relative_time(&when);
                                    view! {
                                        <>{ "edited " }<time datetime=iso.clone() title=iso>{text}</time></>
                                    }.into_any()
                                }
                                None => {
                                    let iso = time_iso.clone();
                                    view! {
                                        <time datetime=iso.clone() title=iso.clone()>{time_text.clone()}</time>
                                    }.into_any()
                                }
                            }}
                        </a>
                    </span>
                    <span class="visually-hidden">{format!(" depth: {}", depth + 1)}</span>
                    {deleted.then(|| view! {
                        <span class="red fe fe-delete" title="Comment deleted"></span>
                    })}
                </div>
            </div>

            // `:66-78` — the body, or pyfedi's two deleted sentences.
            <div class="row comment_body hidable" style=move || if open.get() { "" } else { "display: none" }>
                <div class="col-12 pr-0">
                    {move || if deleted {
                        if deleted_by.is_some() && deleted_by != Some(author_id) {
                            view! { <p>"Deleted by moderator"</p> }.into_any()
                        } else {
                            view! { <p>"Deleted by author"</p> }.into_any()
                        }
                    } else if editing.get() {
                        // `post_reply_edit_inline.html:5-60` — the form replaces
                        // the body in place (upstream swaps `.comment_body`'s
                        // innerHTML). The textarea id is upstream's:
                        // `reply_body_<comment id>`.
                        let id_attr = format!("reply_body_{cid}");
                        let fieldset_id = format!("post_reply_{cid}_edit_options");
                        let preview_id = format!("textarea_reply_edit_preview_{cid}");
                        let cancel_id = format!("comment_edit_cancel_{cid}");
                        view! {
                            <div class="col-12 pr-0 mt-2 edit_reply">
                                <form role="form" on:submit=move |ev| {
                                    ev.prevent_default();
                                    let text = edit_body.get_untracked();
                                    spawn_local(async move {
                                        match api::edit_comment(cid, &text).await {
                                            Ok(saved) => {
                                                body_current.set(saved.body.clone());
                                                html_current.set(saved.body_html.clone());
                                                edited_current.set(saved.edited_at.clone());
                                                editing.set(false);
                                            }
                                            Err(_) => {
                                                // Leave the form open: the text
                                                // is still in the textarea, and
                                                // closing it would throw away
                                                // what the reader typed.
                                            }
                                        }
                                    });
                                }>
                                    <div class="mb-3 required">
                                        <label class="form-label" for=id_attr.clone()>"Body"</label>
                                        <textarea
                                            class="form-control"
                                            id=id_attr.clone()
                                            name=id_attr
                                            rows="6"
                                            required
                                            prop:value=move || edit_body.get()
                                            on:input=move |ev| edit_body.set(event_target_value(&ev))
                                        ></textarea>
                                    </div>
                                    <fieldset id=fieldset_id class="mt-2 coolfieldset collapsed">
                                        <legend>"More options"</legend>
                                    </fieldset>
                                    <div class="container mt-2">
                                        <div class="row">
                                            <div class="col-auto px-1">
                                                <input
                                                    class="btn btn-primary btn-md"
                                                    id="submit"
                                                    name="submit"
                                                    type="submit"
                                                    value="Save"
                                                />
                                            </div>
                                            <div class="col-auto pe-1 ms-auto">
                                                <a
                                                    class="btn btn-outline-secondary"
                                                    id=cancel_id
                                                    href="#"
                                                    on:click=move |ev| {
                                                        ev.prevent_default();
                                                        editing.set(false);
                                                    }
                                                >"Cancel"</a>
                                            </div>
                                        </div>
                                    </div>
                                </form>
                                <div class="row">
                                    <div class="col">
                                        <div id=preview_id class="reply_preview"></div>
                                    </div>
                                </div>
                            </div>
                        }.into_any()
                    } else if let Some(html) = html_current.get() {
                        view! { <div inner_html=html></div> }.into_any()
                    } else {
                        // No rendered body in the payload (older row): show the
                        // source rather than nothing.
                        view! { <p style="white-space: pre-wrap">{body_text.clone()}</p> }.into_any()
                    }}

                </div>
            </div>

            // `:103-179` — reply, votes, collapse, options.
            <div class="comment_actions hidable" style=move || if open.get() { "" } else { "display: none" }>
                <div class="post_replies_link">
                    {if replies_enabled {
                        view! {
                            <a
                                href=format!("/post/{post_id}#comment_{cid}")
                                rel="nofollow noindex"
                                on:click=move |ev| {
                                    ev.prevent_default();
                                    reply_open.update(|o| *o = !*o);
                                }
                            >
                                <span class="fe fe-reply"></span>
                                <span class="hide_skinny_mobile">" reply"</span>
                            </a>
                        }.into_any()
                    } else {
                        view! {
                            <span class="fe fe-lock text-muted" title="locked"></span>
                            <span class="hide_skinny_mobile">" "</span>
                        }.into_any()
                    }}
                </div>

                <VoteButtons kind=VoteKind::Comment id=cid initial_score=Signal::derive(move || score) />
                // The score's own tooltip carries the split, as pyfedi's does
                // (`_comment_voting_buttons.html:9`: `title="{{ up }}, {{ down }}"`).
                <span class="visually-hidden">{format!("{up_votes} up, {down_votes} down")}</span>

                <div class="hide_button">
                    <a
                        href="#"
                        title=move || if open.get() { "Collapse" } else { "Un-collapse" }
                        on:click=move |ev| {
                            ev.prevent_default();
                            open.update(|o| *o = !*o);
                        }
                    >
                        <span class=move || if open.get() { "fe fe-collapse" } else { "fe fe-expand" }></span>
                    </a>
                </div>

                // `_post_reply_teaser.html:162-172` — the options dropdown.
                // Upstream fills it over htmx with `post_reply_options.html`;
                // this renders the items that have a backend here: Edit for the
                // author (`:3-15`), and the moderator's collapsible switch.
                {move || {
                    if !viewer.is_logged_in() {
                        return ().into_any();
                    }
                    let id_attr = format!("comment_options_link_{cid}");
                    let menu_id = id_attr.clone();
                    view! {
                        <div class="dropdown">
                            <a
                                href="#"
                                data-bs-toggle="dropdown"
                                rel="nofollow noindex"
                                aria-expanded="false"
                                id=id_attr
                                aria-label="Comment options"
                            >
                                <span class="fe fe-options" title="Options"></span>
                            </a>
                            <ul class="dropdown-menu" style="width: 320px" aria-labelledby=menu_id>
                                {move || (is_author() && !deleted).then(|| view! {
                                    <li>
                                        <a
                                            class="dropdown-item no-underline"
                                            role="button"
                                            href="#"
                                            on:click=move |ev| {
                                                ev.prevent_default();
                                                edit_body.set(body_current.get_untracked());
                                                editing.set(true);
                                            }
                                        >
                                            <span class="fe fe-edit"></span>
                                            " Edit"
                                        </a>
                                    </li>
                                })}
                                {can_moderate.then(|| view! {
                                    <li>
                                        <a
                                            class="dropdown-item no-underline"
                                            role="button"
                                            href="#"
                                            on:click=move |ev| {
                                                ev.prevent_default();
                                                let next = !stored_collapsible.get_untracked();
                                                spawn_local(async move {
                                                    if api::set_comment_collapsible(cid, next).await.is_ok() {
                                                        stored_collapsible.set(next);
                                                    }
                                                });
                                            }
                                        >
                                            <span class="fe fe-options"></span>
                                            // `post_reply_options.html:20-30`
                                            {move || if stored_collapsible.get() { " Make non-collapsible" } else { " Make collapsible" }}
                                        </a>
                                    </li>
                                })}
                            </ul>
                        </div>
                    }.into_any()
                }}
            </div>

            // `:181` — where pyfedi's inline reply form is swapped in. Ours is
            // already a form in the page; `add_reply_inline.html` is ledger row 3.
            // `post/add_reply_inline.html:1-40` — the form pyfedi swaps into
            // `#reply_to_{id}`. Comment and Cancel are the two controls this port
            // can honour; Preview (`post.preview`), Insert image (MediaLibrary)
            // and the language select need endpoints it does not have, and a
            // button that answers nothing is worse than an absent one.
            <div id=format!("reply_to_{cid}") class="hidable">
                {move || reply_open.get().then(|| view! {
                    <form
                        on:submit=move |ev| {
                            ev.prevent_default();
                            let value = draft.get_untracked();
                            if value.trim().is_empty() {
                                return;
                            }
                            on_reply.run((cid, value));
                            draft.set(String::new());
                            reply_open.set(false);
                        }
                    >
                        <div class="row">
                            <div class="col">
                                <textarea
                                    name="body"
                                    id=format!("textarea_in_reply_to_{cid}")
                                    class="form-control autoresize"
                                    rows="5"
                                    autofocus
                                    required
                                    aria-required="true"
                                    placeholder=""
                                    prop:value=move || draft.get()
                                    on:input=move |ev| draft.set(event_target_value(&ev))
                                ></textarea>
                            </div>
                        </div>
                        <div class="row mb-3">
                            <div class="col-8">
                                <button type="submit" class="btn btn-primary mt-2">"Comment"</button>
                                <a
                                    href="#"
                                    class="btn btn-outline-secondary mt-2"
                                    on:click=move |ev| {
                                        ev.prevent_default();
                                        draft.set(String::new());
                                        reply_open.set(false);
                                    }
                                >"Cancel"</a>
                            </div>
                        </div>
                    </form>
                })}
            </div>

            // `:184-198` — the nested replies, one group per depth.
            {(!children.is_empty()).then(|| view! {
                <div class=depth_class role="group">
                    {children
                        .into_iter()
                        .map(|child| {
                            view! { <CommentItem node=child on_reply=on_reply can_reply=can_reply /> }
                        })
                        .collect_view()}
                </div>
            })}
            {(!can_reply.get() && child_count > 0).then(|| view! { <span></span> })}
        </div>
    }
    .into_any()
}
