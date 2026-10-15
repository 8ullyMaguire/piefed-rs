mod api;
mod app;
mod components;
mod pages;
mod state;

use app::*;
use wasm_bindgen::JsCast;

fn main() {
    console_error_panic_hook::set_once();
    // This module is loaded by `frontend/dist/index.html`, which *calls* its
    // default export: wasm-bindgen's `--target web` output exports its
    // initialiser and never runs it. Without that call nothing mounts — the
    // failure that shipped a blank page.
    // The shell declares `<main id="root">` for the app, and `mount_to_body`
    // appends a *sibling* of it -- so the app rendered while `#root` stayed
    // empty, and with it every `main` landmark a screen reader looks for. Mount
    // into the element instead. `mount_to` takes an `HtmlElement`, so the
    // lookup is converted (the conversions are why this was left as a follow-up).
    //
    // If the element is missing the app still renders, into `<body>` as before,
    // and says so in the console: panicking here would be a blank page from a
    // cause that looks nothing like its cause, and the missing element is
    // observable better than it is fatal.
    let root = web_sys::window()
        .and_then(|window| window.document())
        .and_then(|document| document.get_element_by_id("root"))
        .and_then(|element| element.dyn_into::<web_sys::HtmlElement>().ok());
    match root {
        Some(element) => {
            // The handle must outlive this function, and NOTHING may drop it: in
            // leptos 0.8 `mount_to` returns an `UnmountHandle`, and dropping it
            // unmounts the app. Binding it to `_unmount` looked harmless and
            // rendered *nothing* -- the app's effects still ran, so the page
            // issued its API calls (site, posts) and put nothing in the DOM.
            // `mount_to_body` returns `()` precisely because it leaks the handle
            // for you; this is the same thing, said out loud, for a mount that
            // lives as long as the page does.
            std::mem::forget(leptos::mount::mount_to(element, App));
        }
        None => {
            leptos::logging::warn!(
                "the shell has no <main id=\"root\">; mounting to <body>, so the app renders \
                 outside the document's main landmark"
            );
            leptos::mount::mount_to_body(App);
        }
    }
}
