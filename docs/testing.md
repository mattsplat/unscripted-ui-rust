# Testing

Actions are plain Rust, so you can test components natively with `cargo test`, without a browser.
`unscripted_ui::testing` drives a component as the page would, and the `#[server]` functions its
actions call run for real, in the test's application.

```rust
use laravel::testing::prelude::*;
use serde_json::json;
use unscripted_ui::testing::test;

fn create() -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(unscripted_ui::Ui::new());
        })
        .create()
}

#[laravel::test(app = create)]
async fn adding_a_todo(_app: Application) {
    let mut todos = test::<Todos>(json!({ "title": "Groceries" })).await; // runs `mount`

    todos.call("add", json!([])).await;
    todos.assert_has_errors("draft");

    todos.set("draft", "Milk").await; // runs `updated`
    todos.call("add", json!([])).await;
    todos
        .assert_has_no_errors()
        .assert_see("Milk")
        .assert_set("draft", "")
        .assert_dispatched("added");
}
```

## Starting a component

`test::<C>(props)` builds the component as a [lazy child](server-rendering.md#lazy-components)
or `unscripted_ui::mount` would: its `Default`, the props (a map, by field, or `json!({})`) over
it, then its `mount` hook. It panics if the props don't fit or `mount` fails. `#[url]` fields
aren't read from anywhere: pass them as props.

Run tests in `#[laravel::test(app = ...)]` when the component's `mount` or its server functions
use Laravel: the database, config, validation and the rest need the application. The `app`
function builds it, as in your `main`, with `.for_testing(...)`.

## Driving it

| Method | Does |
|---|---|
| `set("path", value).await` | Sets a field, or a path such as `form.title`, as `u-model` does, then runs the `updated` hook |
| `call("action", json!([args])).await` | Runs an action with its arguments as a JSON array, as `u-on` does. One argument may be passed bare, and `json!(null)` means none |
| `component()` | The component itself, to read its fields (a `Ref<C>`) |
| `html()` | What it renders now |
| `failure()` | The last action's `ServerError`, if it failed with no field errors |

`set` and `call` return `&mut Self`, so they chain:
`todos.set("draft", "Milk").await.call("add", json!([])).await;`.

After each `set` or `call`, field errors from a failed action are kept for `error("field")` in
the template, as in the browser, and any other error is kept for `failure()`. `set` clears the
field's own errors and calls `updated` with its path, such as `"form.email"`; other fields'
errors stay unless the hook fails with its own. A component without an `updated` hook is fine:
`set` just sets.

```rust
todos.call("remove", json!([42])).await;
let error = todos.failure().expect("someone else's todo");
assert_eq!(error.status, 403);

assert_eq!(todos.component().items.len(), 1); // from inside the crate, for private fields
```

## Asserts

Each returns `&Self`, so they chain.

| Assert | Checks |
|---|---|
| `assert_see("text")`, `assert_dont_see("text")` | The rendered HTML has, or hasn't, the text, as written or HTML-escaped |
| `assert_set("path", value)` | A field, or a path in one, has the value (compared as JSON) |
| `assert_has_errors("field")` | The last action left a field error on it |
| `assert_has_no_errors()` | The last action left no field errors and didn't fail |
| `assert_dispatched("event")` | The last action dispatched it |
| `assert_dispatched_with("event", payload)` | ...with that payload |
| `assert_not_dispatched("event")` | The last action didn't dispatch it |
| `assert_redirect("/url")` | The last action called `redirect` or `navigate` with the URL |

## What runs, and what doesn't

The test runs the component's actions natively, in the server build, so:

- **`#[server]` functions are called directly,** as ordinary async functions, with no request in
  between. Their arguments and answers aren't converted to JSON and back, so a type that doesn't
  round-trip through serde won't fail here as it would in the browser.
- **`unscripted_ui::request()` is a plain `GET /`,** with no session or user. A server function
  that needs a logged-in user sees a guest.
- **`dispatch`, `dispatch_to`, `redirect` and `navigate` are recorded** for the asserts, from
  the action and from the server functions it calls, and no other component hears the event. Test listeners by calling their action: `call("reload", ...)`.
- **`changed` and `publish` do what they'd do on the server,** with no pages to reach.
  `stream` does nothing.
- **There's no page:** no `ui.js`, no morphing, no `u-loading`, no socket. Test what the page does
  in a browser.

## Server functions on their own

A `#[server]` function in the server build is the function you wrote, so a test can call it:

```rust
#[laravel::test(app = create)]
async fn saving_refuses_big_numbers(_app: Application) {
    let error = save_count(5000).await.unwrap_err();
    assert_eq!(error.status, 422);
    assert_eq!(save_count(3).await, Ok(3));
}
```

Called this way, outside any call, a function that uses `unscripted_ui::request()` panics.
Drive it through a component with `test` instead, or over HTTP as below.

To test what goes over HTTP too, such as the status a Laravel error gets, post to
`/unscripted/call` with the test client, as the library's own tests do. `ui.js` sends the call as
one JSON-encoded string under `update`:

```rust
let call = json!({ "id": 1, "call": "components::save_count", "args": [5000] });
app.post("/unscripted/call")
    .json(json!({ "update": call.to_string() }))
    .await
    .assert_json(json!({ "id": 1, "err": { "status": 422 } }));
```

A function's name is its module path in your crate and its name, such as
`components::chat::post`.

## Pure logic

Most of a component's logic needs neither the application nor the component: a diff, a
validation rule, a renderer, a merge. Keep it in plain functions and test them with `#[test]`,
which is fast and needs nothing set up. The demo's editor tests its CRDT merging this way:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diffs_find_the_one_change() {
        assert_eq!(diff("hello", "hello"), None);
        assert_eq!(diff("abc", "abXc"), Some((2, 0, "X".into())));
    }
}
```

Code that's the same in both builds runs the same in the test as in the browser. For code under
`#[cfg(target_arch = "wasm32")]`, there's no native test; it needs a browser.

## The library's tests

The repository's `tests/` folder has two files worth copying from:

- `tests/server.rs`: server functions answering `POST`s, validation errors by field, Laravel
  errors keeping their status, bad arguments, `request()`, the first render's HTML and escaping,
  the socket refusing another origin, and `on_disconnect` over a real socket.
- `tests/features.rs`: a page from `page::<C>` with `#[url]` and children, a lazy child mounting
  through the server with its token, polling with private topics, streamed text in a `POST`'s
  answer, uploads, and the `testing` helper.

Run them with `cargo test` from the repository's root. The browser side has no automated tests
yet: it's tested by hand in Chromium, through the example.
