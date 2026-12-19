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
    render_load, CommentThread, CommunityCard, CommunitySidePane, EmptyState, PostCard, TagStrip,
    VoteButtons, VoteKind,
};
use crate::state;
use crate::{page_title, Site};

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
    // `view_filter` is `_view_filter_nav.html`'s `filter_by`: all | local |
    // popular | subscribed.
    let filter_by = RwSignal::new("all".to_string());
    let posts = state::loader(
        move || (sort.get(), filter_by.get()),
        move |(s, f)| async move { api::fetch_posts(&s, None, 1, Some(&f)).await },
    );
    let communities = state::loader(|| (), |_| async { api::communities("popular", 1, None).await });

    // `data-bs-toggle` cannot come from `attr:` (it emits nothing in this
    // Leptos version), so the Top dropdown gets it on the node, as the account
    // menu does.
    let top_toggle = NodeRef::<leptos::html::Button>::new();
    Effect::new(move |_| {
        if let Some(el) = top_toggle.get() {
            let _ = el.set_attribute("data-bs-toggle", "dropdown");
        }
    });

    // `_view_filter_nav.html:24-33` — the same `btn` pair the sort bar uses, one
    // per filter value.
    let filter_btn = move |value: &'static str, label: &'static str, current: RwSignal<String>| {
        let choice = value.to_string();
        view! {
            <a
                href="#"
                class=move || {
                    if current.get() == value { "btn btn-primary" } else { "btn btn-outline-secondary" }
                }
                title=label
                rel="nofollow noindex"
                on:click=move |ev| {
                    ev.prevent_default();
                    current.set(choice.clone());
                }
            >{label}</a>
        }
    };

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
                        // `_home_nav.html:47-` — `d-none sort_methods
                        // d-xl-inline-block btn-group`, with Hot as a link, Top
                        // as a dropdown of the eight windows (`:51-105`), then
                        // New, Active and Scaled as links. Without the
                        // visibility classes the group stays in the flow at
                        // every width and the five buttons overlap at 390px.
                        <div class="d-none sort_methods d-xl-inline-block btn-group mt-1 mb-2" aria-label="Sorting methods: ">
                            {sort_btn("hot", "Hot", true)}
                            <div class="btn-group" role="group">
                                <button
                                    id="btnGroupDrop1"
                                    type="button"
                                    class=move || if sort.get().starts_with("top") {
                                        "btn btn-primary dropdown-toggle"
                                    } else {
                                        "btn btn-outline-secondary dropdown-toggle"
                                    }
                                    node_ref=top_toggle
                                    aria-expanded="false"
                                >"Top"</button>
                                <ul class="dropdown-menu" aria-labelledby="btnGroupDrop1">
                                    {[
                                        ("top_1h", "1 hour"),
                                        ("top_6h", "6 hours"),
                                        ("top_12h", "12 hours"),
                                        ("top", "Day"),
                                        ("top_1w", "Week"),
                                        ("top_1m", "Month"),
                                        ("top_1y", "Year"),
                                        ("top_all", "All Time"),
                                    ]
                                        .into_iter()
                                        .map(|(value, label)| {
                                            let active = value;
                                            let choice = value.to_string();
                                            view! {
                                                <li>
                                                    <a
                                                        class=move || {
                                                            if sort.get() == active {
                                                                "dropdown-item active"
                                                            } else {
                                                                "dropdown-item"
                                                            }
                                                        }
                                                        href="#"
                                                        on:click=move |ev| {
                                                            ev.prevent_default();
                                                            sort.set(choice.clone());
                                                        }
                                                    >{label}</a>
                                                </li>
                                            }
                                        })
                                        .collect_view()}
                                </ul>
                            </div>
                            {sort_btn("new", "New", true)}
                            {sort_btn("active", "Active", true)}
                            {sort_btn("scaled", "Scaled", true)}
                        </div>
                        // `_home_nav.html:1-45` — the phone gets a select with the
                        // same vocabulary.
                        <div class="d-xl-none">
                            <select
                                class="form-control form-select navigate_on_change"
                                name="sort_by"
                                aria-label="Sorting methods"
                                on:change=move |ev| sort.set(event_target_value(&ev))
                            >
                                {[
                                    ("hot", "Hot"),
                                    ("new", "New"),
                                    ("old", "Old"),
                                    ("active", "Active"),
                                    ("scaled", "Scaled"),
                                    ("top_1h", "1 hour"),
                                    ("top_6h", "6 hours"),
                                    ("top_12h", "12 hours"),
                                    ("top", "Day"),
                                    ("top_1w", "Week"),
                                    ("top_1m", "Month"),
                                    ("top_1y", "Year"),
                                    ("top_all", "All Time"),
                                ]
                                    .into_iter()
                                    .map(|(value, label)| {
                                        let selected = value;
                                        view! {
                                            <option
                                                value=value
                                                selected=move || sort.get() == selected
                                            >{label}</option>
                                        }
                                    })
                                    .collect_view()}
                            </select>
                        </div>
                    </div>
                    <div class="col-6 ps-1">
                        // `_view_filter_nav.html:14-` — the desktop group. The
                        // three values are the ones a reader can always ask for;
                        // `Subscribed` is added when signed in (`:8-11`), since
                        // an anonymous reader has no memberships to list.
                        <div class="d-none d-xl-block view_filter btn-group mt-1 mb-2" role="group" aria-label="Post filter">
                            {move || auth
                                .username
                                .get()
                                .is_some()
                                .then(|| {
                                    filter_btn("subscribed", "Subscribed", filter_by)
                                })}
                            {filter_btn("local", "Local", filter_by)}
                            {filter_btn("popular", "Popular", filter_by)}
                            {filter_btn("all", "All", filter_by)}
                        </div>
                        // `:1-33` — the phone select.
                        <div class="d-xl-none">
                            <select
                                class="form-control form-select navigate_on_change"
                                name="filter_by"
                                aria-label="Post filter"
                                on:change=move |ev| filter_by.set(event_target_value(&ev))
                            >
                                {move || auth
                                    .username
                                    .get()
                                    .is_some()
                                    .then(|| {
                                        view! {
                                            <option value="subscribed" selected=move || filter_by.get() == "subscribed">
                                                "Subscribed"
                                            </option>
                                        }
                                    })}
                                {[
                                    ("local", "Local"),
                                    ("popular", "Popular"),
                                    ("all", "All"),
                                ]
                                    .into_iter()
                                    .map(|(value, label)| {
                                        let selected = value;
                                        view! {
                                            <option value=value selected=move || filter_by.get() == selected>
                                                {label}
                                            </option>
                                        }
                                    })
                                    .collect_view()}
                            </select>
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
            {page_title(|| "Communities".to_string())}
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
                                        // rather than an <img> that 404s. The anchor that
                                        // used to wrap the absent image is gone with it: an
                                        // <a> with nothing inside is a focusable link with no
                                        // accessible name, which axe reported on /communities
                                        // ("Links must have discernible text", 2 nodes).
                                        <td style="width: 46px"></td>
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

/// A general-realm Atlas tag search URL. Percent-encodes UTF-8 bytes so a
/// community name cannot break the query; the caller decides whether the
/// community is safe to hand to the general realm.
fn atlas_tag_search_url(name: &str) -> String {
    let query = format!("tag:\"{}\"", name.replace('"', "").trim());
    let mut out = String::new();
    for b in query.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(*b, b'-' | b'_' | b'.' | b'~') {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    format!("https://atlas.polarisocial.xyz/search?q={out}")
}

// ─────────────────────────── one community ───────────────────────────

#[component]
pub fn CommunityPage() -> impl IntoView {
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
                Some(id) => api::fetch_posts(&s, Some(id), 1, None).await,
                // Do not list the whole instance while the community is still
                // loading: the flash of unrelated posts reads as "this
                // community is full of other people's posts".
                None => Ok(empty_post_list()),
            }
        },
    );

    // `_community_nav.html` (the desktop block): `?sort=` links in a `btn-group`.
    // Every one of them now has an `order_clause_for` arm (ledger row 14), so
    // they are all links.
    let sort_buttons = [
        ("hot", "Hot", true),
        ("new", "New", true),
        ("old", "Old", true),
        ("active", "Active", true),
    ];

    view! {
        // `community/community.html:17-18`
        <div class="row">
            <main class="col-12 col-lg-8 position-relative main_pane">
                {render_load(community.clone(), move |c| {
                    let community_name = c.name.clone();
                    let page_subject = c.title.clone();
                    view! {
                        {page_title(move || page_subject.clone())}
                        // `:94-111` — the no-header-image branch, which is the
                        // one this port can render: there is no header image
                        // upload path, so `community.header_image()` is ''.
                        <nav id="breadcrumb_nav" aria-label="Breadcrumbs">
                            <ol class="breadcrumb">
                                <li class="breadcrumb-item"><a href="/">"Home"</a></li>
                                <li class="breadcrumb-item"><a href="/communities">"Communities"</a></li>
                                <li class="breadcrumb-item active" aria-current="page">{c.title.clone()}</li>
                            </ol>
                        </nav>
                        // `:112-123`
                        <h1 class="mt-2">
                            {c.title.clone()}
                            {c.nsfw.then(|| view! {
                                <span class="warning_badge nsfw" title="Not safe for work">"nsfw"</span>
                            })}
                            {c.nsfl.then(|| view! {
                                <span class="warning_badge nsfl" title="Not safe for life">"nsfl"</span>
                            })}
                        </h1>
                        // `:124` — `community.lemmy_link()`; this port has no
                        // remote domain on a local community, so the handle is
                        // the plain one.
                        <p class="text-muted">{format!("/c/{community_name}")}</p>
                        {(!c.nsfw && !c.nsfl && !c.name.trim().is_empty()).then(|| view! {
                            <p class="small mb-1"><a href=atlas_tag_search_url(&c.name) target="_blank" rel="noopener">"Search Atlas for this community"</a></p>
                        })}

                        // `_community_nav.html` desktop block
                        <div class="d-xl-flex justify-content-between d-none my-1">
                            <div class="btn-group me-lg-1">
                                {sort_buttons
                                    .into_iter()
                                    .map(|(key, label, live)| {
                                        let href_key = key.to_string();
                                        let label_key = key.to_string();
                                        let key = key.to_string();
                                        let click_key = key.clone();
                                        view! {
                                            <a
                                                href=format!("?sort={href_key}")
                                                aria-label=format!("Sort by {label_key}")
                                                rel="nofollow noindex"
                                                class=move || {
                                                    if sort.get() == key {
                                                        "btn btn-primary"
                                                    } else {
                                                        "btn btn-outline-secondary"
                                                    }
                                                }
                                                on:click=move |ev| {
                                                    if live {
                                                        ev.prevent_default();
                                                        sort.set(click_key.clone());
                                                    }
                                                }
                                            >{label}</a>
                                        }
                                    })
                                    .collect_view()}
                            </div>
                        </div>
                    }.into_any()
                })}

                // `:150-165` — the list, or the one sentence.
                {render_load(posts, move |list| {
                    if list.posts.is_empty() {
                        view! { <p>"No posts in this community yet."</p> }.into_any()
                    } else {
                        view! {
                            <div class="post_list">
                                {list.posts.into_iter().map(|post| view! { <PostCard post=post /> }).collect_view()}
                            </div>
                        }.into_any()
                    }
                })}

                // `:181-192`
                <nav aria-label="Pagination" class="mt-4" role="navigation"></nav>
            </main>

            <aside id="side_pane" class="col-12 col-lg-4 side_pane mt-3 mt-lg-0" role="complementary">
                {render_load(community, move |c| view! {
                    <CommunitySidePane
                        community=c
                        on_change=Callback::new(move |()| version.update(|v| *v += 1))
                    />
                })}
            </aside>
        </div>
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

    view! {
        // `post/post.html:62-63`: the page is a `row` whose main column is
        // `col-12 col-lg-8 main_pane` and whose right column is pyfedi's
        // `_side_pane.html` partial.
        <div class="row">
            <main class="col-12 col-lg-8 position-relative main_pane">
                {render_load(post, move |p| {
                    let pid = p.id;
                    let title = p.title.clone();
                    let page_subject = title.clone();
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
                        {page_title(move || page_subject.clone())}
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
                        <div class="alert alert-danger mt-2" role="alert">{e}</div>
                    })}

                    {render_load(comments, move |list| {
                        if list.comments.is_empty() {
                            view! {
                                // `community/community_moderate_comments.html:47` — the same
                                // sentence pyfedi prints when the thread is empty.
                                <p class="mt-4">"No comments yet."</p>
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
                    // `_side_pane.html` — one component, shared with the
                    // community page, so the card cannot drift between them.
                    render_load(community, move |c| {
                        view! {
                            <CommunitySidePane
                                community=c
                                on_change=Callback::new(move |()| version.update(|v| *v += 1))
                            />
                        }
                    })
                    .into_any()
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
        {page_title(|| "Create post".to_string())}
        // `community/add_post.html` extends `post/post_edit.html`, and both sit
        // in base.html's `div.row > main.col-12.col-lg-8.main_pane`.
        <div class="row">
            <main class="col-12 col-lg-8 position-relative main_pane">
                // `community/add_post.html:3` — the page's own heading.
                <h1 class="mt-2">"Create post"</h1>

                // `move ||`: without it this is evaluated once, while the session
                // is still resolving, and the notice stays for a signed-in user.
                {move || (!auth.is_logged_in()).then(|| view! {
                    <div class="alert alert-secondary mt-3" role="alert">
                        "You need an account to post. "
                        <A href="/login" attr:class="alert-link">"Log in"</A>
                        " or "
                        <A href="/register" attr:class="alert-link">"register"</A>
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
                            <form class="mt-4" on:submit=move |ev| submit.run(ev)>
                                // Not pyfedi's field: it has one `communities` select
                                // filled from the side pane's community picker. This
                                // instance has few communities, so the picker is a
                                // filter in front of the same select.
                                <div class="mb-3">
                                    <label class="form-label" for="community_filter">
                                        "Find a community (optional)"
                                    </label>
                                    <input
                                        class="form-control"
                                        id="community_filter"
                                        name="community_filter"
                                        type="text"
                                        placeholder="type part of a name…"
                                        prop:value=move || search.get()
                                        on:input=move |ev| search.set(event_target_value(&ev))
                                    />
                                    <small class="field_hint">"Filters the list below."</small>
                                </div>
                                // `post_edit.html` `render_field(form.communities)` —
                                // bootstrap5 renders `div.mb-3 > label.form-label` +
                                // `select.form-control.form-select`.
                                <div class="mb-3 required">
                                    <label class="form-label" for="communities">"Community"</label>
                                    <select
                                        class="form-control form-select"
                                        id="communities"
                                        name="communities"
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
                                            <div class="text-danger small mt-1">
                                                {format!("No community matches \"{q}\".")}
                                            </div>
                                        })
                                    }}
                                </div>

                                // A community's posting warning, as the alert pyfedi
                                // shows on the community page
                                // (`community/community.html`): this instance's
                                // vocabulary, not a bespoke box.
                                {move || (!warnings().is_empty()).then(|| view! {
                                    <div class="alert alert-warning" role="alert">
                                        {warnings().into_iter().map(|w| view! {
                                            <p class="mb-1">{w}</p>
                                        }).collect_view()}
                                    </div>
                                })}

                                // `post_edit.html`'s fields, one `render_field` each:
                                // `div.mb-3 > label.form-label + input.form-control`.
                                <div class="mb-3 required">
                                    <label class="form-label" for="title">"Title"</label>
                                    <input
                                        class="form-control"
                                        id="title"
                                        name="title"
                                        type="text"
                                        prop:value=move || title.get()
                                        on:input=move |ev| title.set(event_target_value(&ev))
                                    />
                                </div>
                                <div class="mb-3">
                                    <label class="form-label" for="body">"Body"</label>
                                    <textarea
                                        class="form-control"
                                        id="body"
                                        name="body"
                                        rows="6"
                                        prop:value=move || body.get()
                                        on:input=move |ev| body.set(event_target_value(&ev))
                                    ></textarea>
                                </div>
                                <div class="mb-3">
                                    <label class="form-label" for="link_url">"URL"</label>
                                    <input
                                        class="form-control"
                                        id="link_url"
                                        name="link_url"
                                        type="text"
                                        placeholder="https://…"
                                        prop:value=move || url.get()
                                        on:input=move |ev| url.set(event_target_value(&ev))
                                    />
                                </div>
                                <div class="mb-3">
                                    <label class="form-label" for="tags">"Tags"</label>
                                    <input
                                        class="form-control"
                                        id="tags"
                                        name="tags"
                                        type="text"
                                        placeholder="space separated, # optional"
                                        prop:value=move || tags.get()
                                        on:input=move |ev| tags.set(event_target_value(&ev))
                                    />
                                    <small class="field_hint">
                                        "Pre-filled with this community's default hashtag; replace it with your own."
                                    </small>
                                </div>

                                // `post_edit.html:319` — `fieldset#post_more_options`
                                // carries the switches, NSFW among them.
                                <fieldset id="post_more_options" class="mt-4 mb-4 coolfieldset collapsed">
                                    <legend class="w-auto">"More options"</legend>
                                    <div class="mb-3 form-check">
                                        <input
                                            type="checkbox"
                                            class="form-check-input"
                                            id="nsfw"
                                            name="nsfw"
                                            prop:checked=move || nsfw.get()
                                            on:change=move |ev| nsfw.set(event_target_checked(&ev))
                                        />
                                        <label class="form-check-label" for="nsfw">
                                            "Not safe for work"
                                        </label>
                                    </div>
                                </fieldset>

                                {move || error.get().map(|e| view! {
                                    <div class="alert alert-danger" role="alert">{e}</div>
                                })}

                                // `{{ render_field(form.submit) }}`.
                                <div class="mb-3">
                                    <input
                                        class="btn btn-primary"
                                        id="submit"
                                        name="submit"
                                        type="submit"
                                        value="Create post"
                                        disabled=move || busy.get()
                                    />
                                </div>
                            </form>
                        }.into_any()
                    }
                })}
            </main>
        </div>
    }
}

// ─────────────────────────── auth ───────────────────────────


/// pyfedi's `.password-container`: the input plus the two eye links that toggle
/// it (`auth/login.html:19-23`, rendered as `.hidePassword`/`.showPassword`
/// anchors around `/static/images/eye-password-*.svg`). The stylesheet hides the
/// links' text and sizes the images; the behaviour is `static/js/piefed.js`,
/// which swaps `type` between password and text.
fn password_input(
    id: &'static str,
    label: &'static str,
    autocomplete: &'static str,
    value: RwSignal<String>,
    reveal: RwSignal<bool>,
) -> impl IntoView {
    view! {
        <div class="password-container">
            <div class="mb-3 required">
                <label class="form-label" for=id>{label}</label>
                <input
                    class="form-control"
                    id=id
                    maxlength="129"
                    minlength="8"
                    name=id
                    required
                    title="Minimum length 8, maximum 128"
                    type=move || if reveal.get() { "text" } else { "password" }
                    autocomplete=autocomplete
                    prop:value=move || value.get()
                    on:input=move |ev| value.set(event_target_value(&ev))
                />
            </div>
            <a
                href="#"
                class="hidePassword"
                title="Show password"
                style=move || if reveal.get() { "display: none;" } else { "" }
                on:click=move |ev| {
                    ev.prevent_default();
                    reveal.set(true);
                }
            >
                <img src="/static/images/eye-password-show.svg" alt="Show password" />
            </a>
            <a
                href="#"
                class="showPassword"
                title="Hide password"
                style=move || if reveal.get() { "" } else { "display: none;" }
                on:click=move |ev| {
                    ev.prevent_default();
                    reveal.set(false);
                }
            >
                <img src="/static/images/eye-password-hide.svg" alt="Hide password" />
            </a>
        </div>
    }
}

#[component]
pub fn Login() -> impl IntoView {
    let auth = state::auth();
    let navigate = use_navigate();
    let username = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    let reveal = RwSignal::new(false);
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
        {page_title(|| "Log in".to_string())}
        // `auth/login.html:11-16`
        <div class="row">
            <div class="col col-login mx-auto">
                <div class="card mt-5">
                    <div class="card-body p-6">
                        <h1 class="card-title text-center">"Log in"</h1>
                        <form method="post" on:submit=submit>
                            // `:17` is `form.csrf_token()`; this API authenticates
                            // with a bearer token and issues no CSRF token.
                            <div class="mb-3 required">
                                <label class="form-label" for="user_name">"User name"</label>
                                <input
                                    autocomplete="username"
                                    autofocus
                                    class="form-control"
                                    id="user_name"
                                    name="user_name"
                                    placeholder="or email"
                                    required
                                    type="text"
                                    prop:value=move || username.get()
                                    on:input=move |ev| username.set(event_target_value(&ev))
                                />
                            </div>
                            {password_input(
                                "password",
                                "Password",
                                "current-password",
                                password,
                                reveal,
                            )}
                            // `:24` is `form.low_bandwidth_mode`; it is a per-session
                            // rendering preference on the Python side and this port
                            // has no such setting, so the checkbox is rendered and
                            // disabled rather than saved and ignored.
                            <div class="mb-3 form-check">
                                <input
                                    class="form-check-input"
                                    id="low_bandwidth_mode"
                                    name="low_bandwidth_mode"
                                    type="checkbox"
                                    value="y"
                                    disabled
                                />
                                <label class="form-check-label" for="low_bandwidth_mode">
                                    "Low bandwidth mode"
                                </label>
                            </div>
                            // `:25` is a hidden timezone field the page fills from
                            // the browser; `RegisterRequest`/`LoginRequest` carry no
                            // timezone, so it is not sent.
                            <input
                                class="btn btn-primary btn-md"
                                id="submit"
                                name="submit"
                                type="submit"
                                value=move || if busy.get() { "Logging in…" } else { "Log In" }
                                disabled=move || busy.get()
                            />
                        </form>
                        {move || error.get().map(|e| view! {
                            <div class="alert alert-danger mt-3" role="alert">{e}</div>
                        })}
                        // `:28-31` — the passkey button needs WebAuthn enrolment,
                        // which this port does not have.
                        <hr />
                        <p class="text-center">
                            <button
                                class="btn btn-outline-primary mt-4 mb-3"
                                id="log_in_with_passkey"
                                disabled
                                title="Passkeys are not available on this instance yet"
                            >"Log in with a passkey"</button>
                        </p>
                        // `:32-54` are the OAuth branches; this instance configures
                        // none of them, so `google_oauth` etc. are false and the
                        // template emits nothing for them either.
                        <hr />
                        <p>
                            "New User? "
                            <a href="/register">"Register new account"</a>
                        </p>
                        <p class="mb-0">
                            "Forgot Your Password? "
                            <a href="/reset_password">"Reset it"</a>
                        </p>
                    </div>
                </div>
            </div>
        </div>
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
    let password2 = RwSignal::new(String::new());
    let reveal = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);

    // `auth/register.html:14` — `site.registration_mode != 'Closed'` decides
    // whether the form or the closed notice renders.
    let registration_mode = move || {
        site.and_then(|s| s.load.get())
            .and_then(|l| l.ok())
            .map(|s| s.site.registration_mode)
            .unwrap_or_else(|| "open".to_string())
    };

    // A `Callback`, not a closure: the two branches of `:14`/`:73` each need it,
    // and `on:submit` takes its handler by value.
    let submit = Callback::new(move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if busy.get_untracked() {
            return;
        }
        // `:48` is `password2`; pyfedi's form rejects a mismatch before the
        // server sees it, and so does this one.
        if password.get_untracked() != password2.get_untracked() {
            error.set(Some("The two passwords do not match.".to_string()));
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
    });

    view! {
        {page_title(|| "Create new account".to_string())}
        // `:10-13`
        <div class="row">
            <div class="col col-login mx-auto">
                <div class="card mt-5">
                    <div class="card-body p-6" id="registration_form">
                        {move || {
                            if registration_mode() == "closed" {
                                // `:73-81`
                                view! {
                                    <p>"Registration is closed. Only admins can create accounts."</p>
                                    <p>
                                        "If you would like to sign up, ask an admin of this instance to create your account."
                                    </p>
                                }.into_any()
                            } else {
                                view! {
                                    <h1 class="card-title text-center">"Create new account"</h1>
                                    <p class="text-center">"or use a username and password:"</p>
                                    <form method="post" on:submit=move |ev| submit.run(ev)>
                                        <div class="mb-3 required">
                                            <label class="form-label" for="user_name">"User name"</label>
                                            <input
                                                autocomplete="username"
                                                autofocus
                                                class="form-control"
                                                id="user_name"
                                                name="user_name"
                                                required
                                                type="text"
                                                prop:value=move || username.get()
                                                on:input=move |ev| username.set(event_target_value(&ev))
                                            />
                                        </div>
                                        <div class="mb-3 required">
                                            <label class="form-label" for="email">"Email"</label>
                                            <input
                                                class="form-control"
                                                id="email"
                                                name="email"
                                                required
                                                type="email"
                                                prop:value=move || email.get()
                                                on:input=move |ev| email.set(event_target_value(&ev))
                                            />
                                        </div>
                                        {password_input(
                                            "password",
                                            "Password",
                                            "new-password",
                                            password,
                                            reveal,
                                        )}
                                        <div class="mb-3 required">
                                            <label class="form-label" for="password2">"Repeat password"</label>
                                            <input
                                                class="form-control"
                                                id="password2"
                                                maxlength="129"
                                                minlength="8"
                                                name="password2"
                                                required
                                                type="password"
                                                autocomplete="new-password"
                                                prop:value=move || password2.get()
                                                on:input=move |ev| password2.set(event_target_value(&ev))
                                            />
                                        </div>
                                        <input
                                            class="btn btn-primary btn-md"
                                            id="submit"
                                            name="submit"
                                            type="submit"
                                            value=move || if busy.get() { "Registering…" } else { "Register" }
                                            disabled=move || busy.get()
                                        />
                                    </form>
                                    <hr />
                                    <p>
                                        "Already have an account? "
                                        <a href="/login">"Log in"</a>
                                    </p>
                                }.into_any()
                            }
                        }}
                        {move || error.get().map(|e| view! {
                            <div class="alert alert-danger mt-3" role="alert">{e}</div>
                        })}
                    </div>
                </div>
            </div>
        </div>
    }
}


#[component]
pub fn Tags() -> impl IntoView {
    let tags = state::loader(|| (), |_| async { api::fetch_tags().await });

    view! {
        {page_title(|| "Tags".to_string())}
        // `tag/tag_cloud.html:10-19` — the page frame and heading, and `:53-70`
        // — the Tag List tab's table. The Tag Cloud tab is not ported: it is a
        // 3D canvas built by `static/js/tag_cloud.js` from a co-occurrence
        // matrix the API does not publish.
        <div class="row">
            <main class="col-12 col-lg-8 position-relative main_pane">
                <h1 class="mt-2">"Tags"</h1>
                {render_load(tags, move |list| {
                    if list.tags.is_empty() {
                        // `tag/tag_cloud.html:138-140`.
                        view! { <p class="mt-4">"There are no tags to display"</p> }.into_any()
                    } else {
                        let total = list.total;
                        view! {
                            // `tag/tag_cloud.html:53` wraps the list in
                            // `table-responsive-sm` with `pt-4`; the `-md` variant
                            // was this port's own spelling and left the reference's
                            // token absent.
                            <div class="table-responsive-sm pt-4 mt-4">
                                <table class="tags_table table table-striped table-hover text-center">
                                    <caption class="visually-hidden">"Tags"</caption>
                                    <thead>
                                        <tr>
                                            <th>"Tag"</th>
                                            <th>"Number of Posts"</th>
                                        </tr>
                                    </thead>
                                    <tbody>
                                        {list.tags.into_iter().map(|tag| {
                                            let href = format!("/tags/{}", tag.name);
                                            view! {
                                                <tr>
                                                    <td>
                                                        <A href=href>{format!("#{}", tag.name)}</A>
                                                    </td>
                                                    <td>{tag.post_count}</td>
                                                </tr>
                                            }
                                        }).collect_view()}
                                    </tbody>
                                </table>
                                <p class="mt-4 text-muted">{format!("{total} tags")}</p>
                            </div>
                        }.into_any()
                    }
                })}
            </main>
        </div>
    }
}

/// One tag's page: the same listing as the feed, filtered to the posts that
/// carry it, rendered with the same card.
#[component]
pub fn TagPage() -> impl IntoView {
    let params = use_params_map();
    let name = move || params.read().get("name").unwrap_or_default();
    // `tag/tag.html` has no sort control: the list is whatever `show_tag`'s
    // default ordering returns (`app/tag/routes.py:27`).
    let posts = state::loader(
        move || name(),
        move |n| async move { api::fetch_tag_posts(&n, "hot").await },
    );

    view! {
        {page_title(move || name())}
        // `tag/tag.html:10-11`
        <div class="row">
            <main class="col-12 col-lg-8 position-relative main_pane">
                // `:12-20`
                <nav id="breadcrumb_nav" aria-label="Breadcrumbs">
                    <ol class="breadcrumb">
                        <li class="breadcrumb-item"><a href="/">"Home"</a></li>
                        <li class="breadcrumb-item"><a href="/tags">"Tags"</a></li>
                        <li class="breadcrumb-item active" aria-current="page">{move || name()}</li>
                    </ol>
                </nav>
                <h1 class="mt-2">{move || name()}</h1>

                // `:21-27`
                <div class="post_list">
                    {render_load(posts, move |list| {
                        if list.posts.is_empty() {
                            view! { <p>"No posts in this tag yet."</p> }.into_any()
                        } else {
                            view! {
                                {list.posts.into_iter().map(|post| view! { <PostCard post=post /> }).collect_view()}
                            }.into_any()
                        }
                    })}
                </div>

                // `:29-40`
                <nav aria-label="Pagination" class="mt-4" role="navigation"></nav>
            </main>

            // `:43-91`. pyfedi's anonymous side pane here is the RSS card; this
            // port has no tag feed (`backend/src/tag.rs` wires no `/rss`), so the
            // pane is present and empty rather than linking to a 404.
            <aside id="side_pane" class="col-12 col-lg-4 side_pane" role="complementary"></aside>
        </div>
    }
}

// ─────────────────────────── about / 404 ───────────────────────────

#[component]
pub fn About() -> impl IntoView {
    let site = use_context::<Site>();
    let counts = state::loader(|| (), |_| async { api::instance_counts().await });
    // `templates/about.html` — a prose page, not a table of fields. What this
    // instance serves decides which sentences it can print. Upstream also states
    // the creation date, the monthly-active users, the number of source domains
    // and a contact address; `/api/alpha/site` publishes none of those four, and
    // a made-up number here would be a lie on a page whose whole job is to
    // describe the instance truthfully, so those clauses are absent.
    view! {
        {page_title(|| "About".to_string())}
        <div class="row">
            <main class="col-12 col-lg-8 position-relative main_pane">
                {move || site.and_then(|s| s.load.get()).and_then(|l| l.ok()).map(|s| {
                    let name = s.site.name.clone();
                    let description = s.site.description.clone();
                    let admins: Vec<String> = s.admins.iter().map(|a| a.name.clone()).collect();
                    view! {
                        // `about.html:10`.
                        <h1 class="mt-2">{format!("About {name}")}</h1>
                        // `about.html:11-18`, the clauses this instance can
                        // answer: how many accounts, how many communities, how
                        // many posts.
                        <p>
                            "This site is a "
                            <a href="https://join.piefed.social/">"PieFed"</a>
                            " instance. "
                            {move || counts.get().and_then(|c| c.ok()).map(|c| view! {
                                <>
                                    {format!("It is home to {} users. In {} communities we discussed {} posts.", c.users, c.communities, c.posts)}
                                </>
                            })}
                        </p>
                        // `about.html:19-20`.
                        <h2>"Team"</h2>
                        <p>
                            "This instance is administered by "
                            {admins.into_iter().map(|a| {
                                let href = format!("/u/{a}");
                                view! { <a href=href>{a}</a> }
                            }).collect_view()}
                            "."
                        </p>
                        // `about.html:31-32` — "About Us" is the site description,
                        // shown only when there is one.
                        {(!description.trim().is_empty()).then(|| view! {
                            <>
                                <h2>"About Us"</h2>
                                <p>{description}</p>
                            </>
                        })}
                        // The footer that used to sit here (`/api/alpha/site`,
                        // `/api/v3/site`, the version, the registration mode) is
                        // not pyfedi's about page; it lives on the API and in
                        // `/api/alpha/site`, where a reader who wants it can go.
                        <p class="mt-4"><small class="text-muted">{format!("piefed-rs {}", s.version.clone())}</small></p>
                    }
                })}
            </main>
        </div>
    }
}

/// `templates/statistics.html` — the estate-wide instance table: who is alive,
/// how many locals each one has active this month, and on what software.
///
/// Every class and every cell's formatting comes from that template:
/// `h1` with no class (`:8`), the `mb-3 d-flex gap-3 align-items-center` form
/// (`:9`) whose `<select>` carries `submit_on_change` (`:10`) and whose options
/// are *capitalised* while the query string is lowercased (`:12-18`), the
/// `table-responsive-md mt-4` wrapper that also holds the empty message
/// (`:22-50`), `numberformat` on the count (`:39`), `localize_datetime` on
/// "Last seen" (`:40`), `| lower` on software (`:41`) and `shorten(15)` on the
/// version (`:42`).
#[component]
pub fn Statistics() -> impl IntoView {
    let params = use_query_map();
    // `main/routes.py:1322-1325`: the title is built from the raw argument, so
    // the heading echoes what was submitted, not its lowercased form.
    let heading = RwSignal::new(
        params.with_untracked(|p| p.get("software")).unwrap_or_default(),
    );
    let page = RwSignal::new(
        params
            .with_untracked(|p| p.get("page").and_then(|v| v.parse::<i64>().ok()))
            .unwrap_or(1),
    );
    let page_load = state::loader(
        move || (heading.get().to_lowercase(), page.get()),
        move |(sw, p): (String, i64)| async move { api::fetch_statistics(Some(&sw), p).await },
    );

    let title = move || {
        let sw = heading.get();
        if sw.is_empty() {
            "Statistics".to_string()
        } else {
            format!("Statistics for {sw}")
        }
    };

    view! {
        {page_title(move || title())}
        <div class="row">
            <main class="col-12 col-lg-8 position-relative main_pane">
                <h1>{title}</h1>

                // `:9-21`. The values are the template's, capitalised as written
                // there — "Peertube", not "PeerTube", which is the label's job.
                <form method="get" class="mb-3 d-flex gap-3 align-items-center">
                    <select
                        name="software"
                        aria-label="Software"
                        class="form-select submit_on_change"
                        on:change=move |ev| {
                            heading.set(event_target_value(&ev));
                            page.set(1);
                        }
                    >
                        <option value="" selected=move || heading.get().is_empty()>
                            "All software"
                        </option>
                        {[
                            ("PieFed", "PieFed"),
                            ("Lemmy", "Lemmy"),
                            ("Mbin", "Mbin"),
                            ("Mastodon", "Mastodon"),
                            ("Pixelfed", "Pixelfed"),
                            ("Peertube", "PeerTube"),
                            ("NodeBB", "NodeBB"),
                        ]
                            .into_iter()
                            .map(|(value, label)| {
                                let chosen = value.to_lowercase();
                                view! {
                                    <option
                                        value=value
                                        selected=move || heading.get().to_lowercase() == chosen
                                    >
                                        {label}
                                    </option>
                                }
                            })
                            .collect_view()}
                    </select>
                    <input type="submit" name="submit_form" value="Search" class="btn btn-primary" />
                </form>

                {move || render_load(page_load, move |list| {
                    // `:22` — one wrapper for both branches, as in the template.
                    let body = if list.instances.is_empty() {
                        // `:47-49`.
                        view! { <p>"There are no instances to show."</p> }.into_any()
                    } else {
                        view! {
                            <table class="table table-responsive">
                                <thead>
                                    <tr>
                                        <th>"Instance"</th>
                                        <th>"Monthly active users"</th>
                                        <th>"Last seen"</th>
                                        <th>"Software"</th>
                                        <th>"Version"</th>
                                    </tr>
                                </thead>
                                <tbody>
                                    {list.instances.into_iter().map(|i| {
                                        // `:37-38` — the domain links to this
                                        // instance's page for it; the second link
                                        // opens the site itself.
                                        let instance_href = format!("/instance/{}", i.domain);
                                        let external = format!("https://{}", i.domain);
                                        // `:40` — a missing `last_seen` renders
                                        // empty rather than inventing a phrase.
                                        let seen = i
                                            .last_seen
                                            .as_deref()
                                            .map(api::diff_for_humans)
                                            .unwrap_or_default();
                                        let software = i
                                            .software
                                            .as_deref()
                                            .map(str::to_lowercase)
                                            .unwrap_or_default();
                                        let version = i
                                            .version
                                            .as_deref()
                                            .map(|v| api::shorten(v, 15))
                                            .unwrap_or_default();
                                        view! {
                                            <tr>
                                                <td>
                                                    <a
                                                        href=instance_href
                                                        rel="ugc noopener nofollow noindex noreferrer"
                                                    >
                                                        {i.domain.clone()}
                                                    </a>
                                                    " "
                                                    <a
                                                        href=external
                                                        rel="noopener nofollow noindex noreferrer"
                                                    >
                                                        <span class="fe fe-external"></span>
                                                    </a>
                                                </td>
                                                <td>{api::number_format(i.active_1mo.unwrap_or(0) as i64)}</td>
                                                <td>{seen}</td>
                                                <td>{software}</td>
                                                <td>{version}</td>
                                            </tr>
                                        }
                                    }).collect_view()}
                                </tbody>
                            </table>
                        }.into_any()
                    };
                    view! { <div class="table-responsive-md mt-4">{body}</div> }.into_any()
                })}

                // `:51-62`. The reference's own links point at `/modlog`
                // (`main/routes.py:1347-1348` calls `url_for('main.modlog')`,
                // which is an upstream bug); these point at this page with the
                // same two arguments, `page` and `software`, which is what the
                // template's `prev_url`/`next_url` are meant to be.
                <nav aria-label="Pagination" class="mt-4" role="navigation">
                    {move || {
                        let p = page.get();
                        let sw = heading.get().to_lowercase();
                        let mut items = Vec::new();
                        let list = page_load.get();
                        let pages = list
                            .as_ref()
                            .and_then(|r| r.as_ref().ok())
                            .map(|l| (l.total + l.per_page - 1) / l.per_page.max(1))
                            .unwrap_or(1);
                        if p > 1 {
                            items.push(view! {
                                <a
                                    href=format!("/statistics?page={}&software={}", p - 1, sw)
                                    class="btn btn-primary"
                                    rel="nofollow"
                                >
                                    <span aria-hidden="true">"←"</span>
                                    " Previous page"
                                </a>
                            }.into_any());
                        }
                        if p < pages {
                            items.push(view! {
                                <a
                                    href=format!("/statistics?page={}&software={}", p + 1, sw)
                                    class="btn btn-primary"
                                    rel="nofollow"
                                >
                                    "Next page "
                                    <span aria-hidden="true">"→"</span>
                                </a>
                            }.into_any());
                        }
                        items
                    }}
                </nav>
            </main>
        </div>
    }
}

#[component]
pub fn NotFound() -> impl IntoView {
    view! {
        {page_title(|| "Not found".to_string())}
        // `errors/404.html:1-4` — two sentences, no custom card.
        <div class="row">
            <main class="col-12 col-lg-8 position-relative main_pane">
                // pyfedi's `errors/404.html` says "Oops, something is broken!" — a 404 describing itself as a crash. It
                // cost a reader a support ticket and made every missing route look like a failure of the instance, so this
                // port says what happened. (Found by polaris-qa 2026-11-15: /search and /reset_password were linked in the
                // header and answered with this page at 200.)
                <p>"Not found."</p>
                <p>"The page your browser tried to load does not exist."</p>
                <p><A href="/">"Back to the feed"</A></p>
            </main>
        </div>
    }
}

// ─────────────────────────── one person ───────────────────────────

/// `/u/{name}` — the profile every author byline points at.
///
/// The header linked `/search` and nothing answered it. pyfedi's own page searches posts, comments and communities
/// through one form; this port's API offers `communities?search=` and nothing else, so the page searches communities and
/// says which — a form that promised three kinds of result and returned one would be the same defect wearing a label.
#[component]
pub fn SearchPage() -> impl IntoView {
    /// Read one key out of `location.search`, so `/search?q=linux` opens answering and a reload keeps the answer.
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

    let q = RwSignal::new(from_query("q").or_else(|| from_query("search")).unwrap_or_default());
    // WHAT WAS ASKED, not what is typed: the loader keys on this, so typing does not fire a request per keystroke.
    let asked = RwSignal::new(q.get_untracked().trim().to_string());

    let results = state::loader(
        move || asked.get(),
        move |query| async move { api::search_communities(&query).await },
    );

    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        asked.set(q.get_untracked().trim().to_string());
    };

    view! {
        {page_title(|| "Search".to_string())}
        <div class="row">
            <main class="col-12 col-lg-8 position-relative main_pane">
                <h1 class="mt-2">"Search"</h1>
                <form method="get" action="/search" on:submit=submit>
                    <div class="row align-items-center">
                        <div class="col px-2">
                            <label for="search_text">"Search communities:"<br /></label>
                            <input
                                id="search_text"
                                class="form-control"
                                type="search"
                                name="q"
                                prop:value=move || q.get()
                                on:input=move |ev| q.set(event_target_value(&ev))
                            />
                        </div>
                        <div class="col-auto align-self-end ps-2">
                            <button type="submit" class="btn btn-primary">"Search"</button>
                        </div>
                    </div>
                </form>
                <hr />
                {render_load(results, move |l| {
                    if asked.get_untracked().trim().is_empty() {
                        return view! { <p class="mt-4">"Type a name to find a community."</p> }.into_any();
                    }
                    if l.communities.is_empty() {
                        return view! { <p class="mt-4">"No communities match your search."</p> }.into_any();
                    }
                    let rows = l.communities;
                    view! {
                        <ul class="list-unstyled">
                            {rows
                                .into_iter()
                                .map(|c| {
                                    let href = format!("/c/{}", c.name);
                                    let meta = format!("{} · {} posts", c.name, c.post_count);
                                    view! {
                                        <li class="mb-2">
                                            <a href=href>{c.title.clone()}</a>
                                            <span class="text-muted small">" " {meta}</span>
                                        </li>
                                    }
                                })
                                .collect_view()}
                        </ul>
                    }
                        .into_any()
                })}
            </main>
        </div>
    }
}

/// The login page offered "Reset it" and `/reset_password` fell through to the 404 — the same defect as `/search`, on a page
/// a locked-out reader is the one who needs. There is no reset-mail path in this backend yet, so the page says so instead of
/// pretending to send mail, and names what actually works.
#[component]
pub fn ResetPasswordPage() -> impl IntoView {
    view! {
        {page_title(|| "Reset your password".to_string())}
        <div class="row">
            <main class="col-12 col-lg-8 position-relative main_pane">
                <h1 class="mt-2">"Reset your password"</h1>
                <p>"This instance does not send password-reset mail yet, so there is no form to fill in here."</p>
                <p>
                    "An administrator can set a new password for your account. Ask them, then sign in and change it from your
                    settings."
                </p>
                <p>
                    <A href="/login">"Back to log in"</A>
                </p>
            </main>
        </div>
    }
}

/// The route did not exist. Four components linked to it, the SPA fell through to `NotFound`, and because the shell answers
/// every path with 200 the page looked like a crash rather than a miss (`briefs/qa-piefed-error-state.md`).
#[component]
pub fn UserPage() -> impl IntoView {
    let params = use_params_map();
    let name = move || params.read().get("name").unwrap_or_default();

    let person = state::loader(
        move || name(),
        move |n| async move { api::person(&n).await },
    );
    let handle = move || name();
    let posts = state::loader(
        move || handle(),
        move |n| async move { api::posts_by_user(&n, "new").await },
    );

    view! {
        <div class="row">
            <main class="col-12 col-lg-8 position-relative main_pane">
                {render_load(person, move |u| {
                    let p = u.person_view.person.clone();
                    let shown = p.title.clone().filter(|t| !t.trim().is_empty()).unwrap_or_else(|| p.user_name.clone());
                    // A remote account's actor is its address; the domain is what tells a reader it is not local.
                    let domain = p.actor_id.clone()
                        .and_then(|a| a.split("://").nth(1).map(|s| s.to_string()))
                        .and_then(|s| s.split('/').next().map(|s| s.to_string()));
                    let page_subject = shown.clone();
                    view! {
                        {page_title(move || page_subject.clone())}
                        <nav id="breadcrumb_nav" aria-label="Breadcrumbs">
                            <ol class="breadcrumb">
                                <li class="breadcrumb-item"><a href="/">"Home"</a></li>
                                <li class="breadcrumb-item active" aria-current="page">{shown.clone()}</li>
                            </ol>
                        </nav>
                        <h1 class="mt-2">
                            {shown}
                            {p.bot.then(|| view! { <span class="warning_badge">"bot"</span> })}
                            {p.banned.then(|| view! { <span class="warning_badge nsfw" title="Banned">"banned"</span> })}
                        </h1>
                        <p class="text-muted">
                            {match (p.local, domain) {
                                (false, Some(d)) => format!("@{}@{}", p.user_name, d),
                                _ => format!("/u/{}", p.user_name),
                            }}
                        </p>
                        {p.about.clone().filter(|a| !a.trim().is_empty()).map(|a| view! { <p>{a}</p> })}
                        {p.deleted.then(|| view! { <p class="text-muted">"This account has been deleted."</p> })}

                        <h2 class="mt-4">"Posts"</h2>
                        {render_load(posts, move |list| {
                            if list.posts.is_empty() {
                                view! { <p>"No posts yet."</p> }.into_any()
                            } else {
                                view! {
                                    <ul class="post_list list-unstyled">
                                        {list.posts.into_iter().map(|post| {
                                            let href = format!("/post/{}", post.id);
                                            let title = if post.title.trim().is_empty() { "(untitled)".to_string() } else { post.title.clone() };
                                            view! {
                                                <li class="mb-2">
                                                    <a href=href>{title}</a>
                                                    {post.community_name.map(|c| view! {
                                                        <span class="text-muted">" in " <a href=format!("/c/{c}")>{c.clone()}</a></span>
                                                    })}
                                                </li>
                                            }
                                        }).collect_view()}
                                    </ul>
                                }.into_any()
                            }
                        })}
                    }.into_any()
                })}
            </main>
            <aside id="side_pane" class="col-12 col-lg-4 side_pane mt-3 mt-lg-0" role="complementary"></aside>
        </div>
    }
}
