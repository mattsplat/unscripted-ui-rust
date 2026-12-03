<div align="center">

# unscripted-ui

**Components for [Laravel for Rust](https://github.com/laravel/rust-framework) that run in the browser.**<br>
A Rust struct and a Jinja template, compiled to WebAssembly, with `#[server]` functions the browser calls.

[![License: MIT](https://img.shields.io/badge/license-MIT-e5533d.svg)](LICENSE)
[![Rust 1.99+](https://img.shields.io/badge/rust-1.99%2B-1f2328.svg?logo=rust)](https://www.rust-lang.org)
[![Laravel for Rust 0.1](https://img.shields.io/badge/laravel--rust-0.1-ff2d20.svg?logo=laravel&logoColor=white)](https://github.com/laravel/rust-framework)
![Status: in progress](https://img.shields.io/badge/status-in%20progress-6b7280.svg)

**[Read the docs](https://unscripted-rust.splat.codes/docs)**

</div>

## Installation

You need Rust 1.99 or later and a [Laravel for Rust](https://laravel.com/rust) app.

### 1. Make a crate for your components

A **crate** is Rust's version of a Composer package, and its `Cargo.toml` is its
`composer.json`. Your Laravel app is already a crate. Your components go in a second crate, in a
folder inside your app.

They need a crate of their own because they're compiled twice:

- **to WebAssembly, for the browser.** The page downloads it, and clicks and typing run your
  Rust code in the browser, with no request to the server. This is what lets components work
  offline.
- **as part of your app, for the server.** The server uses it to render each page's first HTML,
  run `mount` hooks, and answer the `#[server]` functions the browser calls.

The rest of your app can't go to the browser: it uses files, sockets and the database. A
separate crate keeps it out.

In your app's folder, run:

```sh
cargo new --lib components
```

This makes `components/`, with a `Cargo.toml` and a `src/lib.rs`, like `composer init` for a
library. Replace everything in `components/Cargo.toml` with:

```toml
[package]
name = "components"
version = "0.1.0"
edition = "2024"

[lib]
# cdylib makes the .wasm file for the browser; rlib lets your app use the crate.
crate-type = ["cdylib", "rlib"]

[dependencies]
unscripted-ui = { git = "https://github.com/mattsplat/unscripted-ui-rust" }
serde = { version = "1", features = ["derive"] }

# Only for code that runs on the server (server functions and mount hooks), such as Laravel
# itself. The browser build never sees these.
[target.'cfg(not(target_arch = "wasm32"))'.dependencies]
laravel-rust = { version = "0.1", default-features = false, features = ["database-sqlite"] }
```

Then open your app's own `Cargo.toml`. Add these two lines to the `[dependencies]` section it
already has:

```toml
components = { path = "components" }
unscripted-ui = { git = "https://github.com/mattsplat/unscripted-ui-rust" }
```

Add this section at the end of the file:

```toml
[workspace]
members = ["components"]
```

- **`path = "components"`** uses the crate from that folder, like a Composer `path` repository.
- **`git = "..."`** takes unscripted-ui from GitHub, like a Composer `vcs` repository. It isn't on
  crates.io, Rust's Packagist, yet. To stay on one commit, add `rev = "<commit>"`, as you'd
  require a fixed version.
- **`[workspace]`** makes your app and its components one project. They share one `Cargo.lock`,
  like `composer.lock`, and one `target/` folder for what they compile.

In `components/src/lib.rs`, list your components with `unscripted_ui::start!(Counter);`. The
[Overview](#overview) shows a complete `Counter`.

### 2. Register it in your app

In `src/app.rs`, add the service provider:

```rust
.with_providers(|providers| {
    providers.add(unscripted_ui::Ui::new());            // POSTs, and polling
    // providers.add(unscripted_ui::Ui::new().socket()); // or one two-way socket
})
```

Load the scripts in your layout, then put components on pages (see [Pages](#pages)):

```html
{{ unscripted_scripts("/app.wasm") }}   {# ui.js, your wasm, and the runtime that starts it #}
```

### 3. Build the wasm

Run these from your app's folder. Rebuild after you change your components.

```sh
rustup target add wasm32-wasip1      # once: lets Rust build for the browser
cargo build -p components --lib --release --target wasm32-wasip1
cp target/wasm32-wasip1/release/components.wasm public/app.wasm
```

`cargo run` builds the server side for you, so step 3 is only for the browser.

In a clone of this repo, `scripts/build-wasm.sh path/to/components path/to/public/app.wasm` does
the build and the copy. It also shrinks the file with `wasm-opt` when Binaryen is installed.
[unscripted-laravel-rust-demo](https://github.com/mattsplat/unscripted-laravel-rust-demo) is a
complete app built this way.

## Overview

As in the PHP package, [unscripted/ui-server](https://github.com/mattsplat/unscripted-ui-server), there are
**two ways to talk to the server**:

| | `Ui::new()` (default) | `Ui::new().socket()` |
|---|---|---|
| `#[server]` calls | `POST`s | one two-way WebSocket |
| `changed(topic)` reaches pages | by polling (every 5 s, `.poll(ms)`) | at once, pushed |
| `publish(topic, data)` | not available | pushed |
| Streamed text | arrives with the answer | arrives as it's sent |

```rust
use serde::{Deserialize, Serialize};
use unscripted_ui::{Component, ServerError, actions, server};

unscripted_ui::start!(Counter);

#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "templates/counter.html")]
pub struct Counter {
    pub count: i64,
    pub saved: i64,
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

    /// Another page saved: fetch it. Works with polling and with the socket.
    #[on(changed = "counter")]
    pub async fn reload(&mut self) -> Result<(), ServerError> {
        self.saved = saved_count().await?;
        Ok(())
    }
}

/// Runs on the server. The browser build calls it.
#[server]
pub async fn save_count(count: i64) -> Result<i64, ServerError> {
    store(count).await?;
    unscripted_ui::changed_to_others("counter");
    Ok(count)
}
```

```html
<!-- templates/counter.html: one root element -->
<section>
    <p>{{ count }}</p>
    <button u-on:click="increment">+</button>
    <button u-on:click="save">Save</button> <span u-loading="save">Saving…</span>
    <p>Saved: {{ saved }}</p>
</section>
```

- [Installation](#installation) · [Components](#components) · [Server functions](#server-functions) ·
  [Keeping pages up to date](#keeping-pages-up-to-date) · [Nested components](#nested-components) ·
  [Pages](#pages) · [Uploads](#uploads) · [Streaming](#streaming) · [Navigation](#navigation) ·
  [Attributes](#attributes) · [Testing](#testing) · [Limits](#limits) · [How it works](#how-it-works)

## Components

- **State** is the struct. It starts as the server rendered it, and from then on lives in the
  browser. The user owns it, so a server function treats what it's sent as user input.
- **Actions** are the `pub fn`s and `pub async fn`s in the `#[actions]` block. They run in the
  browser. Arguments come from the template as JSON: `u-on:click="remove(3)"`,
  `u-on:click="pick('red', {size: 2})"`. An action that waits on the server holds its component;
  what happens meanwhile waits its turn, and `u-loading="action"` shows it's busy.
- **Hooks**, in the same block:
  - `async fn mount(&mut self)` runs **on the server** before the first render, with
    `unscripted_ui::mount`, `page::<C>` or a lazy child. It's left out of the browser build, so
    it can use the database. It may return `Result<(), ServerError>`.
  - `fn updated(&mut self, field: &str)`, or `async fn`, runs **in the browser** after `u-model`
    changes a field, with its path (`"form.email"`): a live search calls a server function from
    here.
- **Errors.** An action that returns a `ServerError` with field errors (`ServerError::invalid`,
  Laravel's validation, or `unscripted_ui::validate(&form, "form")`) shows them with
  `error("field")`. Typing in a field clears that field's errors only. A `5xx` shows in a panel
  over the page; other errors go to the console.
- **`u-model`** sets a field as you type (`.lazy` when the field is left, `.number`, `.boolean`).
  Browsers refill inputs when a page is reloaded, after the component has filled them: put
  `autocomplete="off"` where that matters.
- **Offline.** A server call made with no network fails with a `ServerError` whose
  `is_offline()` is true: keep what the user did and let them try again. `#[on("offline")]` and
  `#[on("online")]` actions hear when the page loses and finds the server; `u-offline` elements
  show only while it's lost.
- **In actions and server functions:** `unscripted_ui::redirect(url)`, `navigate(url)` (as
  `u-navigate` does), `dispatch(name, payload)` and `dispatch_to::<C>(name, payload)`. From a
  server function they go back with its answer, and the page applies them when it arrives.
- Templates escape every value, as Laravel's views do.

## Server functions

```rust
#[server]
pub async fn post(room: String, text: String) -> Result<Vec<Message>, ServerError> {
    use laravel::prelude::*;                         // server-only `use`s go inside the body
    let user = unscripted_ui::request().user::<User>().await?;
    if text.trim().is_empty() {
        return Err(ServerError::invalid("draft", "Say something first."));
    }
    let messages = Message::post(&room, user, text).await?;
    unscripted_ui::changed_to_others(format!("rooms.{room}"));
    Ok(messages)
}
```

- One definition. On the server it's the function as written, registered by name. In the
  browser build, its body is replaced by a call with the same signature. So its arguments and its
  `Ok` value must be serde types both builds have, and it returns `Result<T, ServerError>`.
- **Every one is an endpoint:** anyone can call it with any arguments. Check who's asking with
  `unscripted_ui::request()`. Over a `POST`, that's the request itself; over the socket, its
  handshake, with the session as it was when the page connected. Session changes made over the
  socket aren't saved.
- Laravel errors convert with `?`: a validation failure becomes a `422` with its field errors, and
  a `5xx` hides its message unless `APP_DEBUG` is on.

## Keeping pages up to date

Two ways, as in the PHP package's `Live`:

- **`changed(topic)`** tells every page listening with `#[on(changed = "topic")]` that it changed.
  The message only names the topic: each page fetches what it shows with its own server call, so
  your checks apply to each viewer. It works with polling and with the socket.
- **`publish(topic, data)`** sends the data itself to `#[on(push = "topic")]` actions, for what
  changes too often to fetch, such as players' positions. It needs `Ui::new().socket()`.
- `changed_to_others` and `publish_to_others` leave out the socket that made the current call.
- Topics are filled from state: `#[on(changed = "rooms.{room}")]`.
- **Private topics:** topics matching a pattern are listened to only when your check says so. It
  gets the request and the pattern's parameters, and runs when a page subscribes and when it
  polls:

  ```rust
  Ui::new().socket().private("orders.{order}", |request, params| async move {
      let Ok(Some(user)) = request.user::<User>().await else { return false };
      Order::find(params["order"].parse().unwrap_or(0)).await.is_ok_and(|order| order.user_id == user.id)
  })
  ```

- Both reach the pages of this server process. Pages that are offline miss a `publish`; a
  `changed` reaches a polling page at its next poll, and a socket that reconnects hears that all
  its topics may have changed.

## Nested components

A template holds other components with `component(...)`:

```html
{% for todo in todos %}
    {{ component("todo_item", todo, key=todo.id) }}
{% endfor %}
{{ component("weather", {"city": city}, lazy=true, placeholder="Loading…") }}
```

- A child starts from its `Default`, with the props over it, and **keeps its own state** when the
  parent renders again. `#[reactive]` fields follow the parent's new props. Give children in a
  loop a `key`.
- **`$parent.action(...)`** in a child's template calls the parent.
- **`lazy=true`** mounts the child on the server once its placeholder is on screen, with its
  `mount` hook: right for slow components. Like a `#[server]` function, its `mount` hook can be
  called by anyone, so it checks its input. A child mounted straight from a template doesn't run
  `mount`: a template can't wait.

## Pages

```rust
// A component as the whole page, in its layout (`#[component(layout = "...")]`, `layouts.app`
// unless given), which outputs it with `{{ slot }}`:
route.get("/search", unscripted_ui::page::<Search>);

// Or in a handler: Default, the props, #[url] fields from the query string, then `mount`:
let todos = unscripted_ui::mount::<Todos>(&request, json!({ "list": 3 })).await?;
Ok(view("home", ()).with_html("todos", todos))

// Or a value you built, as it is (no `mount`):
let counter = unscripted_ui::render(&Counter::default())?;
```

`{{ component("name", {...}) }}` works in your page views too. **`#[url]` fields** are read from
the query string on the server, read to fit the field (`Option<u32>` takes `?page=2`), lazy
children's too, and the browser keeps the address bar in step as they change.

## Uploads

`u-model` on a file input uploads at once, and the field gets an `Upload` (`Option<Upload>`, or
`Vec<Upload>` for `multiple`), whose `name` and `size` the template can show. A server function
stores it:

```rust
#[server]
pub async fn keep(photo: Upload) -> Result<String, ServerError> {
    if photo.verified_size()? > 2_000_000 {
        return Err(ServerError::invalid("photo", "Under 2 MB, please."));
    }
    photo.store("avatars").await
}
```

The upload is an encrypted token only the server can open, so a page can't point it at another
file; `verified_size` and `verified_content_type` come from it, and it works only in the session
that uploaded it. Waiting files wait in `unscripted-tmp/` on the default disk until stored, and
ones left for a day are deleted as later uploads come. Consider a rate limit on
`/unscripted/upload`.

## Streaming

A server function can send text to the calling component's `u-stream="name"` element while it
runs, such as an AI model's reply: `unscripted_ui::stream("answer", &token)`. Over the socket it
arrives as it's sent; over `POST`s, just before the answer.

## Navigation

`u-navigate` on a link swaps in the next page without a full load, and starts its components.
`u-persist="name"` keeps an element as it is across pages that both have it. Back and forward
work.

## Attributes

| Attribute | Does |
|---|---|
| `u-on:<event>="action"` | Calls the action: `click`, `submit`, `input`, `change`, `keydown`, `keyup`, `focus`, `blur`, `dblclick`. Modifiers: `.prevent`, `.stop`, `.self`, `.once`, `.window`, `.outside`, keys, `.ctrl`, `.shift`, `.alt`, `.meta` |
| `u-model="field"` | Binds an input to a field (or a path, like `form.title`); on a file input, uploads |
| `u-loading="action"` | Shown while that action (or upload or `updated` hook, by field) runs. `.remove` hides instead, `.delay` waits 200 ms |
| `u-offline` | Shown while the page can't reach the server |
| `u-stream="name"` | Where `stream("name", ...)` sends text |
| `u-key`, `u-ignore`, `u-transition` | Keeps list items matched, leaves an element alone, fades elements in and out |
| `u-confirm`, `u-init`, `u-poll.5s` | Asks first, runs once on appearing, runs on a timer |
| `u-navigate`, `u-persist` | Navigates without a full load; keeps an element across pages |

Actions the page knows: `$refresh`, `$set('field', value)`, `$parent.action(...)`,
`$dispatch(...)` and `$dispatchTo(...)`. While a form's submit action runs, its text fields
are read-only and its buttons and other controls disabled. A `419` asks to reload the page.

## Testing

Actions are plain Rust, so `unscripted_ui::testing` runs them natively, and the `#[server]`
functions they call run for real:

```rust
#[laravel::test(app = create)]
async fn adding_a_todo(_app: Application) {
    let mut todos = unscripted_ui::testing::test::<Todos>(json!({ "title": "Groceries" })).await; // runs `mount`

    todos.call("add", json!([])).await;
    todos.assert_has_errors("draft");

    todos.set("draft", "Milk").await;                // runs `updated`
    todos.call("add", json!([])).await;
    todos.assert_has_no_errors().assert_see("Milk").assert_set("draft", "").assert_dispatched("added");
}
```

There are also `assert_dont_see`, `assert_dispatched_with`, `assert_not_dispatched`,
`assert_redirect`, `html()`, `component()` and `failure()`.

## The example

`example/` has two pages, linked with `u-navigate`: a counter and a chat on `/`, and a lab on `/lab`
with a search kept in the URL, a reactive child, a lazy child, uploads, streaming, form locking,
a redirect and the error panel. `/probe` and `/probe/two` exercise the page's side: clicks
before the wasm starts, a lazy child with a `<p>` root, form locking, `u-model.number`, the caret,
`u-loading` for work in the browser, and a component in a `u-persist` element. Open it in two
tabs.

```sh
cd example
../scripts/build-wasm.sh components app/public/app.wasm
cd app && cargo run -- key:generate   # makes .env with a new APP_KEY
cargo run                       # POSTs and polling
UNSCRIPTED_SOCKET=1 cargo run   # the socket
```

## Limits

- **Tested in Chromium,** through the example. The browser side has no automated tests yet.
- **One action at a time per component:** a waiting action holds it, and what comes meanwhile
  waits its turn.
- **`publish` and `changed` reach this server process's pages.** Several servers would need a
  shared bus, such as Redis; not yet.
- **The wasm is about 330 KB gzipped** for the example's six components, after `wasm-opt`.
- **The morph is simple:** it matches elements by `u-key`, `u-id` or `id`, else by position.
- **No `u-dirty` or Echo broadcasts.** `u-model` sets state at once, and `changed` and `publish`
  take Echo's place.

## How it works

`ui.js` reads `u-*` attributes and tells the wasm what happened, morphs in what the wasm renders,
and talks to the server, since @mtjncn/runtime can't construct a `WebSocket`. The wasm keeps each
component's state, runs its actions on a small single-threaded executor, and renders with
MiniJinja, the engine and templates the server uses for the first page.

Routes, in the `web` group: `POST /unscripted/call`, `POST /unscripted/changes` (polling),
`POST /unscripted/upload`, and with `.socket()`, `GET /unscripted/socket`. The socket's handshake
goes through the `web` middleware, so it knows the session; pages from other sites are refused by
their `Origin`. Each call over it runs in a task of its own.

## License

[MIT](LICENSE) © Matt Coleman
