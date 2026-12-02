<div align="center">

# unscripted-ui

**Components for [Laravel for Rust](https://github.com/laravel/rust-framework) that run in the browser.**<br>
A Rust struct and a Jinja template, compiled to WebAssembly, with `#[server]` functions over a two-way socket.

[![License: MIT](https://img.shields.io/badge/license-MIT-e5533d.svg)](LICENSE)
[![Rust 1.99+](https://img.shields.io/badge/rust-1.99%2B-1f2328.svg?logo=rust)](https://www.rust-lang.org)
[![Laravel for Rust 0.1](https://img.shields.io/badge/laravel--rust-0.1-ff2d20.svg?logo=laravel&logoColor=white)](https://github.com/laravel/rust-framework)
![Status: in progress](https://img.shields.io/badge/status-in%20progress-6b7280.svg)

</div>

> **Version 2, in progress.** Version 1 ([last commit](https://github.com/mattsplat/unscripted-ui-rust/tree/a88ebd7))
> ran components on the server, Livewire-style, and didn't work offline. Version 2 runs them in
> the browser, like the PHP package [unscripted/ui-server](https://github.com/mattsplat/unscripted-ui-server)
> does: actions work with no network, and only `#[server]` functions need the server.

---

Your components live in a crate that's compiled twice:

- **to WebAssembly, for the browser.** It holds each component's state, runs its actions and
  renders its template. Clicks and typing need no request, and keep working offline.
- **natively, for the server.** It renders the first page with the same templates, and runs the
  `#[server]` functions the browser calls.

The page and the server share **one WebSocket, in both directions**. The browser calls server
functions on it, and the server pushes to pages on it whenever it likes. When the socket is down,
calls go as a `POST`, and when the network is gone they fail with an "offline" error the
component can handle.

```rust
use serde::{Deserialize, Serialize};
use unscripted_ui::{Component, ServerError, actions, server};

unscripted_ui::start!(Counter);

#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "templates/counter.html")]
pub struct Counter {
    pub count: i64,
    pub saved: i64,
    heard: Option<i64>,
}

#[actions]
impl Counter {
    /// Runs in the browser: no request, offline too.
    pub fn increment(&mut self) {
        self.count += 1;
    }

    /// Runs in the browser, and waits for the server.
    pub async fn save(&mut self) -> Result<(), ServerError> {
        self.saved = save_count(self.count).await?;
        Ok(())
    }

    /// The server pushed to this topic: every open page hears it.
    #[on(push = "counter")]
    pub fn heard(&mut self, value: i64) {
        self.heard = Some(value);
    }
}

/// Runs on the server. The browser build calls it over the socket.
#[server]
pub async fn save_count(count: i64) -> Result<i64, ServerError> {
    unscripted_ui::publish("counter", count);
    Ok(count)
}
```

```html
<!-- templates/counter.html: one root element -->
<section>
    <p>{{ count }}</p>
    <button u-on:click="increment">+</button>
    <button u-on:click="save">Save</button> <span u-loading="save">Saving…</span>
    <p>Saved: {{ saved }}. Heard: {{ heard if heard is not none else "nothing yet" }}</p>
</section>
```

## Setting up an app

1. **A components crate**, built both ways:

   ```toml
   [lib]
   crate-type = ["cdylib", "rlib"]

   [dependencies]
   unscripted-ui = { git = "https://github.com/mattsplat/unscripted-ui-rust" }
   serde = { version = "1", features = ["derive"] }

   # What only #[server] functions use, such as Laravel itself, goes here: the browser build never sees it.
   [target.'cfg(not(target_arch = "wasm32"))'.dependencies]
   laravel-rust = { version = "0.1", default-features = false, features = ["database-sqlite"] }
   ```

   List its components in `lib.rs` with `unscripted_ui::start!(Counter, Chat);`.

2. **The Laravel app** depends on the components crate, registers the provider, and renders
   components for the first page load:

   ```rust
   providers.add(unscripted_ui::Ui::new());

   pub async fn home() -> laravel::Result<View> {
       Ok(view("home", ()).with_html("counter", unscripted_ui::render(&Counter::default())?))
   }
   ```

   ```html
   {{ counter }}
   {{ unscripted_scripts("/app.wasm") }}   {# ui.js, the runtime, and your wasm #}
   ```

3. **Build the wasm** into the app's `public/` (needs `rustup target add wasm32-wasip1`):

   ```sh
   scripts/build-wasm.sh path/to/components path/to/app/public/app.wasm
   ```

## Components

- **State** is the struct. It starts as the server rendered it (`u-data`), and from then on lives
  in the browser. The user owns it, so a server function treats what it's sent as user input.
- **Actions** are the `pub fn`s and `pub async fn`s in the `#[actions]` block. They run in the
  browser. Arguments come from the template as JSON (`u-on:click="remove(3)"`). An action that
  waits on the server holds the component; what happens meanwhile waits, in order, and
  `u-loading="action"` shows it's busy.
- **Errors.** An action that returns a `ServerError` with field errors (a `422` from
  `ServerError::invalid` or Laravel's validation) shows them with `error("field")` in the
  template. Other errors go to the console.
- **`u-model`** sets a field as you type (`.lazy` when the field is left, `.number`,
  `.boolean`). Browsers refill inputs when a page is reloaded, after the component has filled
  them from its state; put `autocomplete="off"` on inputs where that matters.
- **Offline.** A server call made without a network fails with a `ServerError` whose
  `is_offline()` is true: keep what the user did and offer to try again. `#[on("offline")]` and
  `#[on("online")]` actions hear when the page loses and finds the server; `u-offline` elements
  show only while it's lost.
- Templates escape every value, as Laravel's views do.

## Server functions

```rust
#[server]
pub async fn post(room: String, text: String) -> Result<(), ServerError> {
    use laravel::prelude::*;                      // server-only `use`s go inside the body
    let user = unscripted_ui::request().user::<User>().await?;
    if text.trim().is_empty() {
        return Err(ServerError::invalid("draft", "Say something first."));
    }
    unscripted_ui::publish(format!("rooms.{room}"), &text);
    Ok(())
}
```

- One definition. On the server it's the function as written, registered by name. In the
  browser build, its body is replaced by a call with the same signature. So its arguments and its
  `Ok` value must be serde types both builds have, and it returns `Result<T, ServerError>`.
- **Every one is an endpoint:** anyone can call it with any arguments. Check who's asking with
  `unscripted_ui::request()`: over the socket it's the socket's handshake, with the session as it
  was when the page connected. Session changes made in a server function aren't saved.
- Laravel errors convert with `?`: a validation failure becomes a `422` with its field errors, and
  a `500` hides its message unless `APP_DEBUG` is on.

## Pushes and events

- `unscripted_ui::publish(topic, data)`, from anywhere on the server, reaches every page
  subscribed to `topic`. Components subscribe with `#[on(push = "rooms.{room}")]`, filled from
  their state. Topics are public: send only what anyone may see, or a reason to fetch with a
  server function that checks.
- `publish` reaches pages connected to this server process. Pages that are offline miss it.
- `unscripted_ui::dispatch(name, payload)` in an action reaches components on the same page
  that listen with `#[on("name")]`, and the page as a `window` `CustomEvent`. From a template:
  `u-on:click="$dispatch('saved', {id: 3})"`.

## Attributes

| Attribute | Does |
|---|---|
| `u-on:<event>="action"` | Calls the action: `click`, `submit`, `input`, `change`, `keydown`, `keyup`, `focus`, `blur`, `dblclick`. Modifiers: `.prevent`, `.stop`, `.self`, `.once`, `.window`, `.outside`, keys, `.ctrl`, `.shift`, `.alt`, `.meta` |
| `u-model="field"` | Binds an input to a field (or a path, like `form.title`) |
| `u-loading="action"` | Shown while that action runs (`.remove` hides instead, `.delay` waits 200 ms) |
| `u-offline` | Shown while the page can't reach the server |
| `u-key`, `u-ignore`, `u-transition` | Keeps list items matched, leaves an element alone, fades elements in and out |
| `u-confirm`, `u-init`, `u-poll.5s` | Asks first, runs once on appearing, runs on a timer |

Actions the page knows: `$refresh`, `$set('field', value)`, `$parent.action(...)`,
`$dispatch(...)` and `$dispatchTo(...)`.

## The example

`example/` has three components on one page: a counter that saves and pushes, a chat with rooms,
server validation and offline handling, and a count of messages sent that hears the chat's
event. Open it in two tabs, and stop the server to see offline.

```sh
cd example
../scripts/build-wasm.sh components app/public/app.wasm
cd app && cp .env.example .env && sed -i '' "s|^APP_KEY=|APP_KEY=base64:$(openssl rand -base64 32)|" .env
cargo run          # http://127.0.0.1:8000
```

## Not yet, compared with version 1

Nested components, lazy loading, file uploads, streaming, `u-navigate`, Echo broadcasts, the
`testing::test` helper, `#[url]` fields and hooks. The wasm is about 270 KB gzipped for the
example's three components; `build-wasm.sh` shrinks it further with `wasm-opt` when Binaryen is
installed.

## How it works

`ui.js` reads `u-*` attributes and tells the wasm what happened, morphs in what the wasm renders,
and owns the socket, since @mtjncn/runtime can't construct a `WebSocket`. The wasm, started by the
runtime, keeps each component's state, runs its actions on a small single-threaded executor, and
renders with MiniJinja, the same engine and templates the server uses for the first page.

The socket is a route in the app, `GET /unscripted/socket`. Its handshake goes through the `web`
middleware, so it knows the session; pages from other sites are refused by their `Origin`. Each
call runs in a task of its own. `POST /unscripted/call` answers the same calls without a socket.

## License

[MIT](LICENSE) © Matt Coleman
