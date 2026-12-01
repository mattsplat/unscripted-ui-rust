<div align="center">

# unscripted-ui

**Livewire-style components for [Laravel for Rust](https://github.com/laravel/rust-framework).**<br>
A Rust struct and a Jinja template, rendered on the server and updated in place.

[![License: MIT](https://img.shields.io/badge/license-MIT-e5533d.svg)](LICENSE)
[![Rust 1.99+](https://img.shields.io/badge/rust-1.99%2B-1f2328.svg?logo=rust)](https://www.rust-lang.org)
[![Laravel for Rust 0.1](https://img.shields.io/badge/laravel--rust-0.1-ff2d20.svg?logo=laravel&logoColor=white)](https://github.com/laravel/rust-framework)
![Status: experimental](https://img.shields.io/badge/status-experimental-6b7280.svg)

<img src="docs/images/two-tabs.gif" alt="Two browser tabs showing the same to-do list. Adding, ticking and renaming a to-do in one tab updates the other." width="760">

<sub>The example app in two tabs: each change is an action on the server, and a broadcast updates the other tab.</sub>

[Install](#install) · [Components](#components) · [Pages](#pages) · [Nested](#nested-components) ·
[Events](#events) · [Streaming](#streaming) · [Uploads](#file-uploads) · [Navigation](#navigation) ·
[Broadcasts](#broadcasts) · [Attributes](#attributes) · [Testing](#testing) · [How it works](#how-it-works)

</div>

---

When someone clicks or types, `ui.js` sends the component's state and the action to the server.
The server runs the action, renders the template again, and the page morphs the element in place,
keeping focus and anything being typed. No JavaScript to write, no API to design.

It's the server-driven sibling of [unscripted/ui-server](https://github.com/mattsplat/unscripted-ui-server),
which runs PHP components in the browser, and it uses the same `u-*` attributes.

## At a glance

```rust
use laravel::validation::Validate;
use serde::{Deserialize, Serialize};
use unscripted_ui::{Component, actions};

#[derive(Serialize, Deserialize, Default, Validate, Component)]
#[component(view = "components.todos")]
pub struct Todos {
    #[validate(required, max_length(40))]
    pub draft: String,      // pub: the browser may set it with u-model
    todos: Vec<String>,     // private: only actions change it
}

#[actions]
impl Todos {
    pub async fn add(&mut self) -> laravel::Result<()> {
        self.validate().await?;          // failures fill error("draft")
        self.todos.push(std::mem::take(&mut self.draft));
        Ok(())
    }

    pub async fn remove(&mut self, index: usize) {
        self.todos.remove(index);
    }
}
```

```html
<!-- resources/views/components/todos.html: one root element -->
<div>
    <form u-on:submit.prevent="add">
        <input u-model="draft"> <button>Add</button>
        <span u-loading="add">Saving…</span>
    </form>
    {% if error("draft") %}<p>{{ error("draft") }}</p>{% endif %}
    {% for todo in todos %}
        <p u-key="{{ loop.index0 }}">{{ todo }} <button u-on:click="remove({{ loop.index0 }})">×</button></p>
    {% endfor %}
</div>
```

## What's in it

<table>
<tr>
<td valign="top">

<p><b>Components</b><br>State in a struct, actions as <code>async fn</code>s, Laravel validation, <code>mount</code> and <code>updated</code> hooks</p>
<p><b>Pages</b><br>Full-page components in a layout, with <code>#[url]</code> fields kept in the query string</p>
<p><b>Nesting</b><br>Children that keep their state, <code>#[reactive]</code> props, <code>$parent</code>, lazy loading</p>
<p><b>Events</b><br><code>dispatch</code> between components, and from templates and your own JS</p>
<p><b>Realtime</b><br>Broadcasts through Echo and Reverb with <code>#[on(...)]</code>, <code>to_others</code>, <code>u-poll</code></p>
<p><b>Streaming</b><br><code>#[stream]</code> actions that send text as they run</p>
<p><b>Uploads</b><br><code>u-model</code> on a file input, and an encrypted <code>Upload</code> to check and store</p>
<p><b>Navigation</b><br><code>u-navigate</code> links that swap the page without a reload, <code>u-persist</code></p>
<p><b>Polish</b><br><code>u-loading</code>, <code>u-dirty</code>, <code>u-offline</code>, <code>u-transition</code>, <code>u-init</code>, <code>.outside</code>, <code>.window</code>, <code>.once</code></p>
<p><b>Testing</b><br><code>testing::test::&lt;C&gt;()</code>, like <code>Livewire::test</code></p>

</td>
<td valign="top" width="280">
<img src="docs/images/lab.png" alt="The example's lab page: a panel for each feature, labelled with its attribute." width="260">
<br><sub>The example's <code>/lab</code> page tries each feature in its own panel.</sub>
</td>
</tr>
</table>

## Install

```sh
cargo add --git https://github.com/mattsplat/unscripted-ui-rust unscripted-ui
```

Register the provider with your components in `src/app.rs`. Each needs `Default`, which is where
a component starts when a template or a page mounts it:

```rust
.with_providers(|providers| {
    providers.add(unscripted_ui::Ui::new().component::<Todos>());
})
```

Load `ui.js` in your layout:

```html
<script src="{{ vendor_asset("unscripted", "ui.js") }}" defer></script>
```

Then put a component on a page, in whichever way fits:

```html
{# In any template: its Default, with these props over it #}
{{ component("components.todos", {"title": "Groceries"}) }}
```

```rust
// In a handler: Default, the props, #[url] fields from the query string, then its mount hook
let todos = unscripted_ui::mount::<Todos>(&request, json!({ "title": "Groceries" })).await?;
Ok(view("home", ()).with_html("todos", todos))

// Or a value you built yourself, as it is
let todos = unscripted_ui::render(&Todos::default())?;

// Or as the whole page (see Pages)
route.get("/todos", unscripted_ui::page::<Todos>);
```

The routes are in the `web` group, so they have the session, auth and CSRF. `ui.js` sends the
token from `<meta name="csrf-token">` if the page has one, or from the `XSRF-TOKEN` cookie if not.

## Components

- **State** is the struct, serialized with serde. The whole struct goes to the browser in
  `u-data`, so it can fill `u-model` inputs. Don't put secrets in a component, and use
  `#[serde(skip)]` for anything that shouldn't round-trip.
- **The browser can't forge state.** The server trusts only `u-snapshot`, which is the state
  encrypted with `APP_KEY`. The browser changes state only through `u-model`, and only for `pub`
  fields, by their serde names (`#[serde(rename)]` and `rename_all` count). Setting any other
  field is a 403.
- **Actions** are the `pub async fn`s in the `#[actions]` impl block. They can return nothing or a
  `Result`. Arguments come from the browser as JSON, so treat them as user input. Bad arguments
  are a 422, and an unknown action is a 404. A `&Request` argument gets the update request, for
  `request.authorize(...)` and `request.user()`.
- **Validation.** A failed validation (`self.validate()`, `invalid!`, an `InvalidInput`) stops the
  actions and renders the component with its errors: use `error("field")` and `errors` in the
  template. Any other error goes to Laravel as usual.
- **Form structs.** A component that holds records (`Vec<Todo>`) can't derive `Validate`,
  because every field of a `Validate` struct must be a form field. Put the inputs in a struct of
  their own, make it a `pub form` field, and call `unscripted_ui::validate(&self.form, "form")`.
  Its errors are then named `form.title`, to match `u-model="form.title"`.

### Hooks

Two methods in the `#[actions]` block are hooks, not actions. Both may also take `&Request` and
may return a `Result`.

```rust
#[actions]
impl Search {
    /// Once, when the component mounts as a page, lazily, or with unscripted_ui::mount.
    pub async fn mount(&mut self) -> laravel::Result<()> {
        self.results = Product::search(&self.q).await?;
        Ok(())
    }

    /// After u-model changes a field, before any actions, with the field's name.
    async fn updated(&mut self, field: &str) -> laravel::Result<()> {
        if field == "q" {
            self.results = Product::search(&self.q).await?;
        }
        Ok(())
    }
}
```

A template can't wait for anything, so `{{ component(...) }}` can't mount a component that has
a `mount` hook. It says so, and asks for `lazy=true` instead (see [lazy children](#lazy-children)).

## Pages

`unscripted_ui::page::<C>` is a route handler that renders the component as the whole page. It
mounts it as `mount` does, and renders it in its layout, `layouts.app` unless the component names
another. The layout outputs the component with `{{ slot }}`:

```rust
#[derive(Serialize, Deserialize, Default, Component)]
#[component(view = "components.search", layout = "layouts.app")]
pub struct Search {
    #[url]
    pub q: String,
    #[url]
    pub page: u32,
    results: Vec<String>,
}
```

```rust
route.get("/search", unscripted_ui::page::<Search>);
```

`#[url]` fields are read from the query string when the component mounts, as the type their
default has (a number, a bool, or text; a value that doesn't fit keeps the default). The browser
keeps the address bar in step as they change, leaving out empty values, so the page can be
shared and reloaded.

## Nested components

A component's template can hold others, with the same `component(...)` function:

```html
<ul>
{% for todo in todos %}
    {{ component("components.todo_item", todo, key=todo.id) }}
{% endfor %}
</ul>
```

- **Each component updates on its own.** A click in a child sends only the child.
- **A child keeps its state when its parent renders again.** The parent's snapshot remembers its
  children by key. On its next render, a child it already has is sent as an empty placeholder,
  and the page keeps the child as it is.
- **Props set a child's state when it mounts.** After that, only `#[reactive]` fields follow
  the parent: when the parent renders a different value for one, the child takes it and renders
  again. Its other fields stay its own. To change a child in other ways, send it an
  [event](#events), or give it a new key.
- **Give children in a loop a `key`.** Without one, children are told apart by the order they
  render in, which goes wrong when a list changes.
- **`$parent`** calls the parent's action from a child's template:
  `u-on:click="$parent.remove(3)"`.

### Lazy children

`lazy=true` renders a placeholder, and the component mounts once the placeholder is on screen,
with its `mount` hook. It's for slow components that shouldn't hold up the page:

```html
{{ component("components.stats", {"team": team.id}, lazy=true, placeholder="Loading stats…") }}
```

## Events

Actions can dispatch events, and components on the page listen with `#[on("name")]`:

```rust
#[actions]
impl TodoItem {
    pub async fn toggle(&mut self) {
        // ...
        unscripted_ui::dispatch("todo-changed", self.id);
    }
}

#[actions]
impl Todos {
    #[on("todo-changed")]
    pub async fn item_changed(&mut self, id: u32) {
        self.todos = load().await;
    }
}
```

- `dispatch(name, payload)` reaches every listening component on the page, the sender included.
  `dispatch_to::<Todos>(name, payload)` reaches only components of that type.
- The listening action gets the payload as its argument, or nothing if it takes none. The
  payload goes through the browser, so treat it as user input.
- Events go out after the sending component has rendered. Each listener then makes a request of
  its own.
- From a template, `u-on:click="$dispatch('saved', {id: 3})"` dispatches in the browser without
  a request (`$dispatchTo('components.todos', 'saved', ...)` for one type). From your own
  JavaScript, use `Unscripted.dispatch('saved', {id: 3})`.
- Every event is also a `window` `CustomEvent`, with the payload as `detail`:
  `addEventListener('saved', (e) => ...)`.

## Redirects

`unscripted_ui::redirect(url)` in an action sends the browser to `url` once the action is done,
instead of rendering the component:

```rust
pub async fn save(&mut self) -> laravel::Result<()> {
    let post = create!(Post { ..self.form.clone() }).await?;
    unscripted_ui::redirect(laravel::url::route(posts::show, post.id)?);
    Ok(())
}
```

`redirect`, `dispatch`, `dispatch_to` and `stream` work only inside an action. Anywhere else
they log a warning and do nothing.

## Streaming

A `#[stream]` action can send text to the page while it runs, such as an AI model's reply as it
arrives. `stream(to, text)` adds escaped text to the element with `u-stream="to"`, and
`stream_replace` replaces it:

```rust
#[stream]
pub async fn ask(&mut self) -> laravel::Result<()> {
    while let Some(token) = reply.next().await {
        unscripted_ui::stream("answer", &token);
        self.answer.push_str(&token);
    }
    Ok(())
}
```

```html
<p u-stream="answer">{{ answer }}</p>
```

When it's done, the component renders as usual. Keep what you streamed in the state too, as
above, or the render takes it away.

A streaming action's answer is streamed, and Laravel saves the session before it sends a
streamed body. So **session changes in a `#[stream]` action don't last**, such as logging in or
flashing a message. Only actions marked `#[stream]` are streamed.

## File uploads

`u-model` on a file input uploads the files as soon as they're chosen. The field gets an
`Upload`, which waits on the default disk until an action stores it:

```rust
pub struct Profile {
    pub photo: Option<unscripted_ui::Upload>,   // Vec<Upload> for <input multiple>
}

pub async fn save(&mut self) -> laravel::Result<()> {
    if let Some(photo) = self.photo.take() {
        if photo.size() > 2_000_000 || photo.content_type() != Some("image/png") {
            laravel::validation::invalid!(photo => "A PNG under 2 MB, please.");
        }
        self.path = photo.store("avatars").await?;   // or store_as(dir, name), bytes(), delete()
    }
    Ok(())
}
```

```html
<input type="file" u-model="photo"> <span u-loading="photo">Uploading…</span>
```

- `size`, `content_type` and `extension` come from the file itself. `name` is what the browser
  said, so never use it as a path.
- In the state, an `Upload` is an encrypted token, so the browser can't point it at another file.
- Actions wait for uploads in progress before they're sent.
- Waiting files are kept in `unscripted-tmp/` on the default disk until stored. Delete old ones on
  a schedule. The upload route takes forms up to Laravel's 16 MB limit, from anyone who can load
  the page, so consider a rate limit on `/unscripted/upload`.

## Navigation

`u-navigate` on a link loads the next page without a full reload. `ui.js` fetches the page, swaps
in its `<body>` and title, adds any new `<head>` tags, and starts its components. The page's
JavaScript, and the Echo connection, carry on.

```html
<nav>
    <a href="/" u-navigate>Todos</a>
    <a href="/lab" u-navigate>Lab</a>
    <audio u-persist="player" src="/radio.mp3" controls></audio>
</nav>
```

- `u-persist="name"` keeps an element as it is across pages that both have it, such as a player
  or a field someone is typing in.
- Back and forward work. Links to other sites, links with a `target`, and clicks with a modifier
  key load normally. `Unscripted.navigate(url)` navigates from your own scripts.
- New scripts in the next page's body run; scripts already loaded don't run again.

## Broadcasts

An action with `#[on(...)]` runs when an event is broadcast to the page, as with Livewire's
`#[On('echo:...')]`:

```rust
#[actions]
impl OrderStatus {
    #[on(private = "orders.{order_id}", event = "OrderShipped")]
    pub async fn shipped(&mut self, event: serde_json::Value) {
        self.tracking = event["tracking_number"].as_str().map(str::to_owned);
    }
}
```

- The channel is `public`, `private` or `presence`, named without its prefix, as in
  `laravel::broadcast`. Each `{field}` is filled from the component's state when it renders, so
  `orders.{order_id}` follows the order the component shows.
- `#[on("name")]` with just a name is a [component event](#events); with a channel, a broadcast.
- The action gets the event's payload as its first argument, or nothing if it takes none. The
  payload reaches the action through the browser, so treat it as user input, like any other
  argument. Load what matters again from the database.
- Private and presence channels are authorized by your app's `src/routes/channels.rs`, as for any
  Echo subscription.
- The page needs Laravel Echo as `window.Echo`, set up as the
  [broadcasting guide](https://github.com/laravel/rust-framework/blob/0.x/docs/broadcasting.md#installing-echo)
  says. With the CDN build, the class is `Echo.default` (see
  `examples/todos/resources/views/layouts/app.html`).
- `ui.js` sends Echo's socket id with each request, so a broadcast made in an action with
  `.to_others()` skips the tab that made it.

```rust
laravel::broadcast::public("todos").send_now("TodosChanged", json!({})).to_others().await?;
```

## Attributes

| Attribute | Does |
|---|---|
| `u-on:<event>="action"` | Calls the action: `click`, `submit`, `input`, `change`, `keydown`, `keyup`, `focus`, `blur`, `dblclick` |
| `u-on:click="move(1, 'up')"` | Arguments are JSON, and strings may be single-quoted. For strings from data, use `{{ value\|js }}` |
| modifiers | `.prevent`, `.stop`, `.self`, `.once`, keys (`.enter`, `.escape`, `.space`, `.tab`, arrows, `.delete`, `.backspace`, one character), `.ctrl`, `.shift`, `.alt`, `.meta` |
| `u-on:keydown.escape.window` | Listens on the window (also `resize` and `scroll`) |
| `u-on:click.outside` | A click anywhere but inside the element, while it's shown |
| `u-model="field"` | Binds an input to a `pub` field (or a path in it, like `form.title`). Sent with the next action |
| `u-model.live` | Sends as you type, after 250 ms (`.debounce.500ms` to change it). Checkboxes and selects send at once |
| `u-model.blur` | Sends when the field loses focus |
| `u-model.number`, `.boolean` | Sends a number or a bool |
| `u-model` on a file input | Uploads at once (see [File uploads](#file-uploads)) |
| `u-key="{{ id }}"` | Keeps list items matched by identity across renders |
| `u-loading="action"` | Shown only while that action (or upload, by field) waits; with no value, while anything does. `.remove` hides instead; `.delay` waits 200 ms first, so quick requests don't flicker |
| `u-dirty` | Shown while `u-model` changes wait to be sent; `u-dirty="field"` for one field |
| `u-offline` | Shown while the browser is offline |
| `u-confirm="Sure?"` | Asks before running the `u-on` on the same element |
| `u-init="action"` | Calls the action once, when the element first appears |
| `u-poll="action"` | Calls the action every 2 s while the element is on the page (`u-poll.5s`, `u-poll.500ms`). No value: `$refresh`. Skips ticks in hidden tabs and while a request is out |
| `u-transition` | Fades the element in when it appears and out when it goes (classes `u-enter-from` and `u-leave-to`, for your own CSS) |
| `u-stream="name"` | Where `stream("name", ...)` sends text |
| `u-ignore` | Re-renders leave the element alone |
| `u-navigate` | On a link: loads the page without a full reload |
| `u-persist="name"` | Kept as it is across `u-navigate` pages |

Actions the browser knows: `$refresh` renders again, `$set('field', value)` sets a field,
`$parent.action(...)` calls the parent's, and `$dispatch(...)` / `$dispatchTo(...)` send events.

While a form's submit action runs, its buttons are disabled and its fields read-only. A failed
request shows its error over the page (click or Escape to close), as Livewire does; a `419` asks
to reload the page instead.

## Testing

`unscripted_ui::testing::test` mounts a component in an application test, as `Livewire::test`
does. Each step is a real request to the routes the page uses:

```rust
use unscripted_ui::testing::test;

#[laravel::test(app = create)]
async fn adding_a_todo(app: Application) {
    let mut todos = test::<Todos>(&app, json!({})).await;

    todos.set("draft", "").call("add", json!([])).await;
    todos.assert_has_errors("draft");

    todos.set("draft", "Milk").call("add", json!([])).await;
    todos
        .assert_has_no_errors()
        .assert_see("Milk")
        .assert_set("draft", "")
        .assert_dispatched("todo-added");

    assert_eq!(todos.call_status("no_such_action", json!([])).await, 404);
}
```

`test` mounts like `lazy=true` does, so the `mount` hook runs. There's also `refresh`, `html`,
`state`, `assert_dont_see`, `assert_dispatched_with`, `assert_not_dispatched` and
`assert_redirect`.

## Limits

- **Tested in Chromium only**, headless, through the flows in `examples/todos`. `u-offline` isn't
  tested in a browser.
- **One request per component at a time.** Changes made meanwhile are queued and sent next. A
  failed request isn't retried.
- **The morph is simple.** It matches elements by `u-key`, `u-id` or `id`, else by position.
  Unkeyed lists that reorder reuse elements oddly.
- **Every event listener makes its own request,** so one event heard by five components is five
  requests.
- **`u-loading.delay` is always 200 ms**, and `u-transition` is a fade unless you style the
  classes.

## How it works

```mermaid
sequenceDiagram
    participant B as Browser (ui.js)
    participant S as /unscripted/update
    participant C as Your component
    B->>S: snapshot + u-model changes + actions
    S->>S: decrypt the snapshot, check the fields are pub
    S->>C: updated hook, then each action
    C-->>S: new state, errors, redirect, events
    S->>S: render the template, encrypt a new snapshot
    S-->>B: the element's HTML
    B->>B: morph it in, keeping focus and typing
```

`render` serializes the struct, renders its template with the state as data, and adds attributes
to the root element: `u-component`, `u-id`, `u-snapshot` and `u-data`, plus `u-listen` for `#[on]`
actions and `u-url` for `#[url]` fields. The snapshot holds the state, the id and the children's
keys, encrypted.

`ui.js` listens on the document, so it needs no setup per component. It queues `u-model` changes
and actions, and sends one request per component at a time. The body is `{"update": "<json>"}`,
one JSON-encoded string, because Laravel's input middleware trims strings and turns `""` into
`null`. That's right for forms, but wrong for what someone is typing.

The server decrypts the snapshot, applies the updates and any new reactive props, runs `updated`
and then the actions in order, and sends back the rendered element with its errors, any redirect,
and events. A `#[stream]` action's answer is newline-delimited JSON instead: the streamed text as
it comes, then the same answer. `ui.js` morphs the element in, keeping focus, anything typed
while the request was out, and the child components it already has.

Routes: `POST /unscripted/update`, `POST /unscripted/mount` (lazy components and tests),
`POST /unscripted/upload`, and `ui.js` at `/vendor/unscripted/ui.js`.

## Run the example

```sh
cargo test    # unit and HTTP tests
```

`examples/todos` has two pages, linked with `u-navigate`. `/` is a to-do list shared by every
open tab, with child components, events, broadcasts and `u-poll`. `/lab` is a full-page component
that tries every other feature. Run it from its directory, in two terminals:

```sh
cd examples/todos
cp .env.example .env && sed -i '' "s|^APP_KEY=|APP_KEY=base64:$(openssl rand -base64 32)|" .env
cargo run --example todos -- reverb:start   # WebSockets, on :6001
cargo run --example todos                   # http://127.0.0.1:8000
```

## License

[MIT](LICENSE) © Matt Coleman
