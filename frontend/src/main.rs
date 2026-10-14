mod api;
mod app;
mod components;
mod pages;
mod state;

use app::*;

fn main() {
    console_error_panic_hook::set_once();
    // This module is loaded by `frontend/dist/index.html`, which *calls* its
    // default export: wasm-bindgen's `--target web` output exports its
    // initialiser and never runs it. Without that call nothing mounts — the
    // failure that shipped a blank page.
    // The shell's `<main id="root">` is where this belongs, but `mount_to`
    // takes an `HtmlElement` and `mount_to_body` appends a *sibling* of the
    // element the shell declares — which is why the app rendered while `#root`
    // stayed empty. Mounting into `#root` needs `get_element_by_id(...)
    // .and_then(|el| el.dyn_into::<HtmlElement>().ok())`; that is a follow-up,
    // not a change to make blind, because a failure here is a blank page.
    leptos::mount::mount_to_body(App);
}
