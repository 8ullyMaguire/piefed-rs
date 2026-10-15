//! Shared UI pieces.
//!
//! Three states are represented everywhere and never collapsed into one: still
//! loading, failed (with the server's own message), and empty. A page that
//! renders an empty list for all three is how "the instance has no communities
//! yet" becomes indistinguishable from "the API is down" — the confusion this
//! frontend exists to remove.

use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::components::A;
use leptos_router::hooks::use_location;

use crate::api::{self, ApiError, Comment, Community, Post};
use crate::state::{self, Load};

// ─────────────────────────── layout ───────────────────────────

#[component]
pub fn Nav(site_name: Memo<String>) -> impl IntoView {
    let auth = state::auth();
    let location = use_location();

    let link_class = move |path: &'static str| {
        let here = location.pathname.get();
        let active = if path == "/" {
            here == "/"
        } else {
            here.starts_with(path)
        };
        if active {
            "px-2 py-1 rounded text-sm font-medium bg-slate-800 text-white"
        } else {
            "px-2 py-1 rounded text-sm font-medium text-slate-400 hover:text-white hover:bg-slate-800"
        }
    };

    view! {
        <header class="sticky top-0 z-10 border-b border-slate-800 bg-slate-900/80 backdrop-blur">
            <nav class="mx-auto flex max-w-5xl flex-wrap items-center gap-1 px-4 py-2">
                <A href="/" attr:class="mr-2 font-bold text-lg text-emerald-400 hover:text-emerald-300">
                    {move || site_name.get()}
                </A>
                <A href="/" attr:class=move || link_class("/")>"Feed"</A>
                <A href="/communities" attr:class=move || link_class("/communities")>"Communities"</A>
                <A href="/tags" attr:class=move || link_class("/tags")>"Tags"</A>
                <A href="/about" attr:class=move || link_class("/about")>"About"</A>

                <div class="ml-auto flex items-center gap-2">
                    {move || match auth.username.get() {
                        Some(name) => view! {
                            <A href="/submit" attr:class="rounded border border-slate-700 px-2 py-1 text-sm text-slate-300 hover:bg-slate-800">
                                "New post"
                            </A>
                            <span class="text-sm text-slate-400">{format!("u/{name}")}</span>
                            <button
                                class="rounded border border-slate-700 px-2 py-1 text-sm text-slate-300 hover:bg-slate-800"
                                on:click=move |_| {
                                    auth.end_session();
                                    spawn_local(async move { let _ = api::logout().await; });
                                }
                            >"Log out"</button>
                        }.into_any(),
                        // Until the stored token has been checked, show nothing
                        // rather than flashing "Log in" at a signed-in user.
                        None if !auth.checked.get() => view! {
                            <span class="text-sm text-slate-600">"…"</span>
                        }.into_any(),
                        None => view! {
                            <A href="/login" attr:class="rounded px-2 py-1 text-sm text-slate-300 hover:bg-slate-800">"Log in"</A>
                            <A href="/register" attr:class="rounded bg-emerald-600 px-2 py-1 text-sm font-medium text-white hover:bg-emerald-500">"Register"</A>
                        }.into_any(),
                    }}
                </div>
            </nav>
        </header>
    }
}

// ─────────────────────────── states ───────────────────────────

#[component]
pub fn Loading() -> impl IntoView {
    view! {
        <p class="py-8 text-center text-sm text-slate-500" role="status">"Loading…"</p>
    }
}

#[component]
pub fn ErrorNote(error: ApiError) -> impl IntoView {
    view! {
        <div class="my-4 rounded border border-red-900 bg-red-950/50 px-4 py-3 text-sm text-red-200" role="alert">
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
        <div class="my-6 rounded border border-dashed border-slate-800 px-6 py-10 text-center">
            <h3 class="text-lg font-semibold text-slate-200">{title}</h3>
            <p class="mx-auto mt-2 max-w-md text-sm text-slate-400">{hint}</p>
            {action_href.map(|href| view! {
                <A href=href attr:class="mt-4 inline-block rounded bg-emerald-600 px-4 py-2 text-sm font-medium text-white hover:bg-emerald-500">
                    {action_label.unwrap_or_else(|| "Continue".to_string())}
                </A>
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

/// Up/down voting, owned entirely by this component.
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
        <div class="flex items-center gap-1 text-sm">
            <button
                class=move || if mine.get() == 1 {
                    "rounded bg-emerald-950 px-1.5 py-0.5 font-bold text-emerald-400"
                } else {
                    "rounded px-1.5 py-0.5 text-slate-400 hover:bg-slate-800 hover:text-emerald-400"
                }
                aria-label="Upvote"
                on:click=move |_| cast(1)
            >"▲"</button>
            <span class="min-w-6 text-center font-medium text-slate-300">{move || score.get()}</span>
            <button
                class=move || if mine.get() == -1 {
                    "rounded bg-red-950 px-1.5 py-0.5 font-bold text-red-400"
                } else {
                    "rounded px-1.5 py-0.5 text-slate-400 hover:bg-slate-800 hover:text-red-400"
                }
                aria-label="Downvote"
                on:click=move |_| cast(-1)
            >"▼"</button>
            {move || error.get().map(|e| view! {
                <span class="ml-1 text-xs text-amber-400">{e}</span>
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
        <div class="mt-2 flex flex-wrap gap-2 text-xs">
            {tags.into_iter().map(|tag| {
                let href = format!("/tags/{}", tag);
                view! {
                    <A href=href attr:class="rounded bg-slate-800 px-2 py-0.5 text-slate-300 hover:bg-slate-700 hover:text-emerald-300">
                        {format!("#{tag}")}
                    </A>
                }
            }).collect_view()}
        </div>
    }
}

#[component]
pub fn PostCard(post: Post) -> impl IntoView {
    let href = format!("/post/{}", post.id);
    let community = post
        .community_name
        .clone()
        .unwrap_or_else(|| "unknown".into());
    let author = post
        .author_username
        .clone()
        .unwrap_or_else(|| "[deleted]".into());
    let when = api::relative_time(&post.created_at);
    // Prefer the rendered body over the markdown source.
    //
    // `body` is markdown, so cutting it to 220 characters put the *source* on the
    // card: "**Axum** and *PostgreSQL*", "## What works", "- a live feed". The
    // backend already returns sanitised HTML (`body_html`), and the clip is CSS
    // (`line-clamp-3`) rather than a character cut, so a preview cannot end
    // inside a tag.
    let preview = post
        .body_html
        .clone()
        .filter(|html| !html.trim().is_empty());

    view! {
        <article class="flex gap-3 border-b border-slate-800 py-4">
            <div class="shrink-0 text-center">
                <div class="rounded bg-slate-900 px-2 py-1 text-sm font-semibold text-slate-300">
                    {post.score}
                </div>
                <div class="mt-1 text-[11px] text-slate-500">"points"</div>
            </div>
            <div class="min-w-0 flex-1">
                <div class="flex flex-wrap items-center gap-2 text-xs text-slate-500">
                    <A href=format!("/c/{community}") attr:class="font-medium text-emerald-400 hover:text-emerald-300">
                        {format!("/c/{community}")}
                    </A>
                    <span>"·"</span>
                    <span>{format!("u/{author}")}</span>
                    <span>"·"</span>
                    <span>{when}</span>
                    {post.sticky.then(|| view! {
                        <span class="rounded bg-amber-900/60 px-1.5 py-0.5 text-amber-200">"pinned"</span>
                    })}
                    {post.nsfw.then(|| view! {
                        <span class="rounded bg-red-900/60 px-1.5 py-0.5 text-red-200">"NSFW"</span>
                    })}
                    {post.from_bot.then(|| view! {
                        <span class="rounded bg-slate-700 px-1.5 py-0.5 text-slate-300">"bot"</span>
                    })}
                </div>
                <h2 class="mt-1 text-lg font-medium leading-snug text-slate-100">
                    <A href=href.clone() attr:class="hover:text-emerald-300">{post.title.clone()}</A>
                </h2>
                {post.url.clone().map(|url| view! {
                    <a class="mt-1 block truncate text-xs text-sky-400 hover:underline" href=url.clone() target="_blank" rel="noopener noreferrer">
                        {url.clone()}
                    </a>
                })}
                {preview.map(|html| view! {
                    <div class="prose mt-1 line-clamp-3 overflow-hidden text-sm text-slate-400" inner_html=html></div>
                })}
                {(!post.tags.is_empty()).then(|| view! { <TagStrip tags=post.tags.clone() /> })}
                <div class="mt-2 text-xs text-slate-500">
                    <A href=href attr:class="hover:text-slate-300">
                        {format!("{} comments", post.reply_count)}
                    </A>
                </div>
            </div>
        </article>
    }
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
        <div class="border-b border-slate-800 py-3">
            <div class="flex items-baseline justify-between gap-2">
                <A href=format!("/c/{name}") attr:class="font-medium text-emerald-400 hover:text-emerald-300">
                    {format!("/c/{name}")}
                </A>
                <span class="text-xs text-slate-500">
                    {format!("{} posts · {} subscribers", community.post_count, community.subscriptions_count)}
                </span>
            </div>
            <p class="mt-1 text-sm text-slate-300">{community.title.clone()}</p>
            {description.map(|d| view! { <p class="mt-1 text-xs text-slate-500">{d}</p> })}
        </div>
    }
}

/// The comment thread, ordered depth-first **client-side**.
///
/// The list endpoint returns comments by creation time, and the tree lives in
/// `parent_id`/`depth`. Walking it here puts a reply under its parent instead of
/// wherever its timestamp falls; `depth` — the backend's own answer for how deep
/// the comment sits — is what decides the indent, so the tree and the indentation
/// cannot disagree.
#[component]
pub fn CommentThread(
    comments: Vec<Comment>,
    on_reply: Callback<(i64, String)>,
    can_reply: Signal<bool>,
) -> impl IntoView {
    let rows = threaded(comments);

    view! {
        <div class="mt-4 space-y-3">
            {rows.into_iter().map(|(comment, depth)| {
                let id = comment.id;
                let reply_open = RwSignal::new(false);
                let comment_collapsed = RwSignal::new(comment.collapsed);
                // The STORED fact, kept beside this viewer's view of it: a moderator's
                // change is about what later readers may collapse, not about what this
                // reader sees now, and the two must not be conflated into one signal.
                let collapsible = RwSignal::new(comment.collapsible);
                let comment_id = comment.id;
                let can_moderate = comment.can_moderate;
                let expanded = RwSignal::new(false);
                let draft = RwSignal::new(String::new());
                let score = comment.score;
                let deleted = comment.deleted;
                let body = comment.body.clone();
                view! {
                    <div class="border-l-2 border-slate-800 pl-3" style=format!("margin-left: {}rem", depth as f32 * 0.75)>
                        <div class="flex flex-wrap items-center gap-2 text-xs text-slate-500">
                            <span class="font-medium text-slate-300">{format!("u/{}", comment.username)}</span>
                            <span>{api::relative_time(&comment.created_at)}</span>
                            {comment.distinguished.then(|| view! {
                                <span class="rounded bg-emerald-900/60 px-1.5 py-0.5 text-emerald-200">"mod"</span>
                            })}
                            {(comment.child_count > 0).then(|| view! {
                                <span>{format!("{} replies", comment.child_count)}</span>
                            })}
                            // Offered only where the endpoint would accept it: the flag is
                            // the server's own moderator check, so the control and the rule
                            // cannot drift apart.
                            {(can_moderate).then(|| view! {
                                <button
                                    class="rounded border border-slate-700 px-2 py-0.5 text-slate-300 hover:border-slate-500 hover:text-white"
                                    on:click=move |_| {
                                        let next = !collapsible.get();
                                        spawn_local(async move {
                                            if api::set_comment_collapsible(comment_id, next)
                                                .await
                                                .is_ok()
                                            {
                                                collapsible.set(next);
                                            }
                                        });
                                    }
                                >
                                    {move || if collapsible.get() {
                                        "make non-collapsible"
                                    } else {
                                        "make collapsible"
                                    }}
                                </button>
                            })}
                        </div>
                        // pyfedi renders a collapsed reply as the same block with
                        // its body out of the way and a way to open it
                        // (`_post_reply_teaser.html`, the `collapsed` class). The
                        // state is local: opening one reply is the reader's
                        // business, not a request.
                        {move || {
                            let opened = expanded.get();
                            if comment_collapsed.get() && !opened {
                                view! {
                                    <div class="mt-1 flex flex-wrap items-center gap-2 text-xs text-slate-500">
                                        <button
                                            class="rounded border border-slate-700 px-2 py-0.5 text-slate-300 hover:border-slate-500 hover:text-white"
                                            on:click=move |_| expanded.set(true)
                                        >
                                            {format!("show (score {})", score)}
                                        </button>
                                        <span>"collapsed"</span>
                                    </div>
                                }.into_any()
                            } else {
                                view! {
                                    <div class="mt-1 whitespace-pre-wrap text-sm text-slate-200">
                                        {if deleted { "[deleted]".to_string() } else { body.clone() }}
                                    </div>
                                    {(comment_collapsed.get() && opened).then(|| view! {
                                        <button
                                            class="mt-1 text-xs text-slate-500 hover:text-slate-300"
                                            on:click=move |_| expanded.set(false)
                                        >"collapse"</button>
                                    })}
                                }.into_any()
                            }
                        }}
                        <div class="mt-1 flex items-center gap-3">
                            <VoteButtons kind=VoteKind::Comment id=id initial_score=Signal::derive(move || score) />
                            {move || can_reply.get().then(|| view! {
                                <button
                                    class="text-xs text-slate-400 hover:text-emerald-400"
                                    on:click=move |_| reply_open.update(|o| *o = !*o)
                                >"Reply"</button>
                            })}
                        </div>
                        {move || reply_open.get().then(|| view! {
                            <form
                                class="mt-2"
                                on:submit=move |ev| {
                                    ev.prevent_default();
                                    let value = draft.get_untracked();
                                    if value.trim().is_empty() {
                                        return;
                                    }
                                    on_reply.run((id, value));
                                    draft.set(String::new());
                                    reply_open.set(false);
                                }
                            >
                                <textarea
                                    class="w-full rounded border border-slate-700 bg-slate-900 p-2 text-sm text-slate-100"
                                    rows="2"
                                    placeholder="Reply…"
                                    prop:value=move || draft.get()
                                    on:input=move |ev| draft.set(event_target_value(&ev))
                                ></textarea>
                                <button
                                    type="submit"
                                    class="mt-1 rounded bg-emerald-600 px-3 py-1 text-xs font-medium text-white hover:bg-emerald-500"
                                >"Post reply"</button>
                            </form>
                        })}
                    </div>
                }
            }).collect_view()}
        </div>
    }
}

/// Depth-first `(comment, depth)` rows from a flat list, ordered by creation
/// time among siblings.
fn threaded(comments: Vec<Comment>) -> Vec<(Comment, usize)> {
    use std::collections::HashMap;

    let mut children: HashMap<Option<i64>, Vec<Comment>> = HashMap::new();
    for comment in comments {
        children.entry(comment.parent_id).or_default().push(comment);
    }
    for siblings in children.values_mut() {
        siblings.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    }

    fn walk(
        parent: Option<i64>,
        depth: usize,
        children: &mut std::collections::HashMap<Option<i64>, Vec<Comment>>,
        out: &mut Vec<(Comment, usize)>,
    ) {
        if let Some(mut kids) = children.remove(&parent) {
            for kid in kids.drain(..) {
                let id = kid.id;
                out.push((kid, depth));
                walk(Some(id), depth + 1, children, out);
            }
        }
    }

    let mut out = Vec::new();
    walk(None, 0, &mut children, &mut out);
    out
}
