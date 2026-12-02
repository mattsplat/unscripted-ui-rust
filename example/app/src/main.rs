//! The example's server. Run it from this directory, after building the wasm:
//!
//! ```sh
//! ../../scripts/build-wasm.sh ../components public/app.wasm
//! cargo run
//! ```

use std::process::ExitCode;
use std::sync::atomic::Ordering;

use components::{Chat, Counter, Stats, server};
use laravel::prelude::*;
use laravel::view::View;

async fn home() -> laravel::Result<View> {
    let mut counter = Counter::default();
    counter.saved = server::COUNT.load(Ordering::Relaxed);
    let mut chat = Chat::default();
    chat.room = "lobby".into();
    chat.messages = server::history("lobby");
    Ok(view("home", ())
        .with_html("counter", unscripted_ui::render(&counter)?)
        .with_html("chat", unscripted_ui::render(&chat)?)
        .with_html("stats", unscripted_ui::render(&Stats::default())?))
}

fn main() -> ExitCode {
    Application::configure()
        .with_providers(|providers| {
            providers.add(unscripted_ui::Ui::new());
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/", home);
            });
        })
        .run()
}
