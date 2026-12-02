# Server functions

Most of a component runs in the browser. A function marked `#[server]` runs on your Laravel app
instead: the browser build gets a stub with the same signature, and calling the stub sends the
arguments to the server and waits for the answer.

```rust
use serde::{Deserialize, Serialize};
use unscripted_ui::{Component, ServerError, actions, server};

#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "templates/todos.html")]
pub struct Todos {
    pub draft: String,
    pub todos: Vec<Todo>,
}

#[actions]
impl Todos {
    pub async fn add(&mut self) -> Result<(), ServerError> {
        self.todos = add_todo(self.draft.clone()).await?;
        self.draft.clear();
        Ok(())
    }
}

#[server]
pub async fn add_todo(title: String) -> Result<Vec<Todo>, ServerError> {
    use laravel::prelude::*;                        // server-only `use`s go inside the body

    let user = unscripted_ui::request().user::<User>().await?.ok_or_else(|| ServerError::new(401, "Sign in first."))?;
    if title.trim().is_empty() {
        return Err(ServerError::invalid("draft", "Say what needs doing."));
    }
    store::add(user.id, title.trim());
    Ok(store::all(user.id))
}
```

## The rules

- **An `async fn`, not a method.** A server function is a free function. It can't see the
  component, whose state is in the user's browser: it gets only its arguments, which the
  browser sent, so treat them as user input.
- **It returns `Result<T, ServerError>`.** The browser's stub can always fail (the network can),
  so the error type is fixed.
- **Arguments and the `Ok` value are serde types both builds have.** They go over the wire as
  JSON: `T: Serialize + Deserialize`, and owned (`String`, not `&str`). Arguments need plain
  names, not patterns.
- **Its future must be `Send`.** On the server it may run on any thread, so don't hold an `Rc`,
  a `RefCell` borrow or a `std::sync::MutexGuard` across an `.await`.
- **Every one is an endpoint.** Anyone can call any `#[server]` function, with any arguments,
  whatever your template does, and Rust's visibility doesn't change that: a private `#[server]`
  function is just as callable. Check who's asking, and validate. See [security](security.md).
- **It's named by its path.** The browser calls it as `module::path::name`, so the `.wasm` and
  the app must be built from the same source. A stale `.wasm` gets "there's no server function
  called `...`" (a 404).

## Calling them

From an action, with `.await`:

```rust
pub async fn save(&mut self) -> Result<(), ServerError> {
    self.saved = save_count(self.count).await?;
    Ok(())
}
```

On the server, a `#[server]` function is the plain function you wrote, so a `mount` hook,
another server function, or a route handler can call it too, with no request:

```rust
async fn mount(&mut self) -> Result<(), ServerError> {
    self.todos = list_todos().await?;     // runs here, on the server
    Ok(())
}
```

The page can't call one straight from a template: `u-on` calls actions. Wrap the call in an
action, even a one-line one.

## How the stub works

`#[server]` writes two versions of the function, under `#[cfg]`s:

- **On the server,** the function as written, registered by its path so the page can call it.
- **In the browser,** the same signature, with the body replaced by a call: the arguments are
  serialized to JSON and sent as a `POST` to `/unscripted/call` (or over the
  [WebSocket](websockets.md) with `.socket()`), and the answer is deserialized into `T`.

So the body never reaches the browser, and neither do the `use` lines and functions only the body
uses, as long as they're inside it or [server-only](#server-only-code). The call goes through the
`web` middleware group, so it has the session, the signed-in user and CSRF protection.

## Who's calling

`unscripted_ui::request()` is the request the current call came on, a Laravel `Request`:

```rust
#[server]
pub async fn delete_todo(id: u64) -> Result<Vec<Todo>, ServerError> {
    use laravel::prelude::*;

    let Some(user) = unscripted_ui::request().user::<User>().await? else {
        return Err(ServerError::new(401, "Sign in first."));
    };
    let todo = Todo::find(id).await?;
    if todo.user_id != user.id {
        return Err(ServerError::new(403, "That isn't yours."));
    }
    todo.delete().await?;
    Ok(Todo::for_user(user.id).await?)
}
```

- **Over a `POST`,** it's that request: its headers, session and user.
- **Over the socket,** it's the socket's handshake, with the session as it was when the page
  connected. Session changes made during a call over the socket aren't saved. Signing in or out
  takes a page load before the socket sees it.
- It also works in `mount` hooks. Anywhere else, it panics.

## Telling the page

`unscripted_ui::dispatch`, `dispatch_to`, `redirect` and `navigate` work in a server function
too, as in Livewire:

```rust
#[server]
pub async fn publish_post(id: u64) -> Result<(), ServerError> {
    // ...
    unscripted_ui::dispatch("post-published", id);
    unscripted_ui::navigate(&format!("/posts/{id}"));
    Ok(())
}
```

They're collected while the function runs and sent back with its answer, whether it succeeds or
fails, over a `POST` or the socket. When the answer arrives, the waiting action carries on, then
the page's listeners hear the events (and `window` gets them, as an action's would), then the
page goes to the URL. In a `mount` hook for the first page load there's no page yet, so they're
ignored, and the log says so.

## Validation

A validation failure is a `ServerError` with field errors. The action's template shows them with
`error("field")`, next to the input bound to that field. There are three ways to make one.

**`ServerError::invalid(field, message)`**, for your own checks: a `422` with one message for one
field.

```rust
if title.chars().count() > 100 {
    return Err(ServerError::invalid("draft", "Keep it under 100 characters."));
}
```

Name the field as the component knows it (`draft`, the field the input writes), not as the
function's argument is called. For several fields at once, build the error yourself: its
`errors` is a `BTreeMap<String, Vec<String>>`.

```rust
return Err(ServerError { status: 422, message: "The form has errors.".into(), errors });
```

**`unscripted_ui::validate(&form, "form")`**, for Laravel's validation rules on a struct. It
names each error by its path in the component, so `error("form.title")` finds the error for
`u-model="form.title"`. The struct goes to the server as an argument, so it's in both builds,
and its validation derive is only in the server's:

```rust
#[derive(Serialize, Deserialize, Default, Clone)]
#[cfg_attr(not(target_arch = "wasm32"), derive(laravel::validation::Validate))]
#[cfg_attr(not(target_arch = "wasm32"), validate(anyone))]
pub struct NoteForm {
    #[cfg_attr(not(target_arch = "wasm32"), validate(required, max_length(100)))]
    pub title: String,
    pub body: String,
}

#[server]
pub async fn store_note(form: NoteForm) -> Result<u64, ServerError> {
    unscripted_ui::validate(&form, "form").await?;
    let id = notes::create(&form).await?;
    Ok(id)
}
```

**Laravel's own errors convert with `?`:** a validation failure (`InvalidInput`, a
`ValidationError`, or a `laravel::Error` carrying one) becomes a `422` with its messages by field.

See [forms](forms.md) for checking in the browser as people type, with the same Rust code.

## Errors

A server function's error comes back to the action as the `Err` of its `.await`. `ServerError`
has three fields:

| | |
|---|---|
| `status` | An HTTP-style status: `422`, `403`, `500`... and `0` when the server couldn't be reached |
| `message` | What went wrong |
| `errors` | Validation messages by field: `BTreeMap<String, Vec<String>>`, empty for other errors |

Make one with `ServerError::new(status, message)` or `ServerError::invalid(field, message)`.

Where errors come from:

- **Your function**, returning one.
- **Laravel**, through `?`. A `laravel::Error` keeps its status: `laravel::abort_with(403, "Not
  you.")` arrives as a 403 with that message. One with a status of 500 or above arrives as
  "Server Error", with the real message only when `APP_DEBUG` is on; the real one is logged.
- **The call itself.** Arguments that don't fit the parameters are a 422, a function the server
  doesn't have is a 404, and an answer that doesn't deserialize into `T` is a 500. A request the
  server refuses before your function runs (middleware, a `419` for an expired session) arrives
  with that status. On a `419`, the page asks the user to reload.
- **The network**: see [offline](#offline).

Other error types need converting: `.map_err(|e| ServerError::new(500, e.to_string()))`, or a
`From` impl for your own error type.

What the action does with the error is up to it. Returned with `?`, the page shows field errors
with `error("field")`, shows a 5xx in a panel over the page, and logs anything else to the
console. See [actions](actions.md#return-types-and-errors).

An error from a `mount` hook fails the page load with its status, as `abort_with` would.

## Offline

A call made when the server can't be reached fails with a `ServerError` whose status is `0`, and
`is_offline()` is true. That's a fetch that couldn't connect, or a socket that dropped while the
call waited. The function may or may not have run: with a dropped socket, the server may have
finished it.

Offline is when the component's own work matters most, so don't lose what the user did:

```rust
pub async fn send(&mut self) -> Result<(), ServerError> {
    match post(self.room.clone(), self.draft.clone()).await {
        Ok(messages) => {
            self.messages = messages;
            self.draft.clear();
            self.notice = None;
            Ok(())
        }
        // The draft stays in the box: send it again when the page is back.
        Err(error) if error.is_offline() => {
            self.notice = Some("Offline: your message is still in the box.".into());
            Ok(())
        }
        Err(error) => Err(error),
    }
}
```

`#[on("offline")]` and `#[on("online")]` actions hear when the page loses and finds the server.
See [offline](offline.md).

## Server-only code

Everything outside a `#[server]` function's body is compiled for the browser too. Code only the
server can run (Laravel, a database, the file system, `tokio`, secrets) goes:

- **inside the function's body**, `use` lines included, which the browser build never sees;
- **in `async fn mount`**, which `#[actions]` leaves out of the browser build;
- **behind `#[cfg(not(target_arch = "wasm32"))]`**, for modules, functions and statics the
  server functions share:

```rust
#[server]
pub async fn history(room: String) -> Result<Vec<Message>, ServerError> {
    Ok(store::history(&room))
}

/// What the server keeps. The browser build never sees this.
#[cfg(not(target_arch = "wasm32"))]
mod store {
    use std::collections::HashMap;
    use std::sync::{LazyLock, Mutex};

    use super::Message;

    static ROOMS: LazyLock<Mutex<HashMap<String, Vec<Message>>>> = LazyLock::new(Default::default);

    pub fn history(room: &str) -> Vec<Message> {
        ROOMS.lock().unwrap().get(room).cloned().unwrap_or_default()
    }
}
```

The crates the server code uses go in the components crate's
`[target.'cfg(not(target_arch = "wasm32"))'.dependencies]`, so the browser build doesn't try to
compile them. See [installation](installation.md#the-components-crate).

Types used by both sides (a `Message`, a form struct) stay outside the `cfg`, in both builds.

From a server function you can also tell pages that something changed
(`unscripted_ui::changed`, see [live updates](live-updates.md)), and send text to the page as
it's made (`unscripted_ui::stream`, see [streaming](streaming.md)).
