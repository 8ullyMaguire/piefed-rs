use leptos::prelude::*;
use leptos_meta::*;
use leptos_router::*;

#[component]
pub fn App() -> impl IntoView {
    view! {
        <Html lang="en" />
        <Head>
            <title>"PieFed-RS"</title>
            <meta charset="UTF-8" />
            <meta name="viewport" content="width=device-width, initial-scale=1.0" />
        </Head>
        <Router>
            <main>
                <Routes>
                    <Route path=|| "/" view=HomePage />
                    <Route path=|| "/about" view=AboutPage />
                    <Route path=|| "/*any" view=NotFound />
                </Routes>
            </main>
        </Router>
    }
}

#[component]
fn HomePage() -> impl IntoView {
    let (count, set_count) = signal(0);

    view! {
        <div class="container mx-auto p-8">
            <h1 class="text-4xl font-bold mb-4">"Welcome to PieFed-RS"</h1>
            <p class="text-lg mb-4">"A federated community platform built with Rust and Leptos"</p>
            <p class="text-gray-600 mb-4">"Version: 0.1.0"</p>
            <button
                class="bg-blue-500 hover:bg-blue-700 text-white font-bold py-2 px-4 rounded"
                on:click=move |_| set_count.update(|n| *n += 1)
            >
                "Clicks: " {count}
            </button>
        </div>
    }
}

#[component]
fn AboutPage() -> impl IntoView {
    view! {
        <div class="container mx-auto p-8">
            <h1 class="text-4xl font-bold mb-4">"About PieFed-RS"</h1>
            <p class="text-lg">"A Rust port of PieFed using Axum backend and Leptos frontend."</p>
        </div>
    }
}

#[component]
fn NotFound() -> impl IntoView {
    view! {
        <div class="container mx-auto p-8">
            <h1 class="text-4xl font-bold mb-4">"404 - Not Found"</h1>
            <a href="/" class="text-blue-500 hover:underline">"Go Home"</a>
        </div>
    }
}
