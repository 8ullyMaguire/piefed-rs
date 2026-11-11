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
    plural, render_load, CommentThread, CommunityCard, EmptyState, PostCard, TagStrip, VoteButtons,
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

/// The front page — `app/templates/index.html`.
///
/// pyfedi's home is: the anonymous alert, two `col-6` button groups (sort, view
/// filter), the `post_list` of teasers inside `main_pane`, and the side pane
/// cards. The instance description and counts that used to head this page are
/// not pyfedi's home — they belong to `/about` — so they are gone.
///
/// Two honest gaps, marked in the UI rather than faked:
/// * `Active` and `Scaled` are unavailable because the backend's ordering has no
///   `active`/`scaled` clause (`backend/src/post.rs:130`, `order_clause_for`);
/// * `Local`/`Popular` are unavailable because `/api/posts` takes no view filter
///   (`ListPostsQuery` has sort/community/page/per_page only). The buttons are
///   rendered disabled instead of silently answering the same list for every
///   filter, which is what a fake filter does. Roadmap M6 owns both.
#[component]
pub fn Home() -> impl IntoView {
    let auth = state::auth();
    let sort = RwSignal::new("hot".to_string());
    let posts = state::loader(
        move || sort.get(),
        move |s| async move { api::fetch_posts(&s, None, 1).await },
    );
    let communities = state::loader(|| (), |_| async { api::communities("popular", 1, None).await });

    let sort_btn = move |value: &'static str, label: &'static str, enabled: bool| {
        view! {
            <button
                type="button"
                class=move || if sort.get() == value { "btn btn-primary" } else { "btn btn-outline-secondary" }
                disabled=!enabled
                title=if enabled { "" } else { "Not implemented on this instance yet" }
                on:click=move |_| sort.set(value.to_string())
            >
                {label}
            </button>
        }
    };

    view! {
        {move || (!auth.is_logged_in()).then(|| view! {
            <div class="alert alert-info" role="alert">
                "Create an account to tailor this feed to your interests."
            </div>
        })}

        <div class="row home">
            <main class="col-12 col-lg-8 position-relative main_pane">
                <div class="row">
                    <div class="col-6 pe-1">
                        <div class="btn-group mt-1 mb-2" role="group" aria-label="Sorting methods: ">
                            {sort_btn("hot", "Hot", true)}
                            {sort_btn("top", "Top", true)}
                            {sort_btn("new", "New", true)}
                            {sort_btn("active", "Active", false)}
                            {sort_btn("scaled", "Scaled", false)}
                        </div>
                    </div>
                    <div class="col-6 ps-1">
                        <div class="btn-group mt-1 mb-2" role="group" aria-label="Post filter">
                            <button type="button" class="btn btn-outline-secondary" disabled=true
                                title="Not implemented on this instance yet">"Local"</button>
                            <button type="button" class="btn btn-outline-secondary" disabled=true
                                title="Not implemented on this instance yet">"Popular"</button>
                            <button type="button" class="btn btn-primary" disabled=true>"All"</button>
                        </div>
                    </div>
                </div>

                <div class="post_list h-feed hide_flair">
                    {render_load(posts, move |list| {
                        if list.posts.is_empty() {
                            view! {
                                <p>"No posts yet. Join some communities to see more."</p>
                                <p><a class="btn btn-primary" href="/communities">"More communities"</a></p>
                            }.into_any()
                        } else {
                            view! {
                                {list.posts.into_iter().map(|post| view! { <PostCard post=post /> }).collect_view()}
                            }.into_any()
                        }
                    })}
                </div>
            </main>

            <aside id="side_pane" class="col-12 col-lg-4 side_pane" role="complementary">
                <div id="active_communities_card" class="card">
                    <div class="card-header">
                        <h2>"Active communities"</h2>
                    </div>
                    <div class="card-body">
                        {render_load(communities, |list| {
                            view! {
                                <ul class="list-group list-group-flush">
                                    {list.communities.into_iter().take(8)
                                        .map(|c| view! { <CommunityCard community=c /> })
                                        .collect_view()}
                                </ul>
                                <p class="mt-4 mb-0">
                                    <a class="btn btn-primary" href="/communities">"More communities"</a>
                                </p>
                            }.into_any()
                        })}
                    </div>
                </div>
            </aside>
        </div>
    }
}

// ─────────────────────────── communities ───────────────────────────

/// `list_communities.html` — pyfedi's communities table.
///
/// The reference is a **table**, not a card list: `:193-197` wraps it in
/// `.table-responsive-md` around `table.communities_table.table.table-striped`,
/// `:200-285` makes every column header a submit button whose `name="sort_by"`
/// value is `<column> <asc|desc>`, and `:286-338` is one `<tr>` per community:
/// join control, icon, name, active people, posts, comments, active, created,
/// rank. The search form above it is `:26-88`.
#[component]
pub fn Communities() -> impl IntoView {
    let auth = state::auth();
    let version = RwSignal::new(0u32);

    /// The query string pyfedi would have, read once so a link to
    /// `/communities?sort_by=post_count+desc` opens sorted.
    fn from_query(key: &str) -> Option<String> {
        web_sys::window()
            .and_then(|w| w.location().search().ok())
            .and_then(|search| {
                search.trim_start_matches('?').split('&').find_map(|pair| {
                    let (k, v) = pair.split_once('=')?;
                    (k == key).then(|| v.replace('+', " "))
                })
            })
    }

    // pyfedi's default for this page (`main/routes.py`): most recently created.
    let sort_by = RwSignal::new(
        from_query("sort_by").unwrap_or_else(|| "created_at desc".to_string()),
    );
    let search = RwSignal::new(from_query("search").unwrap_or_default());
    let page = RwSignal::new(
        from_query("page")
            .and_then(|p| p.parse::<i64>().ok())
            .unwrap_or(1),
    );

    let list = state::loader(
        move || (sort_by.get(), search.get(), page.get(), version.get()),
        move |(sort, q, page, _)| async move {
            api::communities(&sort, page, Some(q.as_str())).await
        },
    );

    // The create form is ours, not pyfedi's: upstream's `Create local community`
    // links to `community.add_local`, a page this port does not have yet. The
    // capability stays behind pyfedi's own button class rather than disappearing.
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
                Ok(_) => {
                    name.set(String::new());
                    title.set(String::new());
                    description.set(String::new());
                    show_form.set(false);
                    version.update(|v| *v += 1);
                }
                Err(e) => error.set(Some(e.message)),
            }
            busy.set(false);
        });
    };

    // `:200-285`. `sort_by` is `<column> <direction>`; the button offers the
    // opposite direction of the one in force, exactly as the template's
    // `value="title{{ ' asc' if sort_by == 'title desc' else ' desc' }}"` does.
    let header = move |label: &'static str, column: &'static str, title: &'static str| {
        let current = sort_by;
        view! {
            <button
                form="searchCommunities"
                name="sort_by"
                value=move || {
                    let now = current.get();
                    if now == format!("{column} desc") {
                        format!("{column} asc")
                    } else {
                        format!("{column} desc")
                    }
                }
                title=title
                class="btn text-nowrap"
                on:click=move |ev| {
                    ev.prevent_default();
                    let now = current.get_untracked();
                    let next = if now == format!("{column} desc") {
                        format!("{column} asc")
                    } else {
                        format!("{column} desc")
                    };
                    page.set(1);
                    current.set(next);
                }
            >
                {label}
                <span class=move || {
                    let now = current.get();
                    if now == format!("{column} asc") {
                        "fe fe-chevron-up"
                    } else if now == format!("{column} desc") {
                        "fe fe-chevron-down"
                    } else {
                        ""
                    }
                }></span>
            </button>
        }
    };

    view! {
        // `:12-25` — the create buttons live in their own row above the form.
        {move || auth.is_logged_in().then(|| view! {
            <div class="row align-items-center my-3">
                <div class="col-me-auto">
                    <div class="d-flex justify-content-end align-items-center">
                        <div class="p-1">
                            <button
                                class="btn btn-sm btn-primary"
                                aria-label="Create local community"
                                on:click=move |_| show_form.update(|s| *s = !*s)
                            >"Create local community"</button>
                        </div>
                    </div>
                </div>
            </div>
        })}

        {move || show_form.get().then(|| view! {
            <form class="mb-3" on:submit=create>
                <div class="row align-items-end">
                    <div class="col">
                        <label class="form-label" for="new_community_name">"Name"</label>
                        <input
                            id="new_community_name"
                            class="form-control"
                            placeholder="general"
                            prop:value=move || name.get()
                            on:input=move |ev| name.set(event_target_value(&ev))
                        />
                    </div>
                    <div class="col">
                        <label class="form-label" for="new_community_title">"Title"</label>
                        <input
                            id="new_community_title"
                            class="form-control"
                            placeholder="General discussion"
                            prop:value=move || title.get()
                            on:input=move |ev| title.set(event_target_value(&ev))
                        />
                    </div>
                    <div class="col">
                        <label class="form-label" for="new_community_description">"Description"</label>
                        <input
                            id="new_community_description"
                            class="form-control"
                            prop:value=move || description.get()
                            on:input=move |ev| description.set(event_target_value(&ev))
                        />
                    </div>
                    <div class="col-auto">
                        <button
                            type="submit"
                            class="btn btn-primary"
                            disabled=move || busy.get()
                        >{move || if busy.get() { "Creating…" } else { "Create" }}</button>
                    </div>
                </div>
                {move || error.get().map(|e| view! { <p class="text-danger small mt-2" role="alert">{e}</p> })}
            </form>
        })}

        // `:26-88` — the search form. pyfedi also offers a Location select, a
        // Subscription select and an Advanced Search accordion (topic, feed,
        // language, NSFW, home instance); the API has none of those filters, so
        // they are absent rather than inert.
        <form
            id="searchCommunities"
            method="get"
            class="px-0"
            on:submit=move |ev| {
                ev.prevent_default();
                page.set(1);
                // The loader's key carries `version`, so this is the re-query.
                version.update(|v| *v += 1);
            }
        >
            <div class="row align-items-center">
                <div class="col px-2">
                    <label for="search_text">"Search:"<br /></label>
                    <input
                        id="search_text"
                        class="form-control"
                        type="search"
                        name="search"
                        placeholder=""
                        prop:value=move || search.get()
                        on:input=move |ev| search.set(event_target_value(&ev))
                    />
                </div>
                <div class="w-100 d-block d-lg-none"></div>
                <div class="col-auto align-self-end ps-2 ps-sm-0 mt-2 mt-lg-0">
                    <button type="submit" class="btn btn-primary">"Search"</button>
                </div>
                <div class="col-auto align-self-end ps-0 mt-2 mt-lg-0">
                    <a
                        href="/communities"
                        role="button"
                        class="btn btn-warning"
                        on:click=move |ev| {
                            ev.prevent_default();
                            search.set(String::new());
                            sort_by.set("created_at desc".to_string());
                            page.set(1);
                            version.update(|v| *v += 1);
                        }
                    >"Clear Filters"</a>
                </div>
            </div>
        </form>

        <hr />

        {render_load(list, move |l| {
            if l.communities.is_empty() {
                // `:378-392` — the two sentences pyfedi uses, chosen by whether
                // the viewer searched.
                let message = if search.get_untracked().trim().is_empty() {
                    "There are no communities yet."
                } else {
                    "No communities match your search."
                };
                return view! { <p class="mt-4">{message}</p> }.into_any();
            }
            let total = l.total;
            let per_page = 50i64;
            let rank = 0;
            let _ = rank;
            let rows = l.communities;
            view! {
                <div class="table-responsive-md">
                    <table class="communities_table table table-striped table-hover w-100">
                        <caption class="visually-hidden">"Communities"</caption>
                        <thead>
                            <tr>
                                <th>" "</th>
                                <th colspan="2" scope="col">{header("Community", "title", "Sort by name")}</th>
                                <th scope="col">{header("Active People", "active_weekly", "Sort by number of active users in the past week")}</th>
                                <th scope="col">{header("Posts", "post_count", "Sort by post count")}</th>
                                <th scope="col">{header("Comments", "post_reply_count", "Comments")}</th>
                                <th scope="col">{header("Active", "last_active", "Sort by recent activity")}</th>
                                <th scope="col">{header("Created", "created_at", "Sort by community creation date")}</th>
                                <th scope="col"><span style="font-weight: normal;">"Rank"</span></th>
                            </tr>
                        </thead>
                        <tbody>
                            {rows.into_iter().enumerate().map(|(index, community)| {
                                let cid = community.id;
                                let name = community.name.clone();
                                let title = community.title.clone();
                                let joined = community.is_member.unwrap_or(false);
                                let active = community.active_weekly;
                                let posts = community.post_count;
                                let comments = community.post_reply_count;
                                let last_active = community.last_active.as_deref().map(stamp);
                                let created = stamp(&community.created_at);
                                view! {
                                    <tr>
                                        // `:292-303` — Pending / Leave / Join. There is no
                                        // pending state in this port, so the three are two.
                                        // (Leptos 0.8 has no typed `width`/`align`; the
                                        // style equivalents render the same table.)
                                        <td style="width: 100px">
                                            {if !auth.is_logged_in() {
                                                view! {
                                                    <a class="btn btn-primary btn-sm" href="/login" rel="nofollow" aria-label=format!("Join {name}")>
                                                        <span class="fe fe-join"></span>" Join"
                                                    </a>
                                                }.into_any()
                                            } else if joined {
                                                view! {
                                                    <button
                                                        class="btn btn-secondary btn-sm"
                                                        aria-label=format!("Leave {name}")
                                                        on:click=move |_| {
                                                            leptos::task::spawn_local(async move {
                                                                let _ = api::leave_community(cid).await;
                                                                version.update(|v| *v += 1);
                                                            });
                                                        }
                                                    ><span class="fe fe-leave"></span>" Leave"</button>
                                                }.into_any()
                                            } else {
                                                view! {
                                                    <button
                                                        class="btn btn-primary btn-sm"
                                                        aria-label=format!("Join {name}")
                                                        on:click=move |_| {
                                                            leptos::task::spawn_local(async move {
                                                                let _ = api::join_community(cid).await;
                                                                version.update(|v| *v += 1);
                                                            });
                                                        }
                                                    ><span class="fe fe-join"></span>" Join"</button>
                                                }.into_any()
                                            }}
                                        </td>
                                        // `:305-310` — the icon cell. No public media
                                        // route in this port yet, so the cell is empty
                                        // rather than an <img> that 404s.
                                        <td style="width: 46px"><a href=format!("/c/{name}")></a></td>
                                        <th scope="row" class="pl-0">
                                            <a href=format!("/c/{name}") aria-label=format!("Browse {name}")>{title}</a>
                                        </th>
                                        <td class="text-center">{active}</td>
                                        <td class="text-center">{posts}</td>
                                        <td class="text-center">{comments}</td>
                                        <td>{last_active.unwrap_or_default()}</td>
                                        <td>{created}</td>
                                        <td class="text-center">{((page.get_untracked() - 1) * per_page + index as i64 + 1)}</td>
                                    </tr>
                                }
                            }).collect_view()}
                        </tbody>
                    </table>
                </div>

                // `:340-376` — Previous / Next, in two halves that stay in place
                // when there is no page to go to.
                <nav aria-label="Pagination" class="mt-4" role="navigation">
                    <div class="row justify-content-center">
                        <div class="col-6">
                            <div class="row">
                                <div class="d-flex flex-row">
                                    {(page.get_untracked() > 1).then(|| view! {
                                        <a
                                            href=format!("?page={}", page.get_untracked() - 1)
                                            class="btn btn-primary ms-auto"
                                            rel="nofollow"
                                            on:click=move |ev| { ev.prevent_default(); page.update(|p| *p -= 1); }
                                        ><span aria-hidden="true">"←"</span>" Previous page"</a>
                                    })}
                                </div>
                            </div>
                        </div>
                        <div class="col-6">
                            <div class="row">
                                <div class="d-flex flex-row">
                                    {((page.get_untracked() * per_page) < total).then(|| view! {
                                        <a
                                            href=format!("?page={}", page.get_untracked() + 1)
                                            class="btn btn-primary me-auto"
                                            rel="nofollow"
                                            on:click=move |ev| { ev.prevent_default(); page.update(|p| *p += 1); }
                                        >"Next page "<span aria-hidden="true">"→"</span></a>
                                    })}
                                </div>
                            </div>
                        </div>
                    </div>
                </nav>
            }.into_any()
        })}
    }
}

/// pyfedi prints `localize_datetime(...)` — an absolute date, not "3 days ago"
/// (`list_communities.html:322-330`). The API sends RFC 3339, so trim it to
/// `YYYY-MM-DD HH:MM`.
fn stamp(iso: &str) -> String {
    iso.get(..16).unwrap_or(iso).replace('T', " ")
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
    // The thread's sort is in the URL, as it is upstream (`?sort=hot#post_replies`),
    // so a link to a ranked thread opens ranked instead of being ignored.
    let sort = RwSignal::new(
        web_sys::window()
            .and_then(|w| w.location().search().ok())
            .and_then(|search| {
                search.trim_start_matches('?').split('&').find_map(|pair| {
                    let (k, v) = pair.split_once('=')?;
                    (k == "sort" && ["hot", "top", "new", "old"].contains(&v)).then(|| v.to_string())
                })
            })
            .unwrap_or_else(|| "hot".to_string()),
    );
    let comments = state::loader(
        move || (id(), version.get(), sort.get()),
        move |(id, _, sort)| async move {
            match id {
                Some(id) => api::comments(id, &sort).await,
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

    // The post's community, for pyfedi's side pane (`_side_pane.html:1-60`,
    // the `community_actions` card). Fetched by name because `PostResponse`
    // publishes `community_name`, not the community object — the port does not
    // grow the API to make a page easier to render.
    let community_name = RwSignal::new(None::<String>);
    Effect::new(move |_| {
        if let Some(Ok(p)) = post.get() {
            community_name.set(p.community_name.clone().filter(|n| !n.trim().is_empty()));
        }
    });
    let community = state::loader(
        move || (community_name.get(), version.get()),
        move |(name, _)| async move {
            match name {
                Some(name) => api::community_by_name(&name).await,
                None => Err(api::ApiError {
                    status: None,
                    message: "This post has no community.".into(),
                }),
            }
        },
    );
    // Membership is a write path, so it re-reads the community instead of
    // trusting the button that was just pressed: the label then reads the
    // server's answer, not the click.
    let toggle_membership = Callback::new(move |(cid, joined): (i64, bool)| {
        leptos::task::spawn_local(async move {
            let _ = if joined {
                api::leave_community(cid).await
            } else {
                api::join_community(cid).await
            };
            version.update(|v| *v += 1);
        });
    });

    view! {
        // `post/post.html:62-63`: the page is a `row` whose main column is
        // `col-12 col-lg-8 main_pane` and whose right column is pyfedi's
        // `_side_pane.html` partial.
        <div class="row">
            <main class="col-12 col-lg-8 position-relative main_pane">
                {render_load(post, move |p| {
                    let pid = p.id;
                    let title = p.title.clone();
                    let community = p
                        .community_name
                        .clone()
                        .filter(|n| !n.trim().is_empty())
                        .unwrap_or_else(|| "[deleted]".into());
                    let author = p
                        .author_username
                        .clone()
                        .filter(|n| !n.trim().is_empty())
                        .unwrap_or_else(|| "[deleted]".into());
                    let submitted_iso = p.created_at.clone();
                    let submitted = api::relative_time(&p.created_at);
                    let edited = p.edited_at.as_deref().map(api::relative_time);
                    let score = p.score;
                    let reply_count = p.reply_count;
                    view! {
                        // `_post_full.html:1-2`
                        <div class="row position-relative post_full">
                            <div class="col post_col post_type_normal">
                                // `post/_breadcrumb_nav.html:1-9` — the trail is
                                // Home / Communities / the community, which is
                                // every level this port has.
                                <nav id="breadcrumb_nav" aria-label="Breadcrumbs">
                                    <ol class="breadcrumb">
                                        <li class="breadcrumb-item"><a href="/">"Home"</a></li>
                                        <li class="breadcrumb-item"><a href="/communities">"Communities"</a></li>
                                        <li class="breadcrumb-item">
                                            <a href=format!("/c/{community}")>{p.community_name.clone().unwrap_or_else(|| "[deleted]".into())}</a>
                                        </li>
                                    </ol>
                                </nav>

                                // `_post_full.html:37-55`
                                <h1 class="post_title">
                                    {title}
                                    {p.nsfw.then(|| view! { <span class="warning_badge nsfw" title="Not safe for work">"nsfw"</span> })}
                                    {p.nsfl.then(|| view! { <span class="warning_badge nsfl" title="Potentially emotionally scarring content">"nsfl"</span> })}
                                </h1>

                                // `_post_full.html:56-76`
                                <div class="mb-2">
                                    <small>
                                        "submitted "
                                        <time datetime=submitted_iso.clone() title=submitted_iso>{submitted}</time>
                                        " by "
                                        <a href=format!("/u/{author}") class="author_link" rel="author">{author.clone()}</a>
                                        {edited.map(|when| view! {
                                            <>{ " edited " }<span>{when}</span></>
                                        })}
                                    </small>
                                </div>

                                // `_post_full.html:256-270`. `body_html` is
                                // ammonia-sanitised by the backend
                                // (`markdown.rs`), so it is the port's own
                                // intended path rather than a second markdown
                                // renderer in the client.
                                {p.body_html.clone().filter(|h| !h.trim().is_empty()).map(|html| view! {
                                    <div class="post_body" inner_html=html></div>
                                })}
                                {(!p.tags.is_empty()).then(|| view! { <TagStrip tags=p.tags.clone() /> })}
                            </div>

                            <div id="ai_check_result"></div>

                            // `_post_full.html:473-478`
                            <div class="post_utilities_bar">
                                <div class="post_reply_count">
                                    <a href="#post_replies">
                                        <span class="fe fe-reply"></span>
                                        <span class="post_reply_count_text">{format!(" {reply_count}")}</span>
                                    </a>
                                </div>
                                <VoteButtons
                                    kind=VoteKind::Post
                                    id=pid
                                    initial_score=Signal::derive(move || score)
                                />
                            </div>
                        </div>
                    }
                })}

                <div id="post_replies" class="post_replies">
                    <h2 class="mt-4">"Comments"</h2>

                    // `post/post.html:106-135`: the top-level reply form is a
                    // Bootstrap form — `render_field(form.body)` is a label plus
                    // `textarea.form-control#body`, and the submit is an
                    // `input.btn.btn-primary`. Preview and Insert image are
                    // omitted for the same reason as in the inline form.
                    {move || auth.is_logged_in().then(|| view! {
                        <form
                            method="post"
                            role="form"
                            class="show_loading"
                            on:submit=move |ev| {
                                ev.prevent_default();
                                let body = draft.get_untracked();
                                if body.trim().is_empty() { return; }
                                let Some(pid) = id() else { return; };
                                submit_comment.run((pid, None, body));
                                draft.set(String::new());
                            }
                        >
                            <div class="mb-3">
                                <label class="form-label" for="body">"Body"</label>
                                <textarea
                                    class="form-control"
                                    id="body"
                                    name="body"
                                    required
                                    rows="5"
                                    prop:value=move || draft.get()
                                    on:input=move |ev| draft.set(event_target_value(&ev))
                                ></textarea>
                            </div>
                            <input type="submit" class="btn btn-primary" value="Submit" />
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
                                <CommentThread
                                    comments=list
                                    sort=sort
                                    on_sort=Callback::new(move |s: String| sort.set(s))
                                    on_reply=on_reply
                                    can_reply=can_reply
                                />
                            }.into_any()
                        }
                    })}
                </div>
            </main>

            <aside id="side_pane" class="col-12 col-lg-4 side_pane mt-3 mt-lg-0" role="complementary">
                {move || {
                    if community_name.get().is_none() {
                        return ().into_any();
                    }
                    render_load(community, move |c| {
                        let cid = c.id;
                        let name = c.name.clone();
                        let title = c.title.clone();
                        let description = c.description.clone().filter(|d| !d.trim().is_empty());
                        let joined = c.is_member.unwrap_or(false);
                        let posts = c.post_count;
                        let members = c.subscriptions_count;
                        view! {
                            // `_side_pane.html:4-40`, the `community_actions` card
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
                                                        on:click=move |_| toggle_membership.run((cid, true))
                                                    >"Leave"</button>
                                                }.into_any()
                                            } else {
                                                view! {
                                                    <button
                                                        class="w-100 btn btn-primary"
                                                        on:click=move |_| toggle_membership.run((cid, false))
                                                    >"Join"</button>
                                                }.into_any()
                                            }}
                                        </div>
                                    </div>
                                    <h2 class="h5"><a href=format!("/c/{name}")>{title}</a></h2>
                                    {description.map(|d| view! { <p class="small">{d}</p> })}
                                    <p class="small text-muted mb-0">
                                        {format!("{posts} {} · {members} {}", plural(posts as i64, "post", "posts"), plural(members as i64, "subscriber", "subscribers"))}
                                    </p>
                                </div>
                            </div>
                        }
                    }).into_any()
                }}
            </aside>
        </div>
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
        |_| async { api::communities("alphabetical", 1, None).await },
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
