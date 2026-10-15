//! The pages.
//!
//! Each one follows the same shape: a `state::loader` for every resource, the
//! three-state render (loading / error / data), and — for anything that writes —
//! a bumped version signal that the loaders read, so a new post or comment shows
//! up because the data was re-fetched rather than because the UI guessed.

use leptos::prelude::*;
use leptos_router::components::A;
use leptos_router::hooks::{use_navigate, use_params_map, use_query_map};
use leptos_router::NavigateOptions;

use crate::api::{self, PostList};
use crate::components::{
    render_load, CommentThread, CommunityCard, EmptyState, PostCard, TagStrip, VoteButtons,
    VoteKind,
};
use crate::state;
use crate::Site;

fn empty_post_list() -> PostList {
    PostList {
        posts: Vec::new(),
        total: 0,
        page: 1,
        per_page: 0,
    }
}

// ─────────────────────────── home ───────────────────────────

#[component]
pub fn Home() -> impl IntoView {
    let auth = state::auth();
    let site = use_context::<Site>();
    let sort = RwSignal::new("hot".to_string());
    let counts = state::loader(|| (), |_| async { api::instance_counts().await });
    let posts = state::loader(
        move || sort.get(),
        move |s| async move { api::fetch_posts(&s, None, 1).await },
    );
    let communities = state::loader(|| (), |_| async { api::communities("popular", 1).await });

    view! {
        <section class="border-b border-slate-800 pb-6">
            <h1 class="text-2xl font-semibold text-slate-100">
                {move || site.map(|s| s.name.get()).unwrap_or_else(|| "PieFed-RS".to_string())}
            </h1>
            <p class="mt-1 text-sm text-slate-400">
                {move || site
                    .and_then(|s| s.load.get())
                    .and_then(|l| l.ok())
                    .map(|s| s.site.description)
                    .filter(|d| !d.trim().is_empty())
                    .unwrap_or_else(|| "A federated community platform, in Rust.".to_string())}
            </p>
            <div class="mt-3 flex flex-wrap gap-4 text-xs text-slate-500">
                {move || counts.get().and_then(|c| c.ok()).map(|c| view! {
                    <>
                        <span>{format!("{} posts", c.posts)}</span>
                        <span>{format!("{} comments", c.comments)}</span>
                        <span>{format!("{} communities", c.communities)}</span>
                        <span>{format!("{} users", c.users)}</span>
                    </>
                })}
            </div>
        </section>

        <div class="grid gap-8 md:grid-cols-[1fr_16rem]">
            <section>
                <div class="flex items-center gap-2 border-b border-slate-800 py-3">
                    {["hot", "new", "top", "old"].into_iter().map(|s| {
                        let label = match s { "hot" => "Hot", "new" => "New", "top" => "Top", _ => "Old" };
                        view! {
                            <button
                                class=move || if sort.get() == s {
                                    "rounded bg-slate-800 px-2.5 py-1 text-sm font-medium text-white"
                                } else {
                                    "rounded px-2.5 py-1 text-sm text-slate-400 hover:bg-slate-800 hover:text-slate-200"
                                }
                                on:click=move |_| sort.set(s.to_string())
                            >{label}</button>
                        }
                    }).collect_view()}
                </div>

                {render_load(posts, move |list| {
                    if list.posts.is_empty() {
                        view! {
                            {move || {
                                let (hint, href, label) = if auth.is_logged_in() {
                                    (
                                        "This instance is brand new. Create a community, then write the first post in it.",
                                        "/communities",
                                        "Create a community",
                                    )
                                } else {
                                    (
                                        "This instance is brand new. Register to create the first community.",
                                        "/register",
                                        "Register",
                                    )
                                };
                                view! {
                                    <EmptyState
                                        title="No posts yet".to_string()
                                        hint=hint.to_string()
                                        action_href=href.to_string()
                                        action_label=label.to_string()
                                    />
                                }
                            }}
                        }.into_any()
                    } else {
                        view! {
                            <div>{list.posts.into_iter().map(|post| view! { <PostCard post=post /> }).collect_view()}</div>
                        }.into_any()
                    }
                })}
            </section>

            <aside class="md:pt-3">
                <h2 class="text-sm font-semibold uppercase tracking-wide text-slate-500">"Communities"</h2>
                {render_load(communities, |list| {
                    if list.communities.is_empty() {
                        view! {
                            <p class="mt-2 text-xs text-slate-500">"None yet."</p>
                        }.into_any()
                    } else {
                        view! {
                            <div>
                                {list.communities.into_iter().take(8).map(|c| {
                                    let name = c.name.clone();
                                    let title = c.title.clone();
                                    let count = c.post_count;
                                    view! {
                                        <div class="border-b border-slate-800 py-2">
                                            <A href=format!("/c/{name}") attr:class="text-sm font-medium text-emerald-400 hover:text-emerald-300">
                                                {format!("/c/{name}")}
                                            </A>
                                            <div class="text-xs text-slate-500">{title}</div>
                                            <div class="text-[11px] text-slate-600">{format!("{count} posts")}</div>
                                        </div>
                                    }
                                }).collect_view()}
                                <A href="/communities" attr:class="mt-2 inline-block text-xs text-slate-400 hover:text-slate-200">
                                    "Browse all →"
                                </A>
                            </div>
                        }.into_any()
                    }
                })}
            </aside>
        </div>
    }
}

// ─────────────────────────── communities ───────────────────────────

#[component]
pub fn Communities() -> impl IntoView {
    let auth = state::auth();
    let version = RwSignal::new(0u32);
    let sort = RwSignal::new("new".to_string());
    let list = state::loader(
        move || (sort.get(), version.get()),
        move |(s, _)| async move { api::communities(&s, 1).await },
    );

    let name = RwSignal::new(String::new());
    let title = RwSignal::new(String::new());
    let description = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let show_form = RwSignal::new(false);

    let create = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if busy.get_untracked() {
            return;
        }
        let (n, t, d) = (
            name.get_untracked(),
            title.get_untracked(),
            description.get_untracked(),
        );
        if n.trim().is_empty() || t.trim().is_empty() {
            error.set(Some("A community needs a name and a title.".into()));
            return;
        }
        busy.set(true);
        error.set(None);
        leptos::task::spawn_local(async move {
            match api::create_community(n.trim(), t.trim(), d.trim()).await {
                Ok(created) => {
                    name.set(String::new());
                    title.set(String::new());
                    description.set(String::new());
                    show_form.set(false);
                    version.update(|v| *v += 1);
                    let _ = created;
                }
                Err(e) => error.set(Some(e.message)),
            }
            busy.set(false);
        });
    };

    view! {
        <div class="flex items-baseline justify-between border-b border-slate-800 py-4">
            <h1 class="text-xl font-semibold text-slate-100">"Communities"</h1>
            <div class="flex items-center gap-2">
                {["new", "popular", "alphabetical"].into_iter().map(|s| {
                    let label = match s { "popular" => "Popular", "alphabetical" => "A–Z", _ => "New" };
                    view! {
                        <button
                            class=move || if sort.get() == s {
                                "rounded bg-slate-800 px-2.5 py-1 text-xs font-medium text-white"
                            } else {
                                "rounded px-2.5 py-1 text-xs text-slate-400 hover:bg-slate-800"
                            }
                            on:click=move |_| sort.set(s.to_string())
                        >{label}</button>
                    }
                }).collect_view()}
            </div>
        </div>

        {move || auth.is_logged_in().then(|| view! {
            <div class="py-3">
                <button
                    class="rounded border border-slate-700 px-3 py-1.5 text-sm text-slate-200 hover:bg-slate-800"
                    on:click=move |_| show_form.update(|s| *s = !*s)
                >"Create a community"</button>
                {move || show_form.get().then(|| view! {
                    <form class="mt-3 space-y-2 rounded border border-slate-800 p-4" on:submit=create>
                        <div class="grid gap-2 sm:grid-cols-2">
                            <label class="block">
                                <span class="text-xs text-slate-400">"Name (URL: /c/…)"</span>
                                <input
                                    class="mt-1 w-full rounded border border-slate-700 bg-slate-900 px-2 py-1.5 text-sm text-slate-100"
                                    placeholder="general"
                                    prop:value=move || name.get()
                                    on:input=move |ev| name.set(event_target_value(&ev))
                                />
                            </label>
                            <label class="block">
                                <span class="text-xs text-slate-400">"Title"</span>
                                <input
                                    class="mt-1 w-full rounded border border-slate-700 bg-slate-900 px-2 py-1.5 text-sm text-slate-100"
                                    placeholder="General discussion"
                                    prop:value=move || title.get()
                                    on:input=move |ev| title.set(event_target_value(&ev))
                                />
                            </label>
                        </div>
                        <label class="block">
                            <span class="text-xs text-slate-400">"Description"</span>
                            <textarea
                                class="mt-1 w-full rounded border border-slate-700 bg-slate-900 px-2 py-1.5 text-sm text-slate-100"
                                rows="2"
                                prop:value=move || description.get()
                                on:input=move |ev| description.set(event_target_value(&ev))
                            ></textarea>
                        </label>
                        {move || error.get().map(|e| view! {
                            <p class="text-sm text-red-300" role="alert">{e}</p>
                        })}
                        <button
                            type="submit"
                            class="rounded bg-emerald-600 px-4 py-1.5 text-sm font-medium text-white hover:bg-emerald-500 disabled:opacity-50"
                            disabled=move || busy.get()
                        >{move || if busy.get() { "Creating…" } else { "Create" }}</button>
                    </form>
                })}
            </div>
        })}

        {render_load(list, |l| {
            if l.communities.is_empty() {
                view! {
                    <EmptyState
                        title="No communities yet".to_string()
                        hint="A federated instance starts empty: the first community is created by a person, not by a migration.".to_string()
                        action_href="/".to_string()
                        action_label="Back to the feed".to_string()
                    />
                }.into_any()
            } else {
                view! { <div>{l.communities.into_iter().map(|community| view! { <CommunityCard community=community /> }).collect_view()}</div> }.into_any()
            }
        })}
    }
}

// ─────────────────────────── one community ───────────────────────────

#[component]
pub fn CommunityPage() -> impl IntoView {
    let auth = state::auth();
    let params = use_params_map();
    let name = move || params.read().get("name").unwrap_or_default();

    let version = RwSignal::new(0u32);
    let sort = RwSignal::new("hot".to_string());
    let community = state::loader(
        move || (name(), version.get()),
        move |(n, _)| async move { api::community_by_name(&n).await },
    );
    let id = RwSignal::new(None::<i64>);
    Effect::new(move |_| {
        id.set(community.get().and_then(|r| r.ok()).map(|c| c.id));
    });
    let posts = state::loader(
        move || (id.get(), sort.get(), version.get()),
        move |(id, s, _)| async move {
            match id {
                Some(id) => api::fetch_posts(&s, Some(id), 1).await,
                // Do not list the whole instance while the community is still
                // loading: the flash of unrelated posts reads as "this
                // community is full of other people's posts".
                None => Ok(empty_post_list()),
            }
        },
    );

    view! {
        {render_load(community.clone(), move |c| {
            let cid = c.id;
            let is_member = c.is_member.unwrap_or(false);
            view! {
                <section class="border-b border-slate-800 pb-4">
                    <div class="flex flex-wrap items-baseline justify-between gap-2">
                        <h1 class="text-2xl font-semibold text-slate-100">{c.title.clone()}</h1>
                        <div class="flex items-center gap-2">
                            <span class="text-xs text-slate-500">
                                {format!("/c/{} · {} subscribers · {} posts", c.name, c.subscriptions_count, c.post_count)}
                            </span>
                            {auth.is_logged_in().then(|| view! {
                                <button
                                    class="rounded border border-slate-700 px-3 py-1 text-xs text-slate-200 hover:bg-slate-800"
                                    on:click=move |_| {
                                        let join = !is_member;
                                        leptos::task::spawn_local(async move {
                                            let _ = if join { api::join_community(cid).await } else { api::leave_community(cid).await };
                                            version.update(|v| *v += 1);
                                        });
                                    }
                                >{if is_member { "Leave" } else { "Join" }}</button>
                            })}
                        </div>
                    </div>
                    {c.description.clone().filter(|d| !d.trim().is_empty()).map(|d| view! {
                        <p class="mt-2 text-sm text-slate-300">{d}</p>
                    })}
                    {c.content_warning.clone().filter(|w| !w.trim().is_empty()).map(|w| view! {
                        <p class="mt-2 rounded bg-amber-950/50 px-3 py-2 text-sm text-amber-200">{w}</p>
                    })}
                    {(!c.posting_warnings.is_empty()).then(|| view! {
                        <ul class="mt-2 space-y-1">
                            {c.posting_warnings.clone().into_iter().map(|w| view! {
                                <li class="rounded border border-amber-900 bg-amber-950/40 px-3 py-2 text-xs text-amber-200">{w}</li>
                            }).collect_view()}
                        </ul>
                    })}
                    {c.rules.clone().filter(|r| !r.trim().is_empty()).map(|r| view! {
                        <details class="mt-2 text-sm text-slate-400">
                            <summary class="cursor-pointer text-xs text-slate-500">"Community rules"</summary>
                            <div class="mt-1 whitespace-pre-wrap">{r}</div>
                        </details>
                    })}
                </section>

                <div class="flex items-center gap-2 border-b border-slate-800 py-3">
                    {["hot", "new", "top", "old"].into_iter().map(|s| {
                        let label = match s { "hot" => "Hot", "new" => "New", "top" => "Top", _ => "Old" };
                        view! {
                            <button
                                class=move || if sort.get() == s {
                                    "rounded bg-slate-800 px-2.5 py-1 text-sm font-medium text-white"
                                } else {
                                    "rounded px-2.5 py-1 text-sm text-slate-400 hover:bg-slate-800 hover:text-slate-200"
                                }
                                on:click=move |_| sort.set(s.to_string())
                            >{label}</button>
                        }
                    }).collect_view()}
                    {move || auth.is_logged_in().then(|| view! {
                        <A
                            href=format!("/submit?community={}", name())
                            attr:class="ml-auto rounded bg-emerald-600 px-3 py-1.5 text-sm font-medium text-white hover:bg-emerald-500"
                        >"New post"</A>
                    })}
                </div>
            }.into_any()
        })}

        {render_load(posts, move |list| {
            if list.posts.is_empty() {
                view! {
                    {move || view! {
                        <EmptyState
                            title="Nothing posted here yet".to_string()
                            hint="This community has no posts. Be the first — the first post is what makes a community feel alive.".to_string()
                            action_href=format!("/submit?community={}", name())
                            action_label="Write a post".to_string()
                        />
                    }}
                }.into_any()
            } else {
                view! { <div>{list.posts.into_iter().map(|post| view! { <PostCard post=post /> }).collect_view()}</div> }.into_any()
            }
        })}
    }
}

// ─────────────────────────── one post ───────────────────────────

#[component]
pub fn PostPage() -> impl IntoView {
    let auth = state::auth();
    let params = use_params_map();
    let id = move || params.read().get("id").and_then(|v| v.parse::<i64>().ok());
    let version = RwSignal::new(0u32);

    let post = state::loader(
        move || (id(), version.get()),
        move |(id, _)| async move {
            match id {
                Some(id) => api::fetch_post(id).await,
                None => Err(api::ApiError {
                    status: None,
                    message: "No post id in the URL.".into(),
                }),
            }
        },
    );
    let comments = state::loader(
        move || (id(), version.get()),
        move |(id, _)| async move {
            match id {
                Some(id) => api::comments(id, "new").await,
                None => Err(api::ApiError {
                    status: None,
                    message: "No post id in the URL.".into(),
                }),
            }
        },
    );

    let draft = RwSignal::new(String::new());
    let comment_error = RwSignal::new(None::<String>);

    let submit_comment =
        Callback::new(move |(post_id, parent, body): (i64, Option<i64>, String)| {
            leptos::task::spawn_local(async move {
                match api::create_comment(post_id, &body, parent).await {
                    Ok(_) => {
                        comment_error.set(None);
                        version.update(|v| *v += 1);
                    }
                    Err(e) => comment_error.set(Some(e.message)),
                }
            });
        });

    view! {
        {render_load(post, move |p| {
            let pid = p.id;
            let title = p.title.clone();
            let community = p.community_name.clone().unwrap_or_else(|| "unknown".into());
            let author = p.author_username.clone().unwrap_or_else(|| "[deleted]".into());
            view! {
                <article class="border-b border-slate-800 pb-5">
                    <div class="flex flex-wrap items-center gap-2 text-xs text-slate-500">
                        <A href=format!("/c/{community}") attr:class="font-medium text-emerald-400 hover:text-emerald-300">
                            {format!("/c/{community}")}
                        </A>
                        <span>{format!("u/{author}")}</span>
                        <span>{api::relative_time(&p.created_at)}</span>
                        {p.edited_at.clone().map(|_| view! { <span>"(edited)"</span> })}
                        {p.nsfw.then(|| view! {
                            <span class="rounded bg-red-900/60 px-1.5 py-0.5 text-red-200">"NSFW"</span>
                        })}
                    </div>
                    <h1 class="mt-1 text-2xl font-semibold leading-snug text-slate-100">{title}</h1>
                    {(!p.tags.is_empty()).then(|| view! { <TagStrip tags=p.tags.clone() /> })}

                    <div class="mt-3 flex items-center gap-4">
                        <VoteButtons
                            kind=VoteKind::Post
                            id=pid
                            initial_score=Signal::derive({
                                let score = p.score;
                                move || score
                            })
                        />
                        <span class="text-xs text-slate-500">
                            {format!("{} comments", p.reply_count)}
                        </span>
                        {p.url.clone().map(|url| view! {
                            <a class="truncate text-xs text-sky-400 hover:underline" href=url target="_blank" rel="noopener noreferrer">
                                "Open link ↗"
                            </a>
                        })}
                    </div>

                    {p.body_html.clone().filter(|h| !h.trim().is_empty()).map(|html| view! {
                        // `body_html` is ammonia-sanitised by the backend
                        // (`markdown.rs` — "Never returns untrusted markup"), so
                        // rendering it as HTML is the port's own intended path
                        // rather than a second markdown renderer in the client.
                        <div class="prose mt-4 max-w-none text-sm text-slate-200" inner_html=html></div>
                    })}
                </article>
            }
        })}

        <section>
            <h2 class="mt-4 text-sm font-semibold uppercase tracking-wide text-slate-500">
                "Comments"
            </h2>

            {move || auth.is_logged_in().then(|| view! {
                <form
                    class="mt-3"
                    on:submit=move |ev| {
                        ev.prevent_default();
                        let body = draft.get_untracked();
                        if body.trim().is_empty() { return; }
                        let Some(pid) = id() else { return; };
                        submit_comment.run((pid, None, body));
                        draft.set(String::new());
                    }
                >
                    <textarea
                        class="w-full rounded border border-slate-700 bg-slate-900 p-2 text-sm text-slate-100"
                        rows="3"
                        placeholder="Add a comment…"
                        prop:value=move || draft.get()
                        on:input=move |ev| draft.set(event_target_value(&ev))
                    ></textarea>
                    <button
                        type="submit"
                        class="mt-2 rounded bg-emerald-600 px-4 py-1.5 text-sm font-medium text-white hover:bg-emerald-500"
                    >"Comment"</button>
                </form>
            })}

            {move || comment_error.get().map(|e| view! {
                <p class="mt-2 text-sm text-red-300" role="alert">{e}</p>
            })}

            {render_load(comments, move |list| {
                if list.comments.is_empty() {
                    view! {
                        <p class="py-6 text-sm text-slate-500">"No comments yet."</p>
                    }.into_any()
                } else {
                    let can_reply = Signal::derive(move || auth.is_logged_in());
                    let on_reply = Callback::new(move |(parent, body): (i64, String)| {
                        if let Some(pid) = id() {
                            submit_comment.run((pid, Some(parent), body));
                        }
                    });
                    let list = list.comments;
                    view! {
                        <CommentThread comments=list on_reply=on_reply can_reply=can_reply />
                    }.into_any()
                }
            })}
        </section>
    }
}

// ─────────────────────────── submit ───────────────────────────

#[component]
pub fn Submit() -> impl IntoView {
    let auth = state::auth();
    let query = use_query_map();
    let navigate = use_navigate();
    let communities = state::loader(
        || (),
        |_| async { api::communities("alphabetical", 1).await },
    );

    // A community the first page of the list does not contain is still reachable:
    // typing filters on the server. Without this the select silently offered the
    // first 50 communities and a user past that could not compose at all.
    let search = RwSignal::new(String::new());
    let found = state::loader(
        move || search.get(),
        move |q| async move {
            if q.trim().is_empty() {
                Ok(api::CommunityList {
                    communities: Vec::new(),
                    total: 0,
                })
            } else {
                api::search_communities(&q).await
            }
        },
    );

    let selected = RwSignal::new(query.read().get("community").unwrap_or_default());

    // One source of options for the select, the warnings lookup and the submit
    // handler. Three readers of "which communities are on offer" would be three
    // answers the moment one of them stopped agreeing.
    let options = move || -> Vec<api::Community> {
        if !search.get().trim().is_empty() {
            return found
                .get()
                .and_then(|l| l.ok())
                .map(|l| l.communities)
                .unwrap_or_default();
        }
        communities
            .get()
            .and_then(|l| l.ok())
            .map(|l| l.communities)
            .unwrap_or_default()
    };
    // Seed the selection from the loaded list's first entry, so the select is
    // never empty when the instance has at least one community.
    Effect::new(move |_| {
        if selected.get_untracked().is_empty() {
            if let Some(Ok(list)) = communities.get() {
                if let Some(first) = list.communities.first() {
                    selected.set(first.name.clone());
                }
            }
        }
    });

    let title = RwSignal::new(String::new());
    let body = RwSignal::new(String::new());
    let url = RwSignal::new(String::new());
    let nsfw = RwSignal::new(false);
    let tags = RwSignal::new(String::new());
    // What the box was last filled with by the community's default hashtag. A
    // selection change replaces the box only while it still holds what the last
    // selection put there — an author who typed their own tags keeps them.
    // Upstream does the same thing (`form.tags.data = community.default_hashtag`).
    let prefilled = RwSignal::new(String::new());
    Effect::new(move |_| {
        let want = selected.get();
        let default = options()
            .into_iter()
            .find(|c| c.name == want)
            .map(|c| c.default_hashtag)
            .unwrap_or_default();
        if tags.get_untracked().trim() == prefilled.get_untracked().trim() {
            tags.set(default.clone());
            prefilled.set(default);
        }
    });
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);

    let warnings = move || {
        let want = selected.get();
        options()
            .into_iter()
            .find(|c| c.name == want)
            .map(|c| c.posting_warnings)
            .unwrap_or_default()
    };

    let submit = Callback::new(move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if busy.get_untracked() {
            return;
        }
        let want = selected.get_untracked();
        let Some(community) = options().into_iter().find(|c| c.name == want) else {
            error.set(Some("Pick a community.".into()));
            return;
        };
        let (t, b, u) = (
            title.get_untracked(),
            body.get_untracked(),
            url.get_untracked(),
        );
        if t.trim().is_empty() {
            error.set(Some("A post needs a title.".into()));
            return;
        }
        if b.trim().is_empty() && u.trim().is_empty() {
            error.set(Some("A post needs either text or a link.".into()));
            return;
        }
        busy.set(true);
        error.set(None);
        let navigate = navigate.clone();
        leptos::task::spawn_local(async move {
            let tags = tags.get_untracked();
            match api::create_post(community.id, t.trim(), &b, &u, nsfw.get_untracked(), &tags)
                .await
            {
                Ok(created) => {
                    navigate(&format!("/post/{}", created.id), NavigateOptions::default())
                }
                Err(e) => error.set(Some(e.message)),
            }
            busy.set(false);
        });
    });

    view! {
        <h1 class="border-b border-slate-800 py-4 text-xl font-semibold text-slate-100">"New post"</h1>

        // `move ||`: without it this is evaluated once, while the session is
        // still resolving, and the notice stays for a signed-in user.
        {move || (!auth.is_logged_in()).then(|| view! {
            <div class="my-4 rounded border border-slate-800 bg-slate-900/50 px-4 py-3 text-sm text-slate-300">
                "You need an account to post. "
                <A href="/login" attr:class="text-emerald-400 hover:underline">"Log in"</A>
                " or "
                <A href="/register" attr:class="text-emerald-400 hover:underline">"register"</A>
                "."
            </div>
        })}

        {move || render_load(communities, move |list| {
            if list.communities.is_empty() {
                view! {
                    <EmptyState
                        title="No community to post in".to_string()
                        hint="Posts live in communities, and this instance has none yet. Create one first.".to_string()
                        action_href="/communities".to_string()
                        action_label="Create a community".to_string()
                    />
                }.into_any()
            } else {
                view! {
                    <form class="mt-4 space-y-3" on:submit=move |ev| submit.run(ev)>
                        <label class="block">
                            <span class="text-xs text-slate-400">"Find a community (optional)"</span>
                            <input
                                class="mt-1 w-full rounded border border-slate-700 bg-slate-900 px-2 py-1.5 text-sm text-slate-100"
                                placeholder="type part of a name…"
                                prop:value=move || search.get()
                                on:input=move |ev| search.set(event_target_value(&ev))
                            />
                        </label>
                        <label class="block">
                            <span class="text-xs text-slate-400">"Community"</span>
                            <select
                                class="mt-1 w-full rounded border border-slate-700 bg-slate-900 px-2 py-1.5 text-sm text-slate-100"
                                prop:value=move || selected.get()
                                on:change=move |ev| selected.set(event_target_value(&ev))
                            >
                                {move || options().into_iter().map(|c| view! {
                                    <option value=c.name.clone()>{format!("/c/{} — {}", c.name, c.title)}</option>
                                }).collect_view()}
                            </select>
                            {move || {
                                let q = search.get();
                                let empty = options().is_empty();
                                (empty && !q.trim().is_empty() && found.get().is_some()).then(|| view! {
                                    <span class="mt-1 block text-[11px] text-amber-300">
                                        {format!("No community matches \"{q}\".")}
                                    </span>
                                })
                            }}
                        </label>

                        {move || (!warnings().is_empty()).then(|| view! {
                            <ul class="space-y-1">
                                {warnings().into_iter().map(|w| view! {
                                    <li class="rounded border border-amber-900 bg-amber-950/40 px-3 py-2 text-xs text-amber-200">{w}</li>
                                }).collect_view()}
                            </ul>
                        })}

                        <label class="block">
                            <span class="text-xs text-slate-400">"Title"</span>
                            <input
                                class="mt-1 w-full rounded border border-slate-700 bg-slate-900 px-2 py-1.5 text-sm text-slate-100"
                                prop:value=move || title.get()
                                on:input=move |ev| title.set(event_target_value(&ev))
                            />
                        </label>
                        <label class="block">
                            <span class="text-xs text-slate-400">"Text (markdown)"</span>
                            <textarea
                                class="mt-1 w-full rounded border border-slate-700 bg-slate-900 px-2 py-1.5 text-sm text-slate-100"
                                rows="6"
                                prop:value=move || body.get()
                                on:input=move |ev| body.set(event_target_value(&ev))
                            ></textarea>
                        </label>
                        <label class="block">
                            <span class="text-xs text-slate-400">"Link (instead of, or as well as, text)"</span>
                            <input
                                class="mt-1 w-full rounded border border-slate-700 bg-slate-900 px-2 py-1.5 text-sm text-slate-100"
                                placeholder="https://…"
                                prop:value=move || url.get()
                                on:input=move |ev| url.set(event_target_value(&ev))
                            />
                        </label>
                        <label class="block">
                            <span class="text-xs text-slate-400">"Tags"</span>
                            <input
                                class="mt-1 w-full rounded border border-slate-700 bg-slate-900 px-2 py-1.5 text-sm text-slate-100"
                                placeholder="space separated, # optional"
                                prop:value=move || tags.get()
                                on:input=move |ev| tags.set(event_target_value(&ev))
                            />
                            <span class="mt-1 block text-[11px] text-slate-500">
                                "Pre-filled with this community's default hashtag; replace it with your own."
                            </span>
                        </label>
                        <label class="flex items-center gap-2 text-sm text-slate-300">
                            <input
                                type="checkbox"
                                prop:checked=move || nsfw.get()
                                on:change=move |ev| nsfw.set(event_target_checked(&ev))
                            />
                            "Not safe for work"
                        </label>

                        {move || error.get().map(|e| view! {
                            <p class="text-sm text-red-300" role="alert">{e}</p>
                        })}

                        <button
                            type="submit"
                            class="rounded bg-emerald-600 px-4 py-2 text-sm font-medium text-white hover:bg-emerald-500 disabled:opacity-50"
                            disabled=move || busy.get()
                        >{move || if busy.get() { "Posting…" } else { "Post" }}</button>
                    </form>
                }.into_any()
            }
        })}
    }
}

// ─────────────────────────── auth ───────────────────────────

#[component]
pub fn Login() -> impl IntoView {
    let auth = state::auth();
    let navigate = use_navigate();
    let username = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);

    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        error.set(None);
        let (u, p) = (username.get_untracked(), password.get_untracked());
        let navigate = navigate.clone();
        leptos::task::spawn_local(async move {
            match api::login(&u, &p).await {
                Ok(session) => {
                    auth.start_session(&session);
                    navigate("/", NavigateOptions::default());
                }
                Err(e) => error.set(Some(e.message)),
            }
            busy.set(false);
        });
    };

    view! {
        <h1 class="py-4 text-xl font-semibold text-slate-100">"Log in"</h1>
        <form class="max-w-sm space-y-3" on:submit=submit>
            <label class="block">
                <span class="text-xs text-slate-400">"Username"</span>
                <input
                    class="mt-1 w-full rounded border border-slate-700 bg-slate-900 px-2 py-1.5 text-sm text-slate-100"
                    autocomplete="username"
                    prop:value=move || username.get()
                    on:input=move |ev| username.set(event_target_value(&ev))
                />
            </label>
            <label class="block">
                <span class="text-xs text-slate-400">"Password"</span>
                <input
                    type="password"
                    class="mt-1 w-full rounded border border-slate-700 bg-slate-900 px-2 py-1.5 text-sm text-slate-100"
                    autocomplete="current-password"
                    prop:value=move || password.get()
                    on:input=move |ev| password.set(event_target_value(&ev))
                />
            </label>
            {move || error.get().map(|e| view! {
                <p class="text-sm text-red-300" role="alert">{e}</p>
            })}
            <button
                type="submit"
                class="w-full rounded bg-emerald-600 px-4 py-2 text-sm font-medium text-white hover:bg-emerald-500 disabled:opacity-50"
                disabled=move || busy.get()
            >{move || if busy.get() { "Logging in…" } else { "Log in" }}</button>
        </form>
        <p class="mt-4 text-sm text-slate-400">
            "No account? "
            <A href="/register" attr:class="text-emerald-400 hover:underline">"Register"</A>
        </p>
    }
}

#[component]
pub fn Register() -> impl IntoView {
    let auth = state::auth();
    let navigate = use_navigate();
    let site = use_context::<Site>();
    let username = RwSignal::new(String::new());
    let email = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);

    // The instance decides whether registration is open; the form says so
    // instead of letting the server reject the submission with a 403 that reads
    // like a bug.
    let registration_mode = move || {
        site.and_then(|s| s.load.get())
            .and_then(|l| l.ok())
            .map(|s| s.site.registration_mode)
            .unwrap_or_else(|| "open".to_string())
    };

    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        error.set(None);
        let (u, e, p) = (
            username.get_untracked(),
            email.get_untracked(),
            password.get_untracked(),
        );
        let navigate = navigate.clone();
        leptos::task::spawn_local(async move {
            match api::register(&u, &e, &p).await {
                Ok(session) => {
                    auth.start_session(&session);
                    navigate("/", NavigateOptions::default());
                }
                Err(err) => error.set(Some(err.message)),
            }
            busy.set(false);
        });
    };

    view! {
        <h1 class="py-4 text-xl font-semibold text-slate-100">"Register"</h1>
        {move || (registration_mode() != "open").then(|| view! {
            <p class="mb-3 rounded border border-amber-900 bg-amber-950/40 px-3 py-2 text-sm text-amber-200">
                {format!("This instance is not open for registration (mode: {}).", registration_mode())}
            </p>
        })}
        <form class="max-w-sm space-y-3" on:submit=submit>
            <label class="block">
                <span class="text-xs text-slate-400">"Username"</span>
                <input
                    class="mt-1 w-full rounded border border-slate-700 bg-slate-900 px-2 py-1.5 text-sm text-slate-100"
                    autocomplete="username"
                    prop:value=move || username.get()
                    on:input=move |ev| username.set(event_target_value(&ev))
                />
                <span class="mt-1 block text-[11px] text-slate-500">"3–255 characters."</span>
            </label>
            <label class="block">
                <span class="text-xs text-slate-400">"Email"</span>
                <input
                    type="email"
                    class="mt-1 w-full rounded border border-slate-700 bg-slate-900 px-2 py-1.5 text-sm text-slate-100"
                    autocomplete="email"
                    prop:value=move || email.get()
                    on:input=move |ev| email.set(event_target_value(&ev))
                />
            </label>
            <label class="block">
                <span class="text-xs text-slate-400">"Password"</span>
                <input
                    type="password"
                    class="mt-1 w-full rounded border border-slate-700 bg-slate-900 px-2 py-1.5 text-sm text-slate-100"
                    autocomplete="new-password"
                    prop:value=move || password.get()
                    on:input=move |ev| password.set(event_target_value(&ev))
                />
                <span class="mt-1 block text-[11px] text-slate-500">"At least 8 characters."</span>
            </label>
            {move || error.get().map(|e| view! {
                <p class="text-sm text-red-300" role="alert">{e}</p>
            })}
            <button
                type="submit"
                class="w-full rounded bg-emerald-600 px-4 py-2 text-sm font-medium text-white hover:bg-emerald-500 disabled:opacity-50"
                disabled=move || busy.get()
            >{move || if busy.get() { "Creating…" } else { "Create account" }}</button>
        </form>
    }
}

// ─────────────────────────── tags ───────────────────────────

/// Every tag on the instance, by how many posts carry it.
///
/// The endpoint existed and nothing linked to it, which made a hashtag
/// undiscoverable even once it was visible on the post that carried it.
#[component]
pub fn Tags() -> impl IntoView {
    let tags = state::loader(|| (), |_| async { api::fetch_tags().await });

    view! {
        <h1 class="border-b border-slate-800 py-4 text-xl font-semibold text-slate-100">"Tags"</h1>
        {render_load(tags, move |list| {
            if list.tags.is_empty() {
                view! {
                    <EmptyState
                        title="No tags yet".to_string()
                        hint="Tags appear here as soon as a post is tagged — with a hashtag in the text, or in the tags field of the compose box.".to_string()
                        action_href="/submit".to_string()
                        action_label="Write a tagged post".to_string()
                    />
                }.into_any()
            } else {
                let total = list.total;
                view! {
                    <div class="mt-4 flex flex-wrap gap-2">
                        {list.tags.into_iter().map(|tag| {
                            let href = format!("/tags/{}", tag.name);
                            view! {
                                <A href=href attr:class="rounded border border-slate-700 bg-slate-900 px-3 py-1.5 text-sm text-slate-200 hover:border-emerald-700 hover:text-emerald-300">
                                    {format!("#{}", tag.name)}
                                    <span class="ml-2 text-xs text-slate-500">{tag.post_count}</span>
                                </A>
                            }
                        }).collect_view()}
                    </div>
                    <p class="mt-4 text-xs text-slate-500">{format!("{total} tags")}</p>
                }.into_any()
            }
        })}
    }
}

/// One tag's page: the same listing as the feed, filtered to the posts that
/// carry it, rendered with the same card.
#[component]
pub fn TagPage() -> impl IntoView {
    let params = use_params_map();
    let name = move || params.read().get("name").unwrap_or_default();
    let sort = RwSignal::new("hot".to_string());
    let posts = state::loader(
        move || (name(), sort.get()),
        move |(n, s)| async move { api::fetch_tag_posts(&n, &s).await },
    );

    view! {
        <section>
            <h1 class="py-4 text-xl font-semibold text-slate-100">
                {move || format!("#{}", name())}
            </h1>
            <div class="flex flex-wrap gap-1 border-b border-slate-800 pb-3">
                {["hot", "new", "top", "old"].into_iter().map(|s| {
                    let label = match s {
                        "hot" => "Hot",
                        "new" => "New",
                        "top" => "Top",
                        _ => "Old",
                    };
                    view! {
                        <button
                            class=move || if sort.get() == s {
                                "rounded bg-slate-800 px-2 py-1 text-xs font-medium text-white"
                            } else {
                                "rounded px-2 py-1 text-xs text-slate-400 hover:bg-slate-800 hover:text-white"
                            }
                            on:click=move |_| sort.set(s.to_string())
                        >{label}</button>
                    }
                }).collect_view()}
            </div>
        </section>

        {render_load(posts, move |list| {
            if list.posts.is_empty() {
                let tag = name();
                view! {
                    <EmptyState
                        title=format!("Nothing tagged #{tag}")
                        hint="No post on this instance carries this tag yet.".to_string()
                        action_href="/tags".to_string()
                        action_label="All tags".to_string()
                    />
                }.into_any()
            } else {
                view! { <div>{list.posts.into_iter().map(|post| view! { <PostCard post=post /> }).collect_view()}</div> }.into_any()
            }
        })}
    }
}

// ─────────────────────────── about / 404 ───────────────────────────

#[component]
pub fn About() -> impl IntoView {
    let site = use_context::<Site>();
    let counts = state::loader(|| (), |_| async { api::instance_counts().await });
    view! {
        <h1 class="py-4 text-xl font-semibold text-slate-100">"About this instance"</h1>
        {move || site.and_then(|s| s.load.get()).and_then(|l| l.ok()).map(|s| view! {
            <dl class="max-w-prose space-y-2 text-sm">
                <div class="flex gap-2">
                    <dt class="w-32 text-slate-500">"Name"</dt>
                    <dd class="text-slate-200">{s.site.name.clone()}</dd>
                </div>
                <div class="flex gap-2">
                    <dt class="w-32 text-slate-500">"Version"</dt>
                    <dd class="text-slate-200">{s.version.clone()}</dd>
                </div>
                <div class="flex gap-2">
                    <dt class="w-32 text-slate-500">"Registration"</dt>
                    <dd class="text-slate-200">{s.site.registration_mode.clone()}</dd>
                </div>
                <div class="flex gap-2">
                    <dt class="w-32 text-slate-500">"Description"</dt>
                    <dd class="text-slate-200">
                        {if s.site.description.trim().is_empty() { "—".to_string() } else { s.site.description.clone() }}
                    </dd>
                </div>
            </dl>
        })}
        <div class="mt-4 text-sm text-slate-400">
            {move || counts.get().and_then(|c| c.ok()).map(|c| view! {
                <p>{format!("{} users · {} communities · {} posts · {} comments",
                    c.users, c.communities, c.posts, c.comments)}</p>
            })}
        </div>
        <p class="mt-6 max-w-prose text-sm text-slate-400">
            "A Rust port of PieFed: Axum and PostgreSQL behind a Leptos client, speaking ActivityPub to the wider fediverse."
        </p>
        <p class="mt-2 text-xs text-slate-600">
            <a class="hover:text-slate-400" href="/api/alpha/site">"/api/alpha/site"</a>
            " · "
            <a class="hover:text-slate-400" href="/api/v3/site">"/api/v3/site"</a>
        </p>
    }
}

#[component]
pub fn NotFound() -> impl IntoView {
    view! {
        <div class="py-16 text-center">
            <h1 class="text-2xl font-semibold text-slate-200">"Not found"</h1>
            <p class="mt-2 text-sm text-slate-400">"That page does not exist on this instance."</p>
            <A href="/" attr:class="mt-4 inline-block text-sm text-emerald-400 hover:underline">"Back to the feed"</A>
        </div>
    }
}
