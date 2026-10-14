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
    leptos::mount::mount_to_body(App);
}
