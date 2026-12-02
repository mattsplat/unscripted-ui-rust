# Installation

An app has two crates: a **components crate**, compiled twice (to WebAssembly for the browser,
and natively into the server), and the **app crate**, a Laravel for Rust app that depends on
it. This page sets up both, the page's scripts, and the WebAssembly build. The
[quickstart](quickstart.md) does the same from scratch, in fewer words.

## Requirements

- Rust 1.99 or newer, with the `wasm32-wasip1` target: `rustup target add wasm32-wasip1`.
- [Laravel for Rust](https://github.com/laravel/rust-framework) 0.1.3 or newer, with its
  `minijinja` views.
- A browser with WebAssembly. Chromium is tested; try Firefox and Safari before relying on
  them.
- Optional: [Binaryen](https://github.com/WebAssembly/binaryen)'s `wasm-opt`, which makes the
  `.wasm` smaller.

`unscripted-ui` isn't on crates.io yet: depend on its Git repository.

## The crates

A workspace with both crates is the simplest layout:

```
my-app/
├── Cargo.toml              the workspace
├── components/             compiled to wasm, and into the app
│   ├── Cargo.toml
│   ├── src/lib.rs
│   └── templates/
└── app/                    the Laravel for Rust app
    ├── Cargo.toml
    ├── .env
    ├── src/main.rs
    ├── public/             app.wasm goes here
    └── resources/views/
```

The workspace's `Cargo.toml` lists them, and sets a release profile that keeps the `.wasm`
small:

```toml
[workspace]
members = ["components", "app"]
resolver = "3"

[profile.release]
opt-level = "z"
lto = true
codegen-units = 1
panic = "abort"
strip = true
```

## The components crate

```toml
[package]
name = "components"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib", "rlib"]     # cdylib for the .wasm, rlib for the app

[dependencies]
unscripted-ui = { git = "https://github.com/mattsplat/unscripted-ui-rust" }
serde = { version = "1", features = ["derive"] }

# What only server functions and mount hooks use, such as Laravel itself: the browser build
# never sees it.
[target.'cfg(not(target_arch = "wasm32"))'.dependencies]
laravel-rust = { version = "0.1.3", default-features = false, features = ["minijinja"] }
```

Everything under `[dependencies]` is compiled for the browser too, so it has to build for
`wasm32-wasip1`. Pure-Rust crates usually do. Anything that needs the server (Laravel, a
database driver, an HTTP client, `tokio`) goes under the `cfg(not(target_arch = "wasm32"))`
table, and the code that uses it goes in `#[server]` functions, `mount` hooks, or modules marked
`#[cfg(not(target_arch = "wasm32"))]`. See
[server-only code](server-functions.md#server-only-code).

In `src/lib.rs`, list the components with `start!`:

```rust
unscripted_ui::start!(Counter, Todos, Chat);
```

`start!` is the browser build's entry point: it tells the WebAssembly which components a page
may hold. A component missing from it renders on the server, then fails in the browser with
"this page's .wasm has no component called `...`" in the console. It does nothing in the server
build, where each `#[derive(Component)]` registers itself.

## The app crate

```toml
[package]
name = "app"
version = "0.1.0"
edition = "2024"

[dependencies]
components = { path = "../components" }
unscripted-ui = { git = "https://github.com/mattsplat/unscripted-ui-rust" }
laravel-rust = { version = "0.1.3", default-features = false, features = ["minijinja"] }
```

Add the service provider, `unscripted_ui::Ui`, in `src/main.rs`:

```rust
use std::process::ExitCode;

use components::{Counter, Todos};
use laravel::prelude::*;

fn main() -> ExitCode {
    Application::configure()
        .with_providers(|providers| {
            providers.add(unscripted_ui::Ui::new());
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/counter", unscripted_ui::page::<Counter>);
                route.get("/todos", unscripted_ui::page::<Todos>);
            });
        })
        .run()
}
```

Components and `#[server]` functions register themselves when the components crate is linked
into the app, so the app has to use the crate somewhere. A route for one of its components does
that.

The provider adds:

| | |
|---|---|
| `POST /unscripted/call` | Runs a `#[server]` function: `{"id", "call", "args"}` answers `{"id", "ok"}` or `{"id", "err"}` |
| `POST /unscripted/changes` | Polling: which [live update](live-updates.md) topics changed |
| `POST /unscripted/upload` | [File uploads](file-uploads.md) |
| `GET /unscripted/socket` | The [WebSocket](websockets.md), only with `.socket()` |
| `/vendor/unscripted/ui.js`, `/vendor/unscripted/runtime/...` | The page's script and the WebAssembly runtime, served from the crate |
| `unscripted_scripts("/app.wasm")` | A template function for your layout: the three script tags |
| `component("name", {...})` | A template function for your views: a component, rendered on the server |

The routes are in the `web` middleware group, so they have sessions, auth and CSRF protection.
`ui.js` sends the CSRF token from Laravel's `XSRF-TOKEN` cookie, or from a
`<meta name="csrf-token">` tag if the page has one.

## Configuration

`Ui` is a builder. Everything has a default:

```rust
providers.add(
    unscripted_ui::Ui::new()
        .socket()                                            // one two-way WebSocket
        .poll(2000)                                          // without the socket: poll every 2 s
        .private("orders.{order}", |request, params| async move {
            let Ok(Some(user)) = request.user::<User>().await else { return false };
            Order::find(params["order"].parse().unwrap_or(0)).await.is_ok_and(|order| order.user_id == user.id)
        }),
);
```

| Method | Default | |
|---|---|---|
| `Ui::new()` | | `POST`s for server calls, and polling for `changed` |
| `.socket()` | off | Server calls, `changed` and `publish` go over one two-way WebSocket. `publish` and streaming as it happens need it. See [WebSockets](websockets.md) |
| `.poll(ms)` | `5000` | How often a page without the socket asks which topics changed, in milliseconds. Only pages with `#[on(changed = ...)]` listeners poll, and not while the tab is hidden |
| `.private(pattern, check)` | none | Topics matching `pattern` may be listened to only when `check` says so. Call it once per pattern |

The two ways to talk to the server:

| | `Ui::new()` | `Ui::new().socket()` |
|---|---|---|
| `#[server]` calls | A `POST` each | Over the socket |
| `changed(topic)` reaches pages | At their next poll | At once |
| `publish(topic, data)` | Not available | At once |
| Streamed text | With the answer | As it's sent |

### Private topics

A `.private` pattern is a topic with `{name}` segments, matched segment by segment:
`orders.{order}` matches `orders.42` but not `orders.42.items`. The check gets the request (with
its session and user) and the parameters by name (`params["order"]` is `"42"`), and returns
whether this page may listen. It runs when a page subscribes and each time it polls. The first
pattern that matches decides; topics no pattern matches are public. See
[live updates](live-updates.md) and [security](security.md).

## The layout

`unscripted_scripts` goes at the end of the body, in every layout that shows components. Give it
the URL of your components' `.wasm`:

```html
<!DOCTYPE html>
<html lang="en">
<head>
    <meta charset="utf-8">
    <title>{% block title %}My app{% endblock %}</title>
</head>
<body>
    {% block content %}{{ slot }}{% endblock %}
    {{ unscripted_scripts("/app.wasm") }}
</body>
</html>
```

It writes three script tags: `ui.js` (which wires up the page and talks to the server), your
`.wasm`, and the runtime that starts it. The runtime is
[@mtjncn/runtime](https://www.npmjs.com/package/@mtjncn/runtime), served from the crate, not a
CDN.

`{{ slot }}` is where `unscripted_ui::page::<C>` puts its component. A component's page uses the
layout named in `#[component(layout = "...")]`, `layouts.app` unless given, which is
`resources/views/layouts/app.html`. A layout can also be a view that extends another and fills
its blocks, for a page that needs its own title. See [components](components.md#putting-it-on-a-page)
for the other ways onto a page.

**Until the WebAssembly has loaded,** the page shows the server's HTML, and clicks do nothing
yet. See
[server rendering](server-rendering.md).

## Building the WebAssembly

Build the components crate for `wasm32-wasip1`, in release mode, and put the `.wasm` where the
app serves it. The repository has a script that does both, and shrinks the result with
`wasm-opt` when it's installed:

```sh
scripts/build-wasm.sh components app/public/app.wasm
```

Or by hand, from the workspace:

```sh
cargo build --release --target wasm32-wasip1 -p components
cp target/wasm32-wasip1/release/components.wasm app/public/app.wasm
```

Laravel for Rust serves the files in `public/`, so `public/app.wasm` is `/app.wasm`, the URL
you gave `unscripted_scripts`. In production, any static file server or CDN works: pass its URL
instead.

**Rebuild both after a change.** A component's template is compiled into both builds, and the
server and the browser must agree on the components, their fields and their `#[server]`
functions. After editing a component or a template, build the `.wasm` again and restart the
app. A stale `.wasm` shows up as state that won't deserialize, a component it doesn't have, or
"there's no server function called `...`".

The `.wasm` is about 300 KB gzipped for the example's six components. Serve it compressed.

## Next

Try the [quickstart](quickstart.md), or read [how it differs from Livewire](coming-from-livewire.md).
