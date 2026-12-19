use leptos::prelude::*;
use leptos_meta::*;
use leptos_router::components::*;
use leptos_router::path;

use crate::api;
use crate::components::{Footer, MobileNav, Nav, ShellDialogs};
use crate::pages::*;
use crate::state::{self, Auth, Load};

/// The instance's own identity, loaded once and shared.
///
/// The name comes from `/api/alpha/site` rather than a literal, so renaming the
/// instance is a server setting instead of a rebuild; `registration_mode` is
/// read for the same reason — the register page asks the server whether
/// registration is open instead of letting a POST fail with a 403 that reads
/// like a bug.
#[derive(Clone, Copy)]
pub struct Site {
    pub load: RwSignal<Load<api::AlphaSite>>,
    pub name: Memo<String>,
}

/// `<subject> - <instance name>`: the `<title>` one page sets for itself.
///
/// `leptos_meta` keeps a stack of `<Title>`s. The app-level `<Title>` below is
/// the bare instance name; a page's `<Title>` is pushed on top while the page
/// is mounted and popped when it unmounts, so the tab says which page it is and
/// navigating back to `/` lands on the instance name again.
///
/// Before this every address in the SPA wore the instance name, so a reader
/// with two tabs open could not tell them apart and a search engine saw one
/// title for every page (polaris-qa's duplicate-title row, 2026-12-19).
pub fn page_title(subject: impl Fn() -> String + Send + Sync + 'static) -> impl IntoView {
    let site = use_context::<Site>();
    view! {
        <Title text=move || {
            let subject = subject();
            let name = site.map(|s| s.name.get()).unwrap_or_default();
            if name.trim().is_empty() { subject } else { format!("{subject} - {name}") }
        } />
    }
}

#[component]
pub fn App() -> impl IntoView {
    provide_meta_context();
    provide_context(Auth::new());

    let site_load = state::loader(|| (), |_| async { api::site().await });
    let name = Memo::new(move |_| match site_load.get() {
        Some(Ok(site)) => site.site.name.clone(),
        _ => "PieFed-RS".to_string(),
    });
    provide_context(Site {
        load: site_load,
        name,
    });

    view! {
        <Title text=move || name.get() />
        <Router>
            // pyfedi's app shell (app/templates/base.html:159-333): the navbar,
            // then `#outer_container` — the container the skip link targets and
            // the element every pyfedi page lays its `row` out inside — then the
            // footer pinned by `mt-auto`. The wasm mounts into `<main id="root">`,
            // which is why this wrapper is a `<div>` and not a second `<main>`.
            <Nav site_name=name />
            <div id="outer_container" class="container-lg flex-shrink-0" role="main">
                <Routes fallback=|| view! { <NotFound /> }>
                    <Route path=path!("/") view=Home />
                    <Route path=path!("/communities") view=Communities />
                    <Route path=path!("/c/:name") view=CommunityPage />
                    <Route path=path!("/post/:id") view=PostPage />
                    <Route path=path!("/submit") view=Submit />
                    <Route path=path!("/login") view=Login />
                    <Route path=path!("/register") view=Register />
                    <Route path=path!("/tags") view=Tags />
                    <Route path=path!("/tags/:name") view=TagPage />
                    <Route path=path!("/about") view=About />
                    <Route path=path!("/statistics") view=Statistics />
                    // Every author byline links here (`components.rs:629`, `:1024`, `pages.rs:984`, `:1917`) and there was
                    // no route, so every one of them fell through to NotFound while the page itself answered 200.
                    <Route path=path!("/u/:name") view=UserPage />
                    // Every one of these was a link in the header or the login form with nothing behind it, so the SPA fell
                    // through to NotFound and, because nginx answers every path with 200, the page looked like a crash.
                    <Route path=path!("/search") view=SearchPage />
                    <Route path=path!("/reset_password") view=ResetPasswordPage />
                    <Route path=path!("/*any") view=NotFound />
                </Routes>
            </div>
            <Footer />
            // `base.html:341` — the phone-only bottom bar, after the footer.
            <MobileNav />
            // `base.html:354-382` — the dialogs every pyfedi page ships, idle until
            // a script opens them.
            <ShellDialogs />
        </Router>
    }
}
